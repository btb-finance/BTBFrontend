//! BTB Data: the website for BTB's DeFi data API, served by this server as plain HTML. It sells the data: what is
//! covered (Home, Data), a live playground (Try it), plans (Pricing), health (Status) and the reference (Docs).
//! Pages are built only from the API's own tools. /sign stays: the API's build tools hand out links to it.

use crate::{signlink, tools, App};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::Instant;

type Q = Query<HashMap<String, String>>;

mod portfolio_page;
mod funding_page;
mod stocks_page;
mod scanners_page;
mod intel_page;
pub(crate) mod ask;
mod docs_page;
mod home_page;
pub mod lost_page;
mod ui;
mod pool_lp;
mod swap_page;
mod mine_page;
mod nav;
mod watch_page;
mod pairs_page;
mod lp_manage;
mod sell_page;
mod earn_page;
mod aero_page;
mod allocate_page;
mod where_page;
mod widgets_page;
mod scan_page;
mod smartlps_page;
mod dev_page;
mod guides;
mod seo_pages;
mod bears_page;
mod sim_nft_page;
pub(crate) mod ai_md;
mod legal;

pub fn routes(r: Router<App>) -> Router<App> {
    // The root is also the MCP address (mcp.btb.finance): MCP clients POST to it, browsers GET the home page.
    r.route("/", get(root_get).post(crate::mcp))
        .route("/manifest.webmanifest", get(manifest))
        .route("/install", get(legal::install))
        .route("/app", get(app_start))
        .route("/sw.js", get(service_worker))
        .route("/offline", get(offline))
        .route("/logo.png", get(logo_small_opt))
        .route("/favicon.png", get(|| async { png(LOGO_192) }))
        .route("/favicon.ico", get(|| async { png(LOGO_192) }))
        .route("/logo-512.png", get(|| async { png(LOGO_512) }))
        .route("/assets/app/{id}/style.css", get(|| async { asset("text/css; charset=utf-8", STYLE_ALL.as_bytes()) }))
        .route("/assets/app/{id}/site.js", get(|| async { asset("application/javascript; charset=utf-8", SCRIPT_ALL.as_bytes()) }))
        .route("/home-cta-3d.webp", get(|| async { webp(HOME_CTA_3D) }))
        .route("/home-hero-3d.webp", get(|| async { webp(HOME_HERO_3D) }))
        .route("/bears-cut.png", get(|| async { png(BEARS_CUT) }))
        .route("/bears.webp", get(|| async { webp(BEAR_FACES) }))
        .route("/home-btb-3d.webp", get(|| async { webp(HOME_BTB_3D) }))
        .route("/home-hub-3d.webp", get(|| async { webp(HOME_HUB_3D) }))
        .route("/home-safety-v2.webp", get(|| async { webp(HOME_SAFETY_V2) }))
        .route("/developers", get(dev_page::developers_page))
        .route("/developers/examples", get(dev_page::examples_page))
        .route("/api/docs", get(|| async { redirect_perm("/developers") }))
        .route("/openapi.json", get(dev_page::openapi_json))
        .route("/alternatives", get(seo_pages::alternatives_page))
        .route("/compare", get(seo_pages::alternatives_page))
        .route("/vs", get(seo_pages::vs_hub_page))
        .route("/guides/{slug}", get(guides::guide_page))
        .route("/guides", get(|| async { redirect("/vs") }))
        .route("/vs/yield-migration", get(seo_pages::vs_yield_migration_page))
        .route("/vs/summer-fi", get(seo_pages::vs_yield_migration_page))
        .route("/vs/defillama-yields", get(seo_pages::vs_defillama_yields_page))
        .route("/defillama-yields-alternative", get(|| async { redirect_perm("/vs/defillama-yields") }))
        .route("/defillama-alternative", get(|| async { redirect_perm("/vs/defillama-yields") }))
        .route("/vs/coingecko", get(seo_pages::vs_coingecko_page))
        .route("/coingecko-alternative", get(seo_pages::vs_coingecko_page))
        .route("/metrix-finance-alternative", get(|| async { seo_pages::render_lp_competitor("metrix-finance").unwrap() }))
        .route("/drippy-finance-alternative", get(|| async { seo_pages::render_lp_competitor("drippy-finance").unwrap() }))
        .route("/revert-finance-alternative", get(|| async { seo_pages::render_lp_competitor("revert-finance").unwrap() }))
        .route("/vfat-alternative", get(|| async { seo_pages::render_lp_competitor("vfat").unwrap() }))
        .route("/krystal-alternative", get(|| async { seo_pages::render_lp_competitor("krystal").unwrap() }))
        .route("/snuggle-alternative", get(|| async { seo_pages::render_lp_competitor("snuggle").unwrap() }))
        .route("/maxfi-alternative", get(|| async { seo_pages::render_lp_competitor("maxfi").unwrap() }))
        .route("/hawkfi-alternative", get(|| async { seo_pages::render_lp_competitor("hawkfi").unwrap() }))
        .route("/use-cases/wallet-portfolio-api", get(seo_pages::wallet_portfolio_api_page))
        .route("/use-cases/liquidity-pool-api", get(seo_pages::liquidity_pool_api_page))
        .route("/use-cases/token-logo-api", get(seo_pages::token_logo_api_page))
        .route("/use-cases/defi-mcp-server", get(seo_pages::defi_mcp_server_page))
        .route("/report", get(ai_md::report_page))
        .route(&format!("/{}.txt", ai_md::indexnow_key()), get(ai_md::indexnow_txt))
        .route("/home-infra-3d.webp", get(|| async { webp(HOME_INFRA_3D) }))
        .route("/data", get(data))
        .route("/try", get(try_it))
        .route("/pricing", get(pricing))
        .route("/status", get(status))
        .route("/account", get(account))
        .route("/docs", get(docs_page::docs))
        .route("/sign", get(|| async { page_only(sign_redirect()) }))
        .route("/sign/{token}", get(sign))
        .route("/sign/{token}/qr.svg", get(sign_qr))
        // Links from the first version: sign links keep working, the old app pages go to the data pages.
        .route("/s", get(|| async { page_only(sign_redirect()) }))
        .route("/s/{token}", get(|Path(t): Path<String>| async move { redirect_perm(&format!("/sign/{t}")) }))
        .route("/portfolio", get(portfolio_page::entry))
        .route("/notifications", get(portfolio_page::notifications))
        .route("/portfolio/demo", get(portfolio_page::demo))
        .route("/portfolio/{w}", get(portfolio_page::wallet_page))
        .route("/portfolio/{w}/data", get(portfolio_page::wallet_data))
        .route("/portfolio/{w}/do", get(portfolio_page::do_action))
        .route("/watch", get(watch_page::page))
        .route("/watch/data", get(watch_page::data))
        .route("/watch/mine", get(watch_page::mine))
        .route("/watch/pools", get(watch_page::pools))
        .route("/funding", get(funding_page::page))
        .route("/scanners", get(scanners_page::page))
        .route("/intel", get(intel_page::page))
        .route("/tokenized-stocks", get(stocks_page::index))
        .route("/tokenized-stocks/venues", get(stocks_page::venues))
        .route("/tokenized-stocks/networks", get(stocks_page::networks))
        .route("/tokenized-stocks/issuers", get(stocks_page::issuers))
        .route("/tokenized-stocks/perpetuals", get(stocks_page::perpetuals))
        .route("/search/live", get(search_live))
        .route("/pools", get(pools_page))
        .route("/pools/lp/plan", get(pool_lp::lp_plan))
        .route("/pools/lp/build", get(pool_lp::lp_build))
        .route("/pools/lp/zap", get(pool_lp::lp_zap))
        .route("/pools/lp/bridge", get(pool_lp::lp_bridge))
        .route("/pools/{chain}/{id}/add", get(pool_lp::add_page))
        .route("/pools/{chain}/{id}", get(pool_page))
        .route("/terms", get(legal::terms))
        .route("/risk", get(legal::risk))
        .route("/privacy", get(legal::privacy))
        .route("/llms.txt", get(legal::llms))
        .route("/llms-full.txt", get(legal::llms_full))
        .route("/robots.txt", get(legal::robots))
        .route("/sitemap.xml", get(legal::sitemap))
        .route("/ask", get(ask::page))
        .route("/ask/models", get(ask::models))
        .route("/ask/send", post(ask::send))
        .route("/ask/chats", get(ask::chats))
        .route("/ask/chat", get(ask::chat))
        .route("/ask/chat/delete", post(ask::chat_delete))
        .route("/ask/sign", get(ask::sign_steps))
        .route("/ask/share", get(ask::share_state).post(ask::share))
        .route("/ask/s/{id}", get(ask::shared_page))
        .route("/ask/s/{id}/data", get(ask::shared_data))
        .route("/overview", get(|| async { redirect_perm("/") }))
        .route("/smart-lps", get(smartlps_page::smart_lps))
        .route("/scan", get(scan_page::scan))
        .route("/scan/data", get(scan_page::data))
        .route("/scan/find", get(scan_page::find))
        .route("/widgets", get(widgets_page::widgets))
        .route("/where", get(where_page::page))
        .route("/aero-staking", get(aero_page::page))
        .route("/allocate", get(allocate_page::allocate))
        .route("/allocate/data", get(allocate_page::data))
        .route("/allocate/mine", get(allocate_page::mine))
        .route("/allocate/edit", get(allocate_page::edit))
        .route("/allocate/build", get(allocate_page::build))
        .route("/earn", get(earn_page::earn))
        .route("/earn/data", get(earn_page::data))
        .route("/earn/build", get(earn_page::build))
        .route("/earn/deposit", get(earn_page::deposit))
        .route("/earn/withdraw", get(earn_page::withdraw))
        .route("/earn/{asset}", get(earn_page::earn_asset))
        .route("/simulate", get(sim_nft_page::simulate_page))
        .route("/nft", get(bears_page::page))
        .route("/nft/data", get(bears_page::data))
        .route("/nft/build", get(bears_page::build))
        .route("/stake", get(|| async { redirect_perm("/earn") }))
        .route("/sell", get(sell_page::page))
        .route("/sell/list", get(sell_page::list))
        .route("/sell/plan", get(sell_page::plan))
        .route("/sell/build", get(sell_page::build))
        .route("/sell/status", get(sell_page::status))
        .route("/lp/view", get(lp_manage::view))
        .route("/lp/build", get(lp_manage::build))
        .route("/lp/{chain}/{id}", get(lp_manage::page))
        .route("/mine", get(mine_page::mine))
        .route("/mine/data", get(mine_page::mine_data))
        .route("/mine/checkin", post(mine_page::checkin))
        .route("/simulate/xp", post(sim_nft_page::simulate_xp))
        .route("/btb-pairs", get(pairs_page::page))
        .route("/btb-pairs/data", get(pairs_page::data))
        .route("/opos-pairs", get(|| async { redirect_perm("/btb-pairs") }))
        .route("/checkins", get(pairs_page::checkins))
        .route("/btb-pairs/seed", get(pairs_page::seed))
        .route("/opos-seed", get(|| async { redirect_perm("/btb-pairs/seed") }))
        .route("/swap", get(swap_page::swap_page))
        .route("/swap/bridge", get(swap_page::bridge_page))
        .route("/swap/go", get(swap_page::swap_go))
        .route("/swap/quote", get(swap_page::swap_quote))
        .route("/swap/build", get(swap_page::swap_build))
        .route("/swap/done", get(swap_page::swap_done))
        .route("/swap/tokens", get(swap_page::swap_tokens))
        .route("/swap/find", get(swap_page::swap_find))
        .route("/swap/catalog", get(swap_page::swap_catalog))
        .route("/swap/bridge/quote", get(swap_page::bridge_quote))
        .route("/dexes", get(dexes_page))
        .route("/dexes/apr", get(|| async { redirect_perm("/dexes") }))
        .route("/dexes/bridge", get(|| async { redirect_perm("/swap/bridge") }))
        .route("/rwa", get(rwa_page))
        .route("/protocols", get(|| async { redirect_perm("/data#protocols") }))
        .route("/call", get(|| async { redirect_perm("/try") }))
        // Old app paths: the pages that moved or were folded into others, so no old link or search result dead ends.
        .route("/agents", get(|| async { redirect_perm("/docs") }))
        .route("/agents/docs", get(|| async { redirect_perm("/docs") }))
        .route("/agents/protocols", get(|| async { redirect_perm("/data#protocols") }))
        .route("/agents/protocols/{slug}", get(|| async { redirect_perm("/data#protocols") }))
        .route("/agents/playground", get(|| async { redirect_perm("/try") }))
        .route("/vs/{slug}", get(seo_pages::vs_slug_page))
        .route("/bridge", get(|| async { redirect_perm("/swap/bridge") }))
        .route("/home", get(|| async { redirect_perm("/") }))
        // Old app tabs: Mine replaced the dashboard, Pools the discover list, Ask the agent, Allocate the vote tab.
        .route("/dashboard", get(|| async { redirect_perm("/mine") }))
        .route("/discover", get(|| async { redirect_perm("/pools") }))
        .route("/agent", get(|| async { redirect_perm("/ask") }))
        .route("/vote", get(|| async { redirect_perm("/allocate") }))
        .route("/discover/{chain}", get(|Path(c): Path<String>| async move { redirect_perm(&format!("/pools?chain={}", urlenc(&c))) }))
        .route("/discover/{chain}/{pair}", get(|Path((c, _)): Path<(String, String)>| async move { redirect_perm(&format!("/pools?chain={}", urlenc(&c))) }))
        .route("/icon.png", get(|| async { png(LOGO_192) }))
        .route("/apple-icon.png", get(|| async { png(LOGO_192) }))
        .route("/opengraph-image", get(|| async { png(LOGO_512) }))
        .route("/{addr}", get(resolve_address))
}

/// Smart resolver when a user or Google link opens `/{address}` directly:
/// pool address -> `/pools/{chain}/{id}`, token address -> `/scan?token={addr}&chain={chain}`,
/// wallet address -> `/portfolio/{addr}`, anything else -> 404.
async fn resolve_address(State(app): State<App>, Path(addr): Path<String>, h: HeaderMap) -> Response {
    if !is_wallet(&addr) {
        return if lost_page::wants_page(&h) { lost_page::page() } else { StatusCode::NOT_FOUND.into_response() };
    }
    if let Some(sn) = crate::snapshot_now(&app).await {
        let al = addr.to_lowercase();
        if let Some(p) = sn.pools.iter().find(|p| p.id.eq_ignore_ascii_case(&al)) {
            return redirect_perm(&format!("/pools/{}/{}", urlenc(&p.chain.to_lowercase()), urlenc(&p.id)));
        }
        let mut tok_hits: Vec<&crate::pools::Pool> = sn
            .pools
            .iter()
            .filter(|p| p.underlying_tokens.as_deref().unwrap_or(&[]).iter().any(|t| t.eq_ignore_ascii_case(&al)))
            .collect();
        tok_hits.sort_by(|a, b| b.tvl_usd.unwrap_or(0.0).partial_cmp(&a.tvl_usd.unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
        if let Some(p) = tok_hits.first() {
            return redirect_perm(&format!("/scan?token={}&chain={}", urlenc(&addr), urlenc(&p.chain.to_lowercase())));
        }
    }
    redirect(&format!("/portfolio/{}", urlenc(&addr)))
}

// ---- calling the API ----

/// One API tool call, the way /api/mcp answers it.
async fn api(app: &App, tool: &str, args: Map<String, Value>) -> Result<Value, String> {
    let started = Instant::now();
    let r = api_uncounted(app, tool, args).await;
    crate::stats::record("Web app", tool, r.is_ok(), started);
    r
}

async fn api_uncounted(app: &App, tool: &str, args: Map<String, Value>) -> Result<Value, String> {
    if tools::has(tool) {
        return crate::run_tool(app, tool, &args).await.map_err(|e| e.0.trim_start_matches("Input validation error: ").to_string());
    }
    if crate::psx::edge::is_ask_tool(tool) {
        return crate::psx::edge::run_for_ask(&app.http, tool, &Value::Object(args)).await;
    }
    Err(format!("unknown tool {tool}"))
}

fn args(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().filter(|(_, v)| !v.is_null() && v.as_str() != Some("")).map(|(k, v)| (k.to_string(), v.clone())).collect()
}
fn q<'a>(q: &'a HashMap<String, String>, k: &str) -> &'a str {
    q.get(k).map(|s| s.trim()).unwrap_or("")
}
/// The wallet this browser connected (a cookie the connect script sets), if any.
fn cookie_wallet(h: &HeaderMap) -> Option<String> {
    let c = h.get("cookie")?.to_str().ok()?;
    let w = c.split(';').filter_map(|p| p.trim().strip_prefix("btb_wallet=")).next()?.to_string();
    is_wallet(&w).then_some(w)
}
/// The Solana wallet this browser connected (cookie `btb_sol`), or a Solana address saved in the single wallet cookie from
/// before two wallets could be connected.
fn cookie_sol(h: &HeaderMap) -> Option<String> {
    let c = h.get("cookie")?.to_str().ok()?;
    let get = |name: &str| c.split(';').filter_map(|p| p.trim().strip_prefix(name)).next().map(str::to_string);
    get("btb_sol=").filter(|w| crate::solana::is_address(w)).or_else(|| get("btb_wallet=").filter(|w| crate::solana::is_address(w)))
}
fn is_evm(w: &str) -> bool {
    w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit())
}
fn is_wallet(w: &str) -> bool {
    is_evm(w) || crate::solana::is_address(w)
}

/// Brands renamed in late 2026. PancakeSwap became Pancake (November): shown as Pancake. Aerodrome and Velodrome
/// merged into Aero (October), but their Slipstream and basic pools are still the old contracts, not Aero's own:
/// shown with "(old)" so nobody takes them for Aero pools. Names used to match or filter (the stored `dex`) stay.
pub(crate) fn shown_dex(name: &str) -> String {
    for (old, new) in [("PancakeSwap", "Pancake"), ("Pancakeswap", "Pancake")] {
        if let Some(rest) = name.strip_prefix(old) {
            return format!("{new}{rest}");
        }
    }
    if (name.starts_with("Aerodrome") || name.starts_with("Velodrome")) && !name.contains("(old") {
        return format!("{name} (old)");
    }
    name.to_string()
}

fn redirect(to: &str) -> Response {
    (StatusCode::SEE_OTHER, [("location", to.to_string())]).into_response()
}
fn redirect_perm(to: &str) -> Response {
    (StatusCode::MOVED_PERMANENTLY, [("location", to.to_string())]).into_response()
}
fn page_only(body: String) -> Response {
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "public, max-age=3600")], body).into_response()
}

// ---- formatting ----

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}
fn usd(x: f64) -> String {
    let sign = if x < 0.0 { "-" } else { "" };
    let a = x.abs();
    if a >= 1e9 {
        format!("{sign}${:.2}B", a / 1e9)
    } else if a >= 1e6 {
        format!("{sign}${:.2}M", a / 1e6)
    } else if a >= 1000.0 {
        let s = format!("{a:.0}");
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        format!("{sign}${out}")
    } else if a >= 1.0 || a == 0.0 {
        format!("{sign}${a:.2}")
    } else {
        format!("{sign}${a:.4}")
    }
}
fn amount(raw: &str) -> String {
    let Ok(x) = raw.trim().parse::<f64>() else { return raw.to_string() };
    let a = x.abs();
    if a == 0.0 {
        "0".into()
    } else if a >= 1e15 {
        format!("{x:.3e}")
    } else if a >= 1000.0 {
        usd(x).trim_start_matches(['-', '$']).split('.').next().unwrap_or("").to_string()
    } else {
        let d = (6 - (a.log10().floor() as i32) - 1).clamp(0, 10) as usize;
        let t = format!("{x:.d$}");
        if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t }
    }
}
fn short(w: &str) -> String {
    if w.len() > 12 && w.is_ascii() { format!("{}...{}", &w[..6], &w[w.len() - 4..]) } else { w.to_string() }
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

// ---- layout ----

const LOGO_192: &[u8] = include_bytes!("../assets/logo-192.png");
/// The header logo, 72 px, saved with cwebp -q 88 from logo-192.png (the image crate only writes lossless WebP).
const LOGO_72_WEBP: &[u8] = include_bytes!("../assets/logo-72.webp");
const LOGO_512: &[u8] = include_bytes!("../assets/logo-512.png");
const HOME_CTA_3D: &[u8] = include_bytes!("../assets/home-cta-3d.webp");
const HOME_HERO_3D: &[u8] = include_bytes!("../assets/home-hero-3d.webp");
/// The picture of a connected wallet: 64 Pixel Bears from our own collection (8 by 8, cropped to the face). Each page
/// load shows a random one. Kept here because public IPFS gateways often refuse or time out.
const BEAR_FACES: &[u8] = include_bytes!("../assets/bears.webp");
/// Eight of them cut out of their tiles, 18 by 18 pixels each, for the home page and the lost page.
const BEARS_CUT: &[u8] = include_bytes!("../assets/bears-cut.png");
const HOME_BTB_3D: &[u8] = include_bytes!("../assets/home-btb-3d.webp");
const HOME_HUB_3D: &[u8] = include_bytes!("../assets/home-hub-3d.webp");
const HOME_SAFETY_V2: &[u8] = include_bytes!("../assets/home-safety-v2.webp");
const HOME_INFRA_3D: &[u8] = include_bytes!("../assets/home-infra-3d.webp");
/// The web app manifest: lets phones install the site to the home screen and open it full-screen.
/// `GET /app`: where the installed app opens. The tab used last (a cookie site.js sets), else Pools. Portfolio is
/// never the first page: a wallet takes a few seconds to read, and that happens while the person looks around.
async fn app_start(h: HeaderMap) -> Response {
    let tab = h.get("cookie").and_then(|v| v.to_str().ok()).and_then(|c| c.split(';').find_map(|p| p.trim().strip_prefix("btb_tab=")).map(str::to_string));
    let to = match tab.as_deref() {
        Some(t @ ("/swap" | "/mine")) => t,
        _ => "/pools",
    };
    (StatusCode::FOUND, [("location", to), ("cache-control", "no-store")]).into_response()
}

async fn manifest() -> Response {
    let m = json!({
        "name": "BTB Finance", "short_name": "BTB", "description": "DeFi data, pools and your portfolio, in one place.",
        "id": "/", "start_url": "/app", "scope": "/", "display": "standalone", "display_override": ["standalone", "minimal-ui"], "orientation": "any",
        "background_color": "#0B0B0D", "theme_color": "#0B0B0D",
        "icons": [
            { "src": "/logo.png", "sizes": "192x192", "type": "image/png", "purpose": "any" },
            { "src": "/logo-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any" },
            { "src": "/logo-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" }
        ],
        "shortcuts": [{ "name": "Pools", "url": "/pools" }, { "name": "Portfolio", "url": "/portfolio" }, { "name": "Swap", "url": "/swap" }, { "name": "Mine", "url": "/mine" }]
    });
    (StatusCode::OK, [("content-type", "application/manifest+json"), ("cache-control", "public, max-age=3600")], m.to_string()).into_response()
}

/// A small service worker: pages always come from the network, and when there is none the person sees the offline page.
/// It never stores prices, wallets or sign pages.
/// A short id of the styles and scripts this build serves. A page open from an older build compares it on each soft
/// navigation and does a full load when it differs, so old styles never mix with new pages.
fn build_id() -> &'static str {
    use std::hash::{Hash, Hasher};
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        STYLE_ALL.hash(&mut h);
        SCRIPT_ALL.hash(&mut h);
        format!("{:x}", h.finish())
    })
}

async fn service_worker() -> Response {
    const JS: &str = include_str!("web/sw.js");
    (StatusCode::OK, [("content-type", "application/javascript"), ("cache-control", "no-cache"), ("service-worker-allowed", "/")], JS).into_response()
}

async fn offline() -> Response {
    let mut pg = Page::new("Offline", "", None);
    pg.noindex = true;
    ok(pg.render(r#"<section class="hero" style="padding:60px 16px"><h1>You are offline</h1><p>BTB needs a connection for live prices and your wallet. Reconnect and try again.</p><a class="btn go" href="/">Try again</a></section>"#), "public, max-age=3600")
}

fn png(b: &'static [u8]) -> Response {
    (StatusCode::OK, [("content-type", "image/png"), ("cache-control", "public, max-age=31536000, immutable")], b).into_response()
}

async fn logo_small_opt(h: HeaderMap) -> Response {
    use std::sync::OnceLock;
    static PNG72: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let want_webp = h.get("accept").and_then(|v| v.to_str().ok()).map(|s| s.contains("image/webp")).unwrap_or(false);
    if want_webp {
        return (StatusCode::OK, [("content-type", "image/webp"), ("cache-control", "public, max-age=31536000, immutable"), ("vary", "Accept")], LOGO_72_WEBP).into_response();
    }
    if let Some(bytes) = PNG72.get_or_init(|| {
        let img = image::load_from_memory(LOGO_192).ok()?.resize(72, 72, image::imageops::FilterType::Lanczos3);
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).ok()?;
        Some(buf.into_inner())
    }) {
        return (StatusCode::OK, [("content-type", "image/png"), ("cache-control", "public, max-age=31536000, immutable"), ("vary", "Accept")], bytes.clone()).into_response();
    }
    png(LOGO_192)
}

fn webp(b: &'static [u8]) -> Response {
    (StatusCode::OK, [("content-type", "image/webp"), ("cache-control", "public, max-age=31536000, immutable")], b).into_response()
}

fn asset(ct: &'static str, b: &'static [u8]) -> Response {
    (StatusCode::OK, [("content-type", ct), ("cache-control", "public, max-age=31536000, immutable")], b).into_response()
}

/// What /style.css and /site.js serve: the shared sizes first, the pages' own rules, then the shared controls.
static STYLE_ALL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| [ui::SIZES, CSS, where_page::CSS, ui::CSS].concat());
static SCRIPT_ALL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| [SITE_JS, "\n", &nav::words_js(), "\n", ui::JS].concat());

const CSS: &str = r#"
:root{--bg:#0B0C0F;--bg2:#101216;--well:#0E1014;--card:#13161B;--card2:#1A1E24;--line:#2A2F38;--line2:#3D4451;--text:#F5F5F7;--soft:#C7C7CC;--mute:#98989D;--accent:#F0611E;--accent-soft:rgba(240,97,30,.15);--blue:#7C9BFF;--blue-soft:rgba(124,155,255,.15);--green:#2EC48A;--green-soft:rgba(46,196,138,.14);--amber:#E09A24;--amber-soft:rgba(224,154,36,.15);--red:#F06A64;--red-soft:rgba(240,106,100,.15);--r:14px}
*{box-sizing:border-box}
html{scroll-behavior:smooth;background:#0B0B0D;color-scheme:dark}
html,body{max-width:100%;overflow-x:clip}
img,svg,video,select,input,textarea,pre,table{max-width:100%}
main,section,.bar,.cols>*,.cols2>*,.cards>div,.step,.topic,.stats>div,.strip>div{min-width:0}
td.wrap,.fake,.mcpurl span,.msg,.qchip{overflow-wrap:anywhere}
body{margin:0;background:var(--bg);color:var(--text);font-family:var(--font);font-size:var(--t-body);line-height:1.47;-webkit-font-smoothing:antialiased;font-synthesis:none}
body{background:var(--bg)}
a{color:var(--blue);text-decoration:none}a:hover{color:color-mix(in srgb,var(--blue) 80%,var(--text))}
.mono,code,kbd,pre{font-family:var(--mono)}.mono,td.n,th.n,td.num,th.num,.v,input,select{font-variant-numeric:tabular-nums}input,select,textarea{font-family:var(--font)}
.hatch-orange{background:repeating-linear-gradient(-45deg,var(--accent),var(--accent) 4px,color-mix(in srgb,var(--accent) 45%,transparent) 4px,color-mix(in srgb,var(--accent) 45%,transparent) 8px)}
.hatch-green{background:repeating-linear-gradient(-45deg,var(--green),var(--green) 4px,color-mix(in srgb,var(--green) 40%,transparent) 4px,color-mix(in srgb,var(--green) 40%,transparent) 8px)}
.hatch-red{background:repeating-linear-gradient(-45deg,var(--red),var(--red) 4px,color-mix(in srgb,var(--red) 40%,transparent) 4px,color-mix(in srgb,var(--red) 40%,transparent) 8px)}
.hatch-amber{background:repeating-linear-gradient(-45deg,var(--amber),var(--amber) 4px,color-mix(in srgb,var(--amber) 40%,transparent) 4px,color-mix(in srgb,var(--amber) 40%,transparent) 8px)}
.hatch-gray{background:repeating-linear-gradient(-45deg,var(--line2),var(--line2) 4px,var(--card2) 4px,var(--card2) 8px)}
.shell{position:relative;z-index:1;min-height:100vh;display:flex;flex-direction:column}
header{position:sticky;top:0;z-index:5;background:rgba(10,12,16,.96);border-bottom:1px solid var(--line);padding:0 max(clamp(16px,2.5vw,28px),calc((100vw - 1240px)/2));display:flex;flex-wrap:wrap;align-items:center;gap:10px 12px;min-height:56px}
.brand{display:flex;align-items:center;gap:12px;font-weight:600;font-size:var(--t-head);color:var(--text);letter-spacing:0}.brand:hover{color:var(--text)}
/* The one shadow, for what floats over the page: menus, sheets, hints. */
:root{--lift:0 18px 50px rgba(0,0,0,.4)}html[data-theme=light]{--lift:0 14px 44px rgba(18,21,26,.13)}
.logo{width:32px;height:32px;border-radius:50%}
nav{display:flex;flex-wrap:wrap;gap:4px 4px;align-items:center}
nav a{color:var(--soft);padding:7px 11px;border-radius:8px;font-size:var(--t-sub)}nav a:hover{color:var(--text);background:var(--card)}nav a.on{color:var(--text);background:var(--card2)}
main{flex:1;width:100%;max-width:1240px;margin:0 auto;padding:0 clamp(16px,2.5vw,28px)}
input,select,textarea{height:38px;background:var(--bg2);border:1px solid var(--line2);border-radius:10px;color:var(--text);padding:0 12px;font-size:var(--t-sub);min-width:0}
textarea{height:auto;padding:12px 12px}
input:focus,select:focus,textarea:focus{outline:2px solid color-mix(in srgb,var(--blue) 45%,transparent);border-color:var(--blue)}
button,.btn{height:38px;padding:0 16px;background:var(--card2);color:var(--text);border:1px solid var(--line2);border-radius:10px;font-family:inherit;font-size:var(--t-sub);font-weight:400;cursor:pointer;display:inline-flex;align-items:center;justify-content:center;gap:8px;white-space:nowrap;transition:transform .12s,border-color .12s,background .12s}
button:hover,.btn:hover{border-color:var(--mute);color:var(--text)}
button.go,.btn.go{background:var(--text);color:var(--bg);border:0;font-weight:600;box-shadow:none}
.btn.big,button.big{height:46px;padding:0 24px;font-size:var(--t-head);border-radius:12px}
kbd{font-size:var(--t-cap);color:var(--text);background:var(--card2);border:1px solid var(--line2);border-radius:5px;padding:1px 8px}
h1{margin:0;font-size:var(--t-title2);font-weight:600;letter-spacing:var(--tight)}
h2{margin:0;font-size:var(--t-head);font-weight:600}
h3{margin:0;font-size:var(--t-head);font-weight:600}
.muted{color:var(--mute)}
.bar{padding:16px 0 12px;display:flex;flex-direction:column;gap:8px}
.section{padding:24px 0 8px}
.eyebrow{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);letter-spacing:0;text-transform:none;color:var(--blue)}
.section>h2,.title{font-size:var(--t-title2);font-weight:600;letter-spacing:var(--tight);margin:6px 0 8px}
.lead{color:var(--soft);font-size:var(--t-head);max-width:720px;margin:0 0 16px}
.strip{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin:8px 0 16px}
.strip>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 16px;min-width:0}
.k{color:var(--mute);font-size:var(--t-cap);text-transform:none;letter-spacing:0}
.v{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title2);font-weight:600;margin-top:4px}
.cols,.cols2{display:grid;gap:16px;margin:16px 0}
.cols{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr) minmax(0,.9fr)}
.cols2{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr)}
.cols>*,.cols2>*,section.panel{background:var(--card);border:1px solid var(--line);border-radius:var(--r);min-width:0;overflow:hidden}
section.panel{margin:10px 0}
.ph{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:11px 14px;border-bottom:1px solid var(--line)}
.pad{padding:16px 16px}
.scroll{overflow-x:auto}
table{border-collapse:collapse;width:100%}
th,td{padding:10px 12px;border-bottom:1px solid var(--line);white-space:nowrap;text-align:left}
td:first-child{white-space:normal}
tr:last-child td{border-bottom:0}
td.wrap{white-space:normal}
th{font-weight:400;color:var(--mute);font-size:var(--t-cap);text-transform:none;letter-spacing:0;background:var(--bg2)}
td.n,th.n{text-align:right}
tbody tr:hover td{background:rgba(255,255,255,.02)}
.up{color:var(--green)}.info{color:var(--blue)}.mid{color:var(--amber)}.warn{color:var(--red)}.ok{color:var(--green)}
.note{border:1px solid var(--line2);background:var(--card);border-radius:var(--r);padding:12px 16px;margin:16px 0;color:var(--soft)}
.note.bad{border-color:rgba(255,138,106,.5);color:#FFC2AF}
form.row{display:flex;flex-wrap:wrap;gap:12px;align-items:flex-end}
form.row label{display:flex;flex-direction:column;gap:8px;font-size:var(--t-cap);color:var(--mute);text-transform:none;letter-spacing:0}
.fn{border-bottom:1px solid var(--line);padding:12px 16px}
.fn summary{cursor:pointer;font-family:var(--mono);font-size:var(--t-foot)}
footer{border-top:1px solid var(--line);margin-top:32px;padding:18px max(clamp(16px,2.5vw,28px),calc((100vw - 1240px)/2));display:flex;flex-wrap:wrap;gap:8px 20px;color:var(--mute);font-size:var(--t-sub)}
footer a{color:var(--soft)}
.vh{position:absolute;left:-9999px}
.hero{padding:28px 0 20px;text-align:center}
.hero h1{font-size:var(--t-hero);line-height:1.06;letter-spacing:var(--tight);max-width:860px;margin:0 auto}
.hero h1 em{font-style:normal;color:var(--blue)}
.hero p{font-size:var(--t-head);color:var(--soft);max-width:680px;margin:14px auto 22px}
.pill{display:inline-flex;align-items:center;gap:8px;border:1px solid var(--line2);background:var(--card);border-radius:999px;padding:8px 16px;font-size:var(--t-foot);color:var(--soft);margin-bottom:24px}
.pill b{color:var(--green);font-weight:600}
.dot{width:7px;height:7px;border-radius:50%;background:var(--green)}
.ais{display:flex;flex-wrap:wrap;gap:12px;justify-content:center}
.mcpurl{max-width:100%;display:inline-flex;align-items:center;gap:12px;margin-top:16px;background:var(--bg2);border:1px dashed var(--line2);border-radius:10px;padding:8px 8px 8px 16px;font-family:var(--mono);font-size:var(--t-sub);color:var(--soft)}
.mcpurl button{height:30px;font-size:var(--t-foot)}
.steps{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:16px}
.step{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:24px}
.step .n{width:30px;height:30px;border-radius:9px;background:color-mix(in srgb,var(--blue) 12%,transparent);color:var(--blue);display:grid;place-items:center;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600;margin-bottom:12px}
.step p{color:var(--soft);margin:8px 0 0}
.qs{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px}
.q{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 20px;display:flex;flex-direction:column;gap:12px;min-width:0}
.q .ask{font-size:var(--t-head);font-weight:600}
.q .ask:before{content:"You ask";display:block;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-cap);letter-spacing:0;text-transform:none;color:var(--mute);font-weight:400;margin-bottom:4px}
.q .ans{background:var(--bg2);border:1px solid var(--line);border-radius:10px;padding:12px 16px;color:var(--soft);font-size:var(--t-sub)}
.q .ans:before{content:"Your AI answers, from live data";display:block;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-cap);letter-spacing:0;text-transform:none;color:var(--green);margin-bottom:8px}
.q .src{font-size:var(--t-foot);color:var(--mute)}
.cards{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:16px;margin:16px 0}
.cards>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:20px;min-width:0;display:flex;flex-direction:column;gap:8px;transition:border-color .15s,transform .15s}
.cards>div:hover{border-color:var(--line2);transform:translateY(-2px)}
.cards h3 a{color:var(--text)}
.ico{width:36px;height:36px;border-radius:10px;display:grid;place-items:center;background:color-mix(in srgb,var(--blue) 12%,transparent);color:var(--blue);font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600;font-size:var(--t-sub)}
.tag{display:inline-block;font-family:var(--mono);font-size:var(--t-cap);color:var(--soft);background:var(--bg2);border:1px solid var(--line);border-radius:6px;padding:2px 8px;margin:0 4px 4px 0}
pre.code{margin:0;background:var(--bg2);border:1px solid var(--line);border-radius:10px;padding:16px;overflow-x:auto;font-size:var(--t-foot);color:var(--text);white-space:pre}
.plans{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:16px;margin:16px 0}
.plans>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:24px 20px;display:flex;flex-direction:column;gap:12px}
.plans .price{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title2);font-weight:600}
.plans ul{margin:0;padding-left:16px;color:var(--soft)}.plans li{margin:4px 0}
.plans .best{border-color:color-mix(in srgb,var(--blue) 55%,transparent);box-shadow:0 0 0 1px color-mix(in srgb,var(--blue) 25%,transparent),0 12px 40px color-mix(in srgb,var(--blue) 8%,transparent)}
.faq details{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 20px;margin:12px 0}
.faq summary{cursor:pointer;font-weight:600;font-size:var(--t-head)}
.faq p{color:var(--soft);margin:12px 0 0}
.hero2{position:relative;display:grid;grid-template-columns:minmax(0,1.05fr) minmax(0,1fr);gap:44px;align-items:center;padding:64px 0 32px}
.hero2::before{content:"";position:absolute;inset:-48px -48px -36px -24px;background:url(/home-hero-3d.webp) right center/cover no-repeat;opacity:.62;pointer-events:none;z-index:0;-webkit-mask-image:radial-gradient(ellipse 78% 82% at 72% 48%,#000 32%,transparent 80%);mask-image:radial-gradient(ellipse 78% 82% at 72% 48%,#000 32%,transparent 80%)}
.hero2>*{position:relative;z-index:1}
.hero2 h1{font-size:var(--t-hero);line-height:1.02;letter-spacing:var(--tight);margin:0}
.hero2 h1 em{font-style:normal;color:var(--blue)}
.hero2 .sub{font-size:var(--t-title3);color:var(--soft);margin:20px 0 24px;max-width:560px}
.ais.left{justify-content:flex-start}.tkn{display:flex;flex-wrap:wrap;gap:4px 16px;margin-top:4px;font-size:var(--t-sub)}.tkn a{color:var(--blue);padding:6px 0}
.hero-r{position:relative}
.hero-r .glow{position:absolute;inset:-30px 0;background:radial-gradient(closest-side,color-mix(in srgb,var(--blue) 22%,transparent),transparent 70%),radial-gradient(closest-side at 70% 80%,color-mix(in srgb,var(--blue) 16%,transparent),transparent 70%);z-index:0}
.hero-r .chat{position:relative;z-index:1;background:rgba(19,21,25,.82);backdrop-filter:blur(14px);-webkit-backdrop-filter:blur(14px)}.hero-r .msgs{height:clamp(280px,calc(100vh - 350px),400px);min-height:0;overflow-y:auto;scrollbar-width:none;justify-content:flex-start}.hero-r .msgs::-webkit-scrollbar{display:none}
.trust{display:flex;flex-wrap:wrap;gap:8px 16px;margin-top:16px;color:var(--soft);font-size:var(--t-sub)}.trust span{color:var(--soft)}
.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(170px,1fr));gap:12px;margin:16px 0 0}
.stats>div{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px 16px;display:flex;flex-direction:column;gap:4px}
.stats b{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title)}.stats span{color:var(--mute);font-size:var(--t-sub)}
.how{display:grid;grid-template-columns:minmax(0,1.2fr) minmax(0,1fr) minmax(0,1fr);gap:16px}
.addcard.mini{margin-top:16px;padding:16px;background:var(--bg2)}
.topics{display:grid;grid-template-columns:repeat(5,minmax(0,1fr));gap:12px}
.topic{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px;display:flex;flex-direction:column;gap:8px}
.topic h3{font-size:var(--t-sub);color:var(--blue);text-transform:none;letter-spacing:0;margin-bottom:4px}
.qchip{background:var(--bg2);border:1px solid var(--line);border-radius:10px;padding:8px 12px;font-size:var(--t-sub);color:var(--text)}
@media (max-width:1000px){.hero2{grid-template-columns:minmax(0,1fr);padding:40px 0 20px}.hero2 h1{font-size:var(--t-large)}.hero2 .sub{font-size:var(--t-head)}.stats{grid-template-columns:repeat(2,minmax(0,1fr))}.how,.topics{grid-template-columns:minmax(0,1fr)}}
.demo{display:grid;grid-template-columns:minmax(0,.8fr) minmax(0,1.6fr);gap:16px;align-items:start}
.addcard{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:20px;display:flex;flex-direction:column;gap:12px}
.addcard label{display:flex;flex-direction:column;gap:8px;font-size:var(--t-foot);color:var(--mute)}
.fake{background:var(--bg2);border:1px solid var(--line2);border-radius:10px;padding:8px 12px;color:var(--text);font-size:var(--t-sub);word-break:break-all}
.fakebtn{align-self:flex-start;background:var(--text);color:var(--bg);border-radius:10px;padding:8px 16px;font-weight:600;font-size:var(--t-sub)}
.chat{background:var(--card);border:1px solid var(--line2);border-radius:18px;overflow:hidden}
.chatbar{display:flex;align-items:center;gap:12px;padding:12px 16px;border-bottom:1px solid var(--line);font-size:var(--t-sub);color:var(--soft)}
.chatbar .dots{display:flex;gap:8px}.chatbar .dots i{width:10px;height:10px;border-radius:50%;background:var(--line2);display:block}
.chatbar .conn{margin-left:auto;display:flex;align-items:center;gap:8px;font-size:var(--t-foot);color:var(--green)}
.msgs{padding:24px 20px;min-height:300px;display:flex;flex-direction:column;gap:12px}
.msg{max-width:85%;padding:12px 16px;border-radius:16px;font-size:var(--t-head);line-height:1.55}
.msg.me{align-self:flex-end;background:var(--card2);color:var(--text);border-bottom-right-radius:6px}
.msg.ai{align-self:flex-start;background:transparent;color:var(--text);padding-left:0;max-width:95%;white-space:pre-line}
.toolchip{align-self:flex-start;display:inline-flex;align-items:center;gap:8px;font-size:var(--t-foot);color:var(--soft);background:var(--card);border:1px solid var(--line);border-radius:999px;padding:4px 12px}
.spin{width:10px;height:10px;border-radius:50%;background:var(--green)}
.spin.on{background:transparent;border:2px solid var(--line2);border-top-color:var(--blue);animation:sp .8s linear infinite}
@keyframes sp{to{transform:rotate(360deg)}}
.composer{display:flex;align-items:center;gap:12px;margin:0 16px 16px;border:1px solid var(--line2);border-radius:14px;padding:12px 16px;background:var(--bg2);font-size:var(--t-sub)}
.composer .send{margin-left:auto;width:30px;height:30px;border-radius:9px;display:grid;place-items:center;background:var(--text);color:var(--bg);font-weight:600}
@media (max-width:900px){.demo{grid-template-columns:minmax(0,1fr)}.msgs{min-height:340px}}
.chk{display:inline-flex;align-items:center;gap:8px;color:var(--soft);font-size:var(--t-sub);cursor:pointer}.chk input{height:auto;width:16px;height:16px;accent-color:var(--blue)}
.grade{display:inline-grid;place-items:center;min-width:26px;height:22px;padding:0 8px;border-radius:6px;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600;font-size:var(--t-foot);background:var(--bg2);border:1px solid var(--line2)}
.pager{display:flex;align-items:center;gap:16px;justify-content:center;margin:12px 0}
h1,.title,.hero2 h1,.bcard h3,.cta h2{font-family:var(--font)}
.section>h2,.title{font-size:var(--t-large);line-height:1.08;letter-spacing:var(--tight)}
.bento{display:grid;grid-template-columns:minmax(0,1.3fr) minmax(0,1fr);gap:16px;margin-top:20px}
.bcard{background:var(--card);border:1px solid var(--line);border-radius:22px;padding:32px;min-width:0;overflow:hidden;display:flex;flex-direction:column;gap:16px}
.bcard.flat{padding:24px;margin:8px 0 16px}
.bcard.wide{grid-column:1/-1;display:grid;grid-template-columns:minmax(0,.75fr) minmax(0,1.7fr);align-items:center;gap:24px}
.bcard.wide>div:first-child{display:flex;flex-direction:column;gap:16px}
.bcard h3{font-size:var(--t-large);line-height:1.08;letter-spacing:var(--tight);font-weight:600}
.bcard p{color:var(--mute);font-size:var(--t-head);line-height:1.6;margin:0}
.chip{display:inline-flex;align-items:center;gap:8px;align-self:flex-start;background:var(--bg2);border:1px solid var(--line2);border-radius:12px;padding:8px 12px;font-weight:600;font-size:var(--t-sub);color:var(--text)}
.flow{stroke-dasharray:34 900;stroke-dashoffset:934;animation:flow 3.2s linear infinite}
@keyframes flow{to{stroke-dashoffset:0}}
.grow{transform-box:fill-box;transform-origin:50% 100%;animation:grow 1s cubic-bezier(.2,.8,.2,1) both}
@keyframes grow{from{transform:scaleY(.04);opacity:.2}}
@media (prefers-reduced-motion:reduce){.flow,.grow,.spin.on{animation:none}}
@media (max-width:900px){.bento,.bcard.wide{grid-template-columns:minmax(0,1fr)}.bcard{padding:24px}.bcard h3{font-size:var(--t-title)}.section>h2,.title{font-size:var(--t-title)}}
.faq details{background:none;border:0;border-bottom:1px solid var(--line);border-radius:0;padding:20px 4px;margin:0}
.faq details:first-of-type{border-top:1px solid var(--line)}
.faq summary{list-style:none;display:flex;justify-content:space-between;align-items:center;font-size:var(--t-head);font-weight:400}
.faq summary::-webkit-details-marker{display:none}
.faq summary:after{content:"+";font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title3);color:var(--mute);transition:transform .2s}
.faq details[open] summary:after{transform:rotate(45deg);color:var(--blue)}
.faq p{max-width:760px;font-size:var(--t-head)}
pre.code{padding-right:78px}
.btbnow{display:flex;flex-wrap:wrap;gap:12px}.btbnow>div{background:var(--bg2);border:1px solid var(--line);border-radius:12px;padding:12px 16px;min-width:0}
.goal{border-left:3px solid var(--blue);padding:4px 0 4px 16px}.goal p{margin:8px 0 0;color:var(--soft)}
.steps2{margin:4px 0 8px;padding-left:24px;color:var(--soft);font-size:var(--t-head);line-height:1.9}
.asks{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 24px;border-top:1px solid var(--line)}
.askrow{display:flex;justify-content:space-between;align-items:center;gap:16px;padding:16px 4px;border-bottom:1px solid var(--line);color:var(--text);font-size:var(--t-head);transition:color .15s,padding .15s}
.askrow .mono{color:var(--mute);font-size:var(--t-foot);white-space:nowrap}
.askrow:hover{color:#fff;padding-left:12px}.askrow:hover .mono{color:var(--blue)}
.hero2 .mcpurl{margin-top:24px}
@media (max-width:900px){.asks{grid-template-columns:minmax(0,1fr)}.askrow{font-size:var(--t-head)}.askrow .mono{display:none}}
.sumcard2{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:4px 16px;margin:12px 0}.sumcard2 .sr1{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;padding:12px 0;border-bottom:1px solid var(--line)}.sumcard2 .sr1 .vals{text-align:right;min-width:0}.sumcard2 .mline{display:flex;flex-direction:column;align-items:flex-end;margin-top:0}.sumcard2 .amt{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title3);font-weight:600;overflow-wrap:anywhere}.sumcard2 .mline .muted{font-size:var(--t-foot)}
.qdet{border:0}.sumcard2 .qdet{padding:0;margin:0;background:none;border:0}.sumcard2 .qdet summary,.qdet summary{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:12px 0;cursor:pointer;list-style:none;color:var(--soft);font-size:var(--t-sub)}.qdet summary::-webkit-details-marker{display:none}.qdet[open] summary .chev{transform:rotate(-135deg)}
.qr{display:flex;justify-content:space-between;align-items:baseline;gap:12px;padding:8px 0;border-bottom:1px solid var(--line)}.qr:last-of-type{border-bottom:0}.qr span{color:var(--mute);font-size:var(--t-sub)}.qr b{font-weight:400;text-align:right;overflow-wrap:anywhere}
.stepsd{background:var(--card);border:1px solid var(--line);border-radius:14px;margin:12px 0;overflow:hidden}.stepsd>summary{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:16px 16px;cursor:pointer;list-style:none;font-weight:600}.stepsd>summary::-webkit-details-marker{display:none}.stepsd>summary>span:nth-child(2){font-weight:400;font-size:var(--t-sub);margin-left:auto}.stepsd[open]>summary .chev{transform:rotate(-135deg)}.cnt{color:var(--mute);font-weight:400;margin-left:4px}
.chev{width:7px;height:7px;border-right:2px solid var(--mute);border-bottom:2px solid var(--mute);transform:rotate(45deg) translateY(-2px);display:inline-block;flex:none}
.signbar{display:flex;flex-wrap:wrap;gap:12px 16px;align-items:center;margin:16px 0}.signbar button#sign{min-width:220px}.signbar .muted{font-size:var(--t-sub)}
.signtop h1{font-size:var(--t-title2);margin:0}
@media (max-width:1000px){.signbar{position:fixed;left:0;right:0;bottom:calc(66px + env(safe-area-inset-bottom));z-index:55;margin:0;padding:12px 12px;background:var(--card2);border-top:1px solid var(--line2);flex-direction:column;align-items:stretch;gap:8px;box-shadow:0 -10px 30px rgba(0,0,0,.25)}.signbar button#sign{width:100%;height:50px;min-width:0}.signbar .muted{text-align:center;font-size:var(--t-foot)}main:has(.signbar){padding-bottom:170px}.signtop h1{font-size:var(--t-title3)}.sumcard2,.stepsd{border-radius:0;border-left:0;border-right:0;margin-left:-6px;margin-right:-6px}.sumcard2{padding:2px 12px}}
.sumcard{display:grid;grid-template-columns:minmax(0,1fr) auto minmax(0,1fr) minmax(0,.8fr);gap:16px;align-items:center;background:var(--card);border:1px solid var(--line2);border-radius:16px;padding:24px 24px;margin:8px 0 16px}
.sumcard .arrow{font-size:var(--t-title);color:var(--blue)}
.sumcard .mline{display:flex;flex-direction:column;margin-top:8px}
.sumcard .amt{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title2);font-weight:600}
.sumcard .side{border-left:1px solid var(--line);padding-left:16px}
@media (max-width:900px){.sumcard{grid-template-columns:minmax(0,1fr)}.sumcard .arrow{transform:rotate(90deg);justify-self:start}.sumcard .side{border-left:0;padding-left:0}}
.cta{position:relative;overflow:hidden;margin:24px 0 0;padding:34px 28px;border-radius:16px;text-align:center;background:var(--card);border:1px solid var(--line)}
.bcard .art3d{width:100%;aspect-ratio:4/3;object-fit:cover;border-radius:14px;margin-top:auto;display:block;border:1px solid rgba(255,255,255,.07)}
/* ---- Rewritten Home Page (.hm-*) ---- */

.hm-head{display:flex;flex-direction:column;gap:6px;max-width:760px;margin-bottom:16px}
.hm-head h2{font-family:var(--font);font-size:var(--t-large);line-height:1.1;letter-spacing:var(--tight);margin:0;color:var(--text)}
.hm-head p{font-size:var(--t-head);line-height:1.55;color:var(--soft);margin:0}






.hm-ctas{display:flex;flex-wrap:wrap;gap:10px;align-items:center}
.hm-endbar{display:flex;flex-wrap:wrap;gap:8px;align-items:center;background:var(--card);border:1px solid var(--line2);border-radius:12px;padding:7px 10px 7px 14px;max-width:540px}
.hm-endbar .lbl{font-size:var(--t-cap);font-weight:600;color:var(--mute);text-transform:none;letter-spacing:0}
.hm-endbar code{font-size:var(--t-sub);color:var(--text);flex:1;min-width:160px;overflow-wrap:anywhere}
.hm-endbar button{height:30px;padding:0 12px;font-size:var(--t-foot);border-radius:8px}
.hm-term{background:var(--card);border:1px solid var(--line2);border-radius:16px;overflow:hidden}

.hm-tabs{display:inline-flex;background:var(--bg2);border:1px solid var(--line);border-radius:9px;padding:3px;gap:3px}
.hm-tab{height:26px;padding:0 10px;border:0;border-radius:6px;background:transparent;color:var(--soft);font-size:var(--t-foot);font-weight:600;cursor:pointer;transition:background .15s,color .15s}
.hm-tab:hover{color:var(--text);transform:none}
.hm-tab.on{background:var(--card);color:var(--text);border:1px solid var(--line)}







@media (max-width:640px){}

















.hm-lcard{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:20px;display:flex;flex-direction:column;gap:14px}
.hm-lcard h3{font-family:var(--font);font-size:var(--t-title3);margin:0}














.hm-conn-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px}








.hm-faqgrid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px}
.hm-faqcard{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:22px 24px}
.hm-faqcard h3{font-size:var(--t-head);font-weight:600;margin:0 0 8px;color:var(--text)}
.hm-faqcard p{font-size:var(--t-sub);line-height:1.6;color:var(--soft);margin:0}

html[data-theme=light] .hm-term{background:var(--card);border-color:var(--line);box-shadow:0 8px 24px rgba(20,23,28,.07)}

html[data-theme=light] .hm-endbar{background:var(--card)}


html[data-theme=light] .cta{background:var(--card);border:1px solid var(--line);box-shadow:none}
html[data-theme=light] .cta h2{color:var(--text);text-shadow:none}
html[data-theme=light] .cta p{color:var(--soft)!important}
html[data-theme=light] .cta .btn.go{background:var(--text);color:var(--bg)}
html[data-theme=light] .cta .btn:not(.go){background:var(--bg2);color:var(--text);border-color:var(--line2)}
html[data-theme=light] .cta .btn:not(.go):hover{background:var(--card2);border-color:var(--line2)}
@media (max-width:1020px){.hm-conn-grid{grid-template-columns:minmax(0,1fr)}}
@media (max-width:640px){






  .hm-ctas{gap:8px}
  .hm-ctas .btn{flex:1 1 110px;height:36px;min-height:36px;padding:0 12px;font-size:var(--t-sub);justify-content:center}
  .hm-endbar{padding:6px 8px;gap:6px;border-radius:10px}
  .hm-endbar code{min-width:0;font-size:var(--t-cap)}
  .hm-endbar button{height:28px;min-height:28px;padding:0 10px;font-size:var(--t-cap)}
  .hm-term{border-radius:16px}





  .hm-head{margin-bottom:18px;gap:8px}
  .hm-head h2{font-size:var(--t-title);line-height:1.1}
  .hm-head p{font-size:var(--t-head);line-height:1.55}





.hm-lcard{padding:18px 16px;border-radius:16px;gap:14px}


  .hm-lcard h3{font-size:var(--t-title3)}










.hm-faqgrid{grid-template-columns:minmax(0,1fr);gap:12px}
.hm-faqcard{padding:16px;border-radius:14px}

  .hm-faqcard h3{font-size:var(--t-head)}
  .cta h2{font-size:var(--t-title2);margin-bottom:14px}
}
/* ---- Redesigned Pricing Page (.pr-*) ---- */
.pr-wrap{display:flex;flex-direction:column;gap:28px;padding:16px 0 24px}
.pr-hero{display:flex;flex-direction:column;gap:8px;max-width:760px}
.pr-hero h1{font-family:var(--font);font-size:var(--t-hero);line-height:1.06;letter-spacing:var(--tight);margin:0}
.pr-hero h1 em{font-style:normal;color:var(--blue)}
.pr-hero p{font-size:var(--t-head);line-height:1.55;color:var(--soft);margin:0}
.pr-card h2{font-size:var(--t-head);margin:0;color:var(--soft)}.pr-card .pr-price b{font-size:var(--t-large)}.pr-list li:has(>b)::before{content:none}.pr-list li>b{font-weight:600;color:var(--text)}.pr-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:14px;align-items:stretch}
.pr-card{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:20px;display:flex;flex-direction:column;gap:12px;position:relative;overflow:hidden}
.pr-card.hot{background:var(--card);border-color:var(--blue);box-shadow:0 0 0 1px var(--blue)}
.pr-top{display:flex;justify-content:space-between;align-items:center;gap:8px}
.pr-top h2{font-family:var(--font);font-size:var(--t-title3);font-weight:600;margin:0;color:var(--text)}
.pr-badge{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-cap);font-weight:600;padding:3px 9px;border-radius:999px;background:var(--bg2);border:1px solid var(--line2);color:var(--soft)}
.pr-card.hot .pr-badge{background:color-mix(in srgb,var(--blue) 18%,transparent);border-color:color-mix(in srgb,var(--blue) 45%,transparent);color:var(--blue)}
.pr-price{display:flex;align-items:baseline;gap:6px}
.pr-price b{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-large);font-weight:600;letter-spacing:var(--tight);color:var(--text)}
.pr-price span{font-size:var(--t-sub);color:var(--mute)}
.pr-desc{font-size:var(--t-sub);line-height:1.5;color:var(--soft);margin:0;min-height:40px}
.pr-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:10px;font-size:var(--t-sub);color:var(--soft)}
.pr-list li{display:flex;gap:9px;align-items:flex-start;line-height:1.45}
.pr-list li::before{content:"✓";color:var(--green);font-weight:600;flex:none}
.pr-act{margin-top:auto;padding-top:8px;display:flex;flex-direction:column;gap:8px}
.pr-act .btn{width:100%}
.pr-econ{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:18px}
.pr-ecard{background:var(--card);border:1px solid var(--line);border-radius:20px;padding:26px 28px;display:flex;flex-direction:column;gap:14px}
.pr-ecard.btb{border-color:color-mix(in srgb,var(--green) 40%,transparent);background:var(--card)}
.pr-ecard h3{font-family:var(--font);font-size:var(--t-title2);margin:0;display:flex;justify-content:space-between;align-items:center;gap:12px}
.pr-erow{display:flex;justify-content:space-between;gap:12px;padding:10px 0;border-bottom:1px solid var(--line);font-size:var(--t-sub);color:var(--soft)}
.pr-erow:last-of-type{border-bottom:0}
.pr-erow b{font-family:var(--font);font-variant-numeric:tabular-nums;color:var(--text);font-weight:600;white-space:nowrap}
.pr-ecard.btb .pr-erow b{color:var(--green)}
.pr-bands{display:grid;grid-template-columns:repeat(5,minmax(0,1fr));gap:14px}
.pr-band{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:18px;display:flex;flex-direction:column;gap:10px}
.pr-bandhead{display:flex;justify-content:space-between;align-items:baseline;gap:8px;padding-bottom:10px;border-bottom:1px solid var(--line)}
.pr-bandhead b{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title3);color:var(--text)}
.pr-bandhead span{font-size:var(--t-foot);font-weight:600;color:var(--blue)}
.pr-band p{font-size:var(--t-foot);color:var(--mute);margin:0;line-height:1.45}
.pr-tools{display:flex;flex-wrap:wrap;gap:6px}
.pr-tool{font-family:var(--mono);font-size:var(--t-cap);color:var(--soft);background:var(--bg2);border:1px solid var(--line);border-radius:7px;padding:3px 7px}
.pr-tool:hover{border-color:var(--blue);color:var(--text)}
.pr-chains{display:flex;flex-wrap:wrap;gap:8px}
.pr-chain{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);color:var(--text);background:var(--bg2);border:1px solid var(--line2);border-radius:999px;padding:5px 12px}
html[data-theme=light] .pr-hero h1 em{background:none;color:var(--blue)}
html[data-theme=light] .pr-card.hot{background:var(--card);box-shadow:0 12px 40px rgba(20,23,28,.06)}
html[data-theme=light] .pr-ecard.btb{background:var(--card)}
@media (max-width:1100px){.pr-grid{grid-template-columns:repeat(3,minmax(0,1fr));gap:10px}.pr-bands{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media (max-width:720px){
  .pr-wrap{gap:36px;padding:16px 0 28px}
  .pr-hero h1{font-size:var(--t-title);line-height:1.08}
  .pr-hero p{font-size:var(--t-head)}
  .pr-grid,.pr-econ,.pr-bands{grid-template-columns:minmax(0,1fr);gap:12px}
  .pr-card,.pr-ecard{padding:20px 16px;border-radius:16px;gap:12px}
  .pr-desc{min-height:0}
  .pr-price b{font-size:var(--t-title)}
  .pr-ecard h3{font-size:var(--t-title3);flex-wrap:wrap;gap:6px}
  .pr-erow{font-size:var(--t-sub);gap:8px}
  .pr-band{padding:14px;border-radius:14px}
  .pr-bandhead b{font-size:var(--t-title3)}
}
/* ---- Playground (/try, .tr-*) ---- */
.tr-wrap{display:flex;flex-direction:column;gap:14px;padding:16px 0 32px}
.tr-top{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:baseline;gap:8px 16px}
.tr-top h1{font-size:var(--t-title2);line-height:1.15;margin:0}
.tr-top p{margin:0;color:var(--soft);font-size:var(--t-sub)}
.tr-presets{display:flex;flex-wrap:wrap;gap:6px;align-items:center}
.tr-preset{height:32px;padding:0 11px;border-radius:8px;font-size:var(--t-foot);background:var(--card);border:1px solid var(--line);color:var(--soft);cursor:pointer}
.tr-preset:hover{border-color:var(--line2);color:var(--text);background:var(--card2)}
.tr-mobpick{display:none}
.tr-mobpick select{width:100%}
.tr-shell{display:grid;grid-template-columns:250px minmax(0,1fr);gap:14px;align-items:start}
.tr-side{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:10px;display:flex;flex-direction:column;gap:8px;position:sticky;top:76px;max-height:calc(100vh - 104px)}
.tr-search{width:100%;height:36px;border-radius:8px;background:var(--bg2);border:1px solid var(--line);color:var(--text);padding:0 10px;font-size:var(--t-sub)}
.tr-list{overflow-y:auto;display:flex;flex-direction:column;gap:2px}
.tr-item{width:100%;height:auto;padding:7px 9px;border-radius:8px;border:1px solid transparent;background:transparent;color:var(--soft);display:flex;justify-content:space-between;align-items:center;gap:8px;text-align:left;cursor:pointer;font-size:var(--t-foot)}
.tr-item:hover{background:var(--bg2);color:var(--text);transform:none}
.tr-item.on{background:var(--card2);border-color:var(--line2);color:var(--text)}
.tr-item .tn{font-family:var(--mono);font-weight:400;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.tr-item .tp{font-family:var(--mono);font-size:var(--t-cap);color:var(--mute);flex:none}
.tr-main{display:flex;flex-direction:column;gap:14px;min-width:0}
.tr-panel{background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden}
.tr-phead{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:8px 12px;padding:12px 16px;border-bottom:1px solid var(--line)}
.tr-title{display:flex;flex-wrap:wrap;align-items:center;gap:8px;min-width:0}
.tr-title code{font-size:var(--t-head);font-weight:600;color:var(--text);overflow-wrap:anywhere}
.tr-desc{padding:10px 16px 0;font-size:var(--t-sub);color:var(--soft);line-height:1.5;margin:0}
.tr-body{padding:14px 16px;display:flex;flex-direction:column;gap:12px}
.tr-bar{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:8px}
.tr-fields{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px}
.tr-fld{display:flex;flex-direction:column;gap:4px;min-width:0}
.tr-fld label{font-size:var(--t-foot);font-weight:600;color:var(--text);display:flex;align-items:center;gap:6px}
.tr-fld label em{font-style:normal;color:var(--red);font-size:var(--t-cap)}
.tr-fld label span{font-family:var(--mono);font-size:var(--t-cap);color:var(--mute);font-weight:400;margin-left:auto}
.tr-fld small{font-size:var(--t-cap);color:var(--mute);line-height:1.35}
.tr-jsonin{width:100%;min-height:120px;font-family:var(--mono);font-size:var(--t-sub);line-height:1.5;background:var(--bg2);border:1px solid var(--line);border-radius:8px;color:var(--text);padding:12px;resize:vertical}
.tr-runrow{display:flex;flex-wrap:wrap;gap:8px;align-items:center}
.tr-keyin{flex:1 1 180px;max-width:280px;height:38px;font-family:var(--mono);font-size:var(--t-foot)}
.tr-meta{display:flex;flex-wrap:wrap;gap:8px;align-items:center;font-family:var(--mono);font-size:var(--t-foot);color:var(--mute)}
.tr-status{padding:2px 8px;border-radius:6px;font-weight:600;font-size:var(--t-cap)}
.tr-status.ok{color:var(--green);background:color-mix(in srgb,var(--green) 12%,transparent)}
.tr-status.err{color:var(--red);background:rgba(229,130,106,.12)}
.tr-out{margin:0;background:var(--bg2);padding:14px 16px;font-family:var(--mono);font-size:var(--t-foot);line-height:1.55;color:var(--text);overflow:auto;max-height:520px;white-space:pre}
.tr-out .jk{color:var(--blue)}.tr-out .js{color:var(--green)}.tr-out .jn{color:var(--text)}.tr-out .jb{color:var(--red)}
.tr-empty{padding:28px 16px;text-align:center;color:var(--mute);font-size:var(--t-sub)}
@media (max-width:960px){
  .tr-shell{grid-template-columns:minmax(0,1fr)}
  .tr-side{display:none}
  .tr-mobpick{display:block}
  .tr-fields{grid-template-columns:minmax(0,1fr)}
}
@media (max-width:640px){
  .tr-wrap{gap:10px;padding:8px 0 24px}
  .tr-top h1{font-size:var(--t-title3)}
  .tr-presets{flex-wrap:nowrap;overflow-x:auto;padding-bottom:2px;-webkit-overflow-scrolling:touch}
  .tr-preset{flex:0 0 auto}
  .tr-phead,.tr-body{padding:12px}
  .tr-desc{padding:8px 12px 0;font-size:var(--t-sub)}
  .tr-runrow .btn.go{flex:1 1 100%;width:100%}
  .tr-keyin{flex:1 1 100%;max-width:none}
  .tr-out{padding:12px;font-size:var(--t-cap);max-height:360px}
}
/* ---- Redesigned Data Catalog (/data, .dt-*) ---- */
.dt-wrap{display:flex;flex-direction:column;gap:24px;padding:16px 0 24px}
.dt-hero{display:flex;flex-direction:column;gap:8px;max-width:780px}
.dt-hero h1{font-family:var(--font);font-size:var(--t-hero);line-height:1.06;letter-spacing:var(--tight);margin:0}
.dt-hero h1 em{font-style:normal;color:var(--blue)}
.dt-hero p{font-size:var(--t-head);line-height:1.55;color:var(--soft);margin:0}
.dt-stats{display:grid;grid-template-columns:repeat(5,minmax(0,1fr));gap:10px}
.dt-stat{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:14px 16px;display:flex;flex-direction:column;gap:3px}
.dt-stat b{font-family:var(--font);font-size:var(--t-title2);font-weight:600;color:var(--text);font-variant-numeric:tabular-nums}
.dt-stat span{font-size:var(--t-foot);color:var(--mute)}
.dt-nav{display:flex;flex-wrap:wrap;gap:6px}
.dt-pill{display:inline-flex;align-items:center;gap:6px;padding:6px 12px;border-radius:999px;background:var(--card);border:1px solid var(--line2);color:var(--soft);font-size:var(--t-foot);font-weight:400}
.dt-pill:hover{border-color:var(--blue);color:var(--text);background:var(--card2)}
.dt-pill span{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-cap);color:var(--mute);background:var(--bg2);padding:1px 6px;border-radius:999px}
.dt-list{display:flex;flex-direction:column;gap:14px}
.dt-card{background:var(--card);border:1px solid var(--line);border-radius:14px;overflow:hidden;scroll-margin-top:72px}
.dt-head{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:10px;padding:14px 18px;border-bottom:1px solid var(--line);background:var(--well)}
.dt-head-l{display:flex;flex-wrap:wrap;align-items:center;gap:10px}
.dt-head h2{font-family:var(--font);font-size:var(--t-title3);font-weight:600;margin:0;color:var(--text)}
.dt-grid{display:grid;grid-template-columns:minmax(0,1.25fr) minmax(0,1fr);gap:0}
.dt-left{padding:16px 18px;border-right:1px dashed var(--line);display:flex;flex-direction:column;gap:12px;min-width:0}
.dt-left p{margin:0;color:var(--soft);font-size:var(--t-sub);line-height:1.55}
.dt-right{padding:16px 18px;background:var(--well);display:flex;flex-direction:column;gap:12px;min-width:0}
.dt-tbl{width:100%;border-collapse:collapse}
.dt-tbl th{font-size:var(--t-cap);color:var(--mute);padding:8px 10px;border-bottom:1px solid var(--line)}
.dt-tbl td{padding:10px 10px;border-bottom:1px solid var(--line);font-size:var(--t-sub);vertical-align:middle}
.dt-tbl tr:last-child td{border-bottom:0}
.dt-m{font-family:var(--mono);font-size:var(--t-cap2);font-weight:600;padding:2px 6px;border-radius:5px;margin-right:6px;display:inline-block}
.dt-m.get{color:var(--green);background:color-mix(in srgb,var(--green) 12%,transparent);border:1px solid color-mix(in srgb,var(--green) 28%,transparent)}
.dt-m.mcp{color:var(--blue);background:color-mix(in srgb,var(--blue) 12%,transparent);border:1px solid color-mix(in srgb,var(--blue) 28%,transparent)}
.dt-price{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);color:var(--mute);white-space:nowrap}
.dt-try{font-size:var(--t-foot);font-weight:600;color:var(--blue);white-space:nowrap}
html[data-theme=light] .dt-hero h1 em{background:none;color:var(--blue)}
html[data-theme=light] .dt-head,html[data-theme=light] .dt-right{background:var(--bg2)}
@media (max-width:1040px){.dt-stats{grid-template-columns:repeat(3,minmax(0,1fr))}.dt-grid{grid-template-columns:minmax(0,1fr)}.dt-left{border-right:0;border-bottom:1px solid var(--line)}}
@media (max-width:640px){
  .dt-wrap{gap:28px;padding:16px 0 28px}
  .dt-hero h1{font-size:var(--t-title);line-height:1.08}
  .dt-hero p{font-size:var(--t-head)}
  .dt-stats{grid-template-columns:repeat(2,minmax(0,1fr));gap:10px}
  .dt-stat{padding:14px;border-radius:14px}
  .dt-stat b{font-size:var(--t-title3)}
  .dt-nav{flex-wrap:nowrap;overflow-x:auto;padding-bottom:4px;-webkit-overflow-scrolling:touch}
  .dt-pill{flex:0 0 auto;padding:7px 12px;font-size:var(--t-foot)}
  .dt-card{border-radius:16px}
  .dt-head,.dt-left,.dt-right{padding:16px 14px}
  .dt-head h2{font-size:var(--t-title3)}
  .dt-tbl,.dt-tbl tbody{display:block;width:100%}
  .dt-tbl thead{display:none}
  .dt-tbl tr{display:flex;flex-wrap:wrap;align-items:center;gap:6px 10px;padding:10px 0;border-bottom:1px solid var(--line)}
  .dt-tbl tr:last-child{border-bottom:0}
  .dt-tbl td{padding:0;border:0;font-size:var(--t-foot)}
  .dt-tbl td:nth-child(1){flex:1 1 100%;font-weight:600}
  .dt-tbl td:nth-child(2){flex:1 1 100%;overflow-wrap:anywhere}
  .dt-tbl td:nth-child(3){margin-right:auto}
  .dt-tbl td:nth-child(4){margin-left:auto}
}
/* ---- Redesigned Account Console (/account, .ac-*) ---- */
.ac-wrap{display:flex;flex-direction:column;gap:18px;padding:16px 0 28px}
.ac-gate{display:grid;grid-template-columns:minmax(0,1.15fr) minmax(0,1fr);gap:16px;align-items:stretch}
.ac-gcard{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:24px;display:flex;flex-direction:column;gap:14px;position:relative;overflow:hidden}
.ac-gcard.hero-in{background:var(--card);border-color:var(--line2)}
.ac-gcard h1{font-family:var(--font);font-size:var(--t-large);line-height:1.06;letter-spacing:var(--tight);margin:0}
.ac-gcard p{font-size:var(--t-head);line-height:1.6;color:var(--soft);margin:0}
.ac-trust{display:flex;flex-wrap:wrap;gap:10px 18px;font-size:var(--t-sub);color:var(--mute);margin-top:4px}
.ac-trust span{display:inline-flex;align-items:center;gap:6px}
.ac-trust span::before{content:"✓";color:var(--green);font-weight:600}
.ac-perks{display:flex;flex-direction:column;gap:12px;margin-top:auto}
.ac-perk{background:var(--bg2);border:1px solid var(--line);border-radius:14px;padding:14px 16px}
.ac-perk b{display:block;font-size:var(--t-head);color:var(--text);margin-bottom:2px}
.ac-perk span{font-size:var(--t-sub);color:var(--soft);line-height:1.45}
.ac-head{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:14px}
.ac-head h1{font-family:var(--font);font-size:var(--t-large);letter-spacing:var(--tight);margin:6px 0 0}
.ac-walpill{display:inline-flex;align-items:center;gap:10px;background:var(--card);border:1px solid var(--line2);border-radius:999px;padding:6px 8px 6px 14px;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);color:var(--text)}
.ac-walpill button{height:28px;padding:0 10px;font-size:var(--t-cap);border-radius:999px}
.ac-toast{padding:12px 16px;border-radius:12px;background:color-mix(in srgb,var(--blue) 10%,transparent);border:1px solid color-mix(in srgb,var(--blue) 32%,transparent);color:var(--text);font-size:var(--t-sub)}
.ac-toast.ok{background:color-mix(in srgb,var(--green) 10%,transparent);border-color:color-mix(in srgb,var(--green) 35%,transparent);color:var(--green)}
.ac-toast.err{background:rgba(229,130,106,.12);border-color:rgba(229,130,106,.38);color:var(--red)}
#in:not([hidden]){display:flex;flex-direction:column;gap:18px}.ac-walpill{max-width:100%;min-width:0}.ac-walpill #wallet{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}@media (max-width:640px){.ac-head>div:last-child{display:grid!important;grid-template-columns:1fr 1fr;width:100%}.ac-head .ac-walpill{grid-column:1/-1;order:-1;flex-wrap:nowrap;justify-content:space-between}.ac-head #copywal{flex:none}}.ac-sum{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));background:var(--card);border:1px solid var(--line);border-radius:18px}.ac-sum>div{padding:18px 20px;min-width:0}.ac-sum>div+div{border-left:1px solid var(--line)}.ac-sum .v{font-size:var(--t-title2);font-weight:600;margin:4px 0;overflow-wrap:anywhere}.ac-sum small{font-size:var(--t-foot);color:var(--mute)}
.ac-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px;align-items:start}
.ac-col{display:flex;flex-direction:column;gap:16px;min-width:0}
.ac-card{background:var(--card);border:1px solid var(--line);border-radius:18px;overflow:hidden;min-width:0}
.ac-chead{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:15px 18px;border-bottom:1px solid var(--line);background:rgba(11,12,15,.32)}
.ac-chead h2{font-family:var(--font);font-size:var(--t-head);font-weight:600;margin:0}
.ac-cbody{padding:18px;display:flex;flex-direction:column;gap:14px}
.ac-card .scroll{max-height:280px;overflow-y:auto}
.ac-card table th,.ac-card table td{padding:8px 12px;font-size:var(--t-foot)}
#newkey[hidden],#topform[hidden],#topclosed[hidden],#out[hidden],#in[hidden]{display:none!important}
.ac-keybox{background:var(--bg2);border:1px solid var(--line2);border-radius:12px;padding:12px 14px;font-family:var(--mono);font-size:var(--t-sub);color:var(--text);overflow-wrap:anywhere}
.ac-amts{display:flex;flex-wrap:wrap;gap:8px}
.ac-amtbtn{height:30px;padding:0 12px;border-radius:999px;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);background:var(--bg2);border:1px solid var(--line2);color:var(--soft)}
.ac-amtbtn:hover{border-color:var(--blue);color:var(--text)}
.ac-formrow{display:flex;flex-wrap:wrap;gap:10px;align-items:flex-end}
.ac-formrow label{display:flex;flex-direction:column;gap:5px;font-size:var(--t-foot);color:var(--mute);font-weight:400}
.ac-cost{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);padding:2px 8px;border-radius:999px;display:inline-block}
.ac-cost.free{color:var(--green);background:color-mix(in srgb,var(--green) 12%,transparent)}
.ac-cost.paid{color:var(--text);background:var(--bg2);border:1px solid var(--line2)}
html[data-theme=light] .ac-chead{background:var(--bg2)}
@media (max-width:960px){.ac-gate,.ac-grid{grid-template-columns:minmax(0,1fr)}}
@media (max-width:640px){
  .ac-wrap{gap:18px;padding:16px 0 28px}
  .ac-gcard{padding:20px 16px;border-radius:16px;gap:14px}
  .ac-gcard h1{font-size:var(--t-title);line-height:1.08}
  .ac-gcard p{font-size:var(--t-head)}
  .ac-head h1{font-size:var(--t-title)}
  .ac-walpill{max-width:100%;flex-wrap:wrap;border-radius:14px;padding:8px 10px;gap:6px 8px;font-size:var(--t-foot)}
  .ac-card{border-radius:16px}
  .ac-chead{flex-wrap:wrap;padding:14px 16px;gap:8px}
  .ac-chead h2{font-size:var(--t-head)}
  .ac-cbody{padding:16px;gap:12px}
  .ac-formrow label,.ac-formrow button,.ac-formrow .btn{flex:1 1 100%;width:100%}
}
.cta h2{font-size:var(--t-large);margin-bottom:18px;color:#ECEFF4;text-shadow:0 2px 24px rgba(0,0,0,.6)}
.cta .btn.go{background:#ECEFF4;color:#0B0C0F}
.cta .btn:not(.go){background:rgba(19,21,25,.72);color:#ECEFF4;border-color:rgba(255,255,255,.18);backdrop-filter:blur(10px);-webkit-backdrop-filter:blur(10px)}
.cta .btn:not(.go):hover{border-color:color-mix(in srgb,var(--blue) 70%,transparent);background:rgba(26,29,34,.86)}
@media (max-width:640px){header{padding:8px 16px;gap:8px 12px}nav{order:3;width:100%;overflow-x:auto;flex-wrap:nowrap;scrollbar-width:none}nav a{flex:0 0 auto}header .btn.go{height:34px;padding:0 12px;font-size:var(--t-foot)}.strip,.stats{grid-template-columns:minmax(0,1fr) minmax(0,1fr)}.v{font-size:var(--t-title3)}.stats b{font-size:var(--t-title3)}.cta{padding:24px 16px}.section>h2,.title{font-size:var(--t-title2)}th,td{padding:8px 12px}.mcpurl{display:flex}.msgs{padding:16px 16px}}
html{-webkit-text-size-adjust:100%;text-size-adjust:100%}
body{padding-left:env(safe-area-inset-left);padding-right:env(safe-area-inset-right);padding-bottom:env(safe-area-inset-bottom)}
@media (max-width:1000px){html,body,*{scrollbar-width:none;-ms-overflow-style:none}*::-webkit-scrollbar,html::-webkit-scrollbar{display:none;width:0;height:0}}
@media (pointer:coarse),(max-width:640px){.btn,button,select,nav a,header a{min-height:40px}.btn,button{display:inline-flex;align-items:center;justify-content:center}td a,th a{display:inline-block;padding:6px 0}.chk{min-height:40px}.chk input{width:22px;height:22px}input[type=text],input:not([type]),input[type=search],input[type=number]{min-height:42px}}
.tabbar{display:none}
nav.tabbar{overflow:visible!important;order:0!important;width:auto!important;flex-wrap:nowrap}
@media (min-width:821px) and (max-width:1500px){th.vol,td.vol{display:none}}
header .hlogo{order:-2;display:inline-flex;flex:none;width:36px;height:36px;border-radius:50%;overflow:hidden;margin-right:4px}header .hlogo img{width:100%;height:100%;object-fit:cover;display:block}
@media (min-width:1001px){header .hlogo{position:fixed;left:16px;top:14px;z-index:8;margin:0}header nav{padding-top:68px!important}html[data-rail] header .hlogo{left:18px}}
header .wal{order:7!important;height:44px;padding:4px 12px 4px 4px;border-radius:999px;gap:10px;background:var(--card)}header .wal.off{padding:0 20px}header .wal .av{width:36px;height:36px;border-radius:50%;display:inline-flex;align-items:center;justify-content:center;color:#1a1a1f;font-weight:600;font-size:var(--t-head);font-family:var(--font);font-variant-numeric:tabular-nums}header .wal .wt{color:var(--text);font-size:var(--t-sub);font-family:var(--font);font-variant-numeric:tabular-nums}header .wal svg{color:var(--mute)}
header .nw{display:inline-flex;align-items:center;gap:10px;height:44px;padding:0 20px 0 4px;border:1px solid var(--line2);border-radius:999px;background:var(--card);font-size:var(--t-head);font-weight:600}header .nw::before{content:"$";width:36px;height:36px;border-radius:50%;background:#2d7ad6;color:#fff;display:inline-flex;align-items:center;justify-content:center;font-size:var(--t-title3);font-weight:600}header .nw[hidden]{display:none}header .nw{order:7!important}
header .hbar{order:6;display:inline-flex;align-items:center;gap:2px;height:44px;padding:2px;border:1px solid var(--line2);border-radius:999px;background:var(--card);flex:none}
header .hbar .hb{order:0!important;height:38px;border:0;background:none;border-radius:999px;box-shadow:none}
header .nw{height:44px;padding:0 16px 0 3px;font-size:var(--t-head);gap:8px}header .nw::before{width:36px;height:36px;font-size:var(--t-head)}
header .hbar .hb{min-width:38px;padding:0 8px}header .hbar .hb:hover{background:var(--card2)}
header .wal{order:8!important;height:44px;padding:3px 10px 3px 3px;gap:6px;border:1px solid var(--line2);border-radius:999px;background:var(--card)}header .wal .av{width:36px;height:36px}header .wal.off{padding:0 18px}
header .hbar .nw+.hb{margin-left:0}
.hsearch-pill{display:inline-flex!important;align-items:center;gap:8px;height:38px!important;padding:0 10px 0 12px!important;border-radius:999px!important;background:transparent!important;border:0!important;color:var(--mute)!important;font-size:var(--t-sub)!important;min-width:200px;max-width:280px;justify-content:space-between;white-space:nowrap!important;flex-wrap:nowrap!important}
.hsearch-pill:hover{background:var(--card2)!important;color:var(--text)!important}
.hsearch-pill .hst{display:inline-flex;align-items:center;gap:8px;min-width:0;white-space:nowrap;overflow:hidden}
.hsearch-pill .hsp-lbl{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.hsearch-pill kbd{font-size:var(--t-cap);padding:1px 6px;border-radius:5px;background:var(--card2);border:1px solid var(--line);color:var(--mute);flex:none}
.hsp{position:fixed;inset:0;z-index:95;background:rgba(10,12,16,.46);backdrop-filter:blur(4px);display:flex;align-items:flex-start;justify-content:center;padding:min(13vh,110px) 12px 16px}.hsp[hidden]{display:none}
.cmd-panel{width:min(560px,100%);background:var(--card);border:1px solid var(--line2);border-radius:16px;box-shadow:var(--lift);overflow:hidden;display:flex;flex-direction:column}
.cmd-top{display:flex;align-items:center;gap:10px;padding:12px 14px;border-bottom:1px solid var(--line)}
.cmd-top svg{color:var(--mute);flex:none}
.cmd-top input{flex:1;height:32px;padding:0;border:0!important;background:transparent!important;color:var(--text);font:inherit;font-size:var(--t-head);outline:0!important;-webkit-appearance:none;appearance:none}
.cmd-top input::placeholder{color:var(--mute)}.cmd-top input::-webkit-search-cancel-button{display:none}
.cmd-esc{height:24px!important;padding:0 7px!important;font-size:var(--t-cap)!important;border-radius:6px!important;background:var(--card2)!important;border:1px solid var(--line)!important;color:var(--mute)!important;font-family:var(--mono)}
.cmd-list{max-height:min(54vh,420px);overflow:auto;padding:6px}
.cmd-sec{font-size:var(--t-cap);color:var(--mute);font-weight:400;padding:8px 10px 4px}
.cmd-list a{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:9px 10px;border-radius:10px;color:var(--text);font-size:var(--t-sub)}
.cmd-list a:hover,.cmd-list a.on{background:var(--card2)}
.cmd-l{display:flex;align-items:center;gap:10px;min-width:0;flex:1;overflow:hidden}
.cmd-l>span:not(.pl2):not(.hl){white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.cmd-l svg{color:var(--soft);flex:none}
.cmd-keys{display:inline-flex;gap:4px;flex:none}
.cmd-keys kbd{font-size:var(--t-cap);min-width:22px;text-align:center;padding:2px 5px;border-radius:5px;background:var(--bg2);border:1px solid var(--line);color:var(--mute)}
.cmd-foot{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:9px 14px;border-top:1px solid var(--line);background:var(--well);font-size:var(--t-foot);color:var(--mute)}
.cmd-foot span{display:inline-flex;align-items:center;gap:6px}
.cmd-foot kbd{font-size:var(--t-cap);padding:1px 5px;border-radius:4px;background:var(--card);border:1px solid var(--line);color:var(--soft)}
@media (max-width:720px){.hsearch-pill{min-width:0;padding:0 10px!important}.hsearch-pill span.hsp-lbl,.hsearch-pill kbd{display:none}}
.hsr{margin-top:6px;max-height:min(60vh,520px);overflow:auto}.hsr[hidden]{display:none}
.cmd-list .hl{min-width:0;flex:1;display:flex;flex-direction:column;gap:1px}.cmd-list .hl b{display:block;font-size:var(--t-sub);font-weight:600;color:var(--text);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.cmd-list .hl i{display:block;font-style:normal;color:var(--mute);font-size:var(--t-foot);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.cmd-list .hr{text-align:right;flex:none;display:flex;flex-direction:column;gap:1px}.cmd-list .hr b{display:block;font-size:var(--t-sub);font-weight:600;color:var(--green);font-family:var(--font);font-variant-numeric:tabular-nums;font-variant-numeric:tabular-nums}.cmd-list .hr i{display:block;font-style:normal;color:var(--mute);font-size:var(--t-foot);font-family:var(--font);font-variant-numeric:tabular-nums;font-variant-numeric:tabular-nums}.cmd-list .hm{padding:12px;color:var(--mute);font-size:var(--t-sub)}.cmd-list .hmore{justify-content:center;color:var(--blue);font-weight:600;font-size:var(--t-sub)}
.cmd-list .pl2{display:inline-flex;align-items:center;flex:none}.cmd-list .tl2{position:relative;width:26px;height:26px;border-radius:50%;background:var(--well);overflow:hidden;display:inline-flex;align-items:center;justify-content:center;border:2px solid var(--card);flex:none}.cmd-list .tl2+.tl2{margin-left:-9px}.cmd-list .tl2 em{font-style:normal;font-size:var(--t-cap2);font-weight:600;color:var(--mute);line-height:1}.cmd-list .tl2 img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff;display:block}
@media (max-width:640px){.hsp{padding:12px 10px 16px}.cmd-panel{width:100%}}
/* No dead space under the content: a slim footer, one line of links. */
footer{margin-top:24px!important;padding-top:12px!important;padding-bottom:12px!important;gap:4px 20px!important;font-size:var(--t-foot)}
@media (max-width:1000px){footer{margin-top:16px!important;padding-top:8px!important;padding-bottom:8px!important;gap:2px 16px!important}footer>span{display:none}footer a{display:inline-flex;align-items:center;min-height:28px}}
/* Add LP opens on top of the page: a panel from the right with a dimmed page behind it. */
.drw{position:fixed;inset:0;z-index:95}.drw[hidden]{display:none}
.drb{position:absolute;inset:0;background:rgba(0,0,0,.5);animation:drfade .2s ease both}
.drp{position:absolute;top:12px;right:12px;bottom:12px;width:min(480px,calc(100vw - 24px));background:var(--bg);border:1px solid var(--line2);border-radius:22px;box-shadow:var(--lift);overflow:hidden;animation:drin .26s cubic-bezier(.2,.8,.2,1) both}
.drp iframe{display:block;width:100%;height:100%;border:0;background:var(--bg)}
.drx{position:absolute;top:17px;right:14px;z-index:2;width:32px;height:32px;padding:0;min-height:0;border-radius:50%;border:0;background:var(--card2);color:var(--text);display:inline-flex;align-items:center;justify-content:center;cursor:pointer}.drx:hover{background:var(--line2)}
@keyframes drin{from{transform:translateX(40px);opacity:0}to{transform:none;opacity:1}}@keyframes drfade{from{opacity:0}to{opacity:1}}
.drg{display:none}
@media (max-width:760px){.drp{inset:max(44px,env(safe-area-inset-top)) 0 0;width:100%;border-radius:22px 22px 0 0;border-width:1px 0 0;animation-name:drup;display:flex;flex-direction:column}.drp iframe{flex:1;min-height:0;height:auto}.drg{display:block;flex:none;height:28px;touch-action:none;cursor:grab}.drg::after{content:"";display:block;width:40px;height:5px;border-radius:3px;background:var(--line2);margin:0 auto;position:relative;top:10px}.drx{top:36px}html.embed main{padding-top:6px}}
@keyframes drup{from{transform:translateY(100%)}to{transform:none}}
html.embed .noembed{display:none!important}html.embed h1.emh{position:static!important;width:auto;height:auto;margin:0 0 20px;clip:auto;clip-path:none;overflow:visible;white-space:normal;font-size:var(--t-title2)}html.embed header,html.embed nav.tabbar,html.embed footer{display:none!important}html.embed .shell{padding-left:0!important;min-height:0}html.embed body{padding-bottom:0!important}html.embed main{padding-top:16px;padding-bottom:16px;max-width:none}
@media (max-width:640px){header{flex-wrap:nowrap!important;min-height:44px!important;height:44px!important;gap:6px!important;padding:4px 10px!important}header a{min-height:0!important}header .hlogo{width:28px!important;height:28px!important;margin-right:2px!important}header .sp{flex:1 1 0!important;min-width:0}header .hbar{height:32px!important}header .hbar .hb{min-width:28px!important;width:28px!important;height:28px!important;min-height:28px!important;padding:0!important}header .nw{height:32px!important;min-height:32px!important;padding:0 10px!important;font-size:var(--t-sub)!important;gap:0!important}header .nw::before{display:none!important}header .wal{height:32px!important;min-height:32px!important;padding:2px!important;gap:0!important}header .wal svg{display:none}header .wal .av{width:26px!important;height:26px!important;font-size:var(--t-foot)!important}header .wal.off{padding:0 11px!important;font-size:var(--t-foot)!important}}
/* Sidebar: brand row with the collapse button, collapsible groups with chevrons, a profile card at the bottom. */
@media (min-width:1001px){
header .hlogo{display:none!important}header nav{padding-top:16px!important;gap:0;scrollbar-width:thin}
header nav .nbrand{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:2px 4px 16px 6px}
header nav .nbl{display:flex;align-items:center;gap:10px;padding:0!important;background:none!important;border-radius:0!important;min-width:0}header nav .nbl img{width:34px;height:34px;border-radius:50%;flex:none}header nav .nbl b{font-size:var(--t-title3);font-weight:600;letter-spacing:var(--tight);color:var(--text);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
header nav .nbrand .nrail{width:34px;height:34px!important;min-width:34px;padding:0!important;justify-content:center;border:1px solid var(--line2);border-radius:10px;background:var(--card);color:var(--soft);flex:none}
header nav .nbrand .nrail:hover{background:var(--card2)}header nav .nbrand .nrail span{display:none}
header nav a{padding:11px 14px;font-size:var(--t-head);font-weight:400;gap:14px}header nav a svg{width:20px;height:20px}
header nav .ng{gap:2px;margin-bottom:8px}header nav .ng:first-of-type{margin-top:0}
header nav .nt{display:flex;align-items:center;justify-content:flex-start!important;gap:8px;width:100%;padding:10px 14px 6px;background:none;border:0;color:var(--mute);font:inherit;font-size:var(--t-sub);font-weight:400;cursor:pointer;text-align:left}header nav .nt:hover{color:var(--text)}header nav .nt svg{transition:transform .18s;flex:none}
header nav .ng.shut .nt svg{transform:rotate(-90deg)}header nav .ng.shut>a{display:none}
header nav .nbot{margin-top:auto;border-top:0;padding-top:8px}header nav .nbot .nt{display:none}
header nav .nprof{display:flex;align-items:center;gap:12px;width:100%;margin-top:8px;padding:10px;border:1px solid var(--line2);border-radius:14px;background:var(--card);color:var(--text);font:inherit;text-align:left;cursor:pointer;height:auto!important}
header nav .nprof:hover{background:var(--card2)}header nav .nprof .av{width:38px;height:38px;border-radius:50%;display:inline-flex;align-items:center;justify-content:center;flex:none;background:var(--card2);color:#1a1a1f;font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums}
header nav .nprof .npt{min-width:0;display:block}header nav .nprof .npt b{display:block;font-size:var(--t-head);font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}header nav .nprof .npt i{display:block;font-style:normal;color:var(--mute);font-size:var(--t-sub);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
html[data-rail] header nav .nbrand{flex-direction:column;gap:10px;padding:2px 0 12px;align-items:center}html[data-rail] header nav .nbl b{display:none}html[data-rail] header nav .nbrand .nrail svg{transform:rotate(180deg)}
html[data-rail] header nav .nt{display:none}html[data-rail] header nav .ng.shut>a{display:flex}html[data-rail] header nav a{padding:11px 0}
html[data-rail] header nav .nprof{padding:6px;justify-content:center}html[data-rail] header nav .nprof .npt{display:none}
}
#walletmenu{width:min(340px,calc(100vw - 16px))}#walletmenu .wrow{display:flex;align-items:center;gap:8px;padding:8px 12px;border-radius:10px}#walletmenu .wrow>span{flex:1 1 auto;min-width:0}#walletmenu .wrow b{display:block;font-size:var(--t-sub);font-weight:600}#walletmenu .wrow i{display:block;font-style:normal;color:var(--mute);font-size:var(--t-foot);font-family:var(--font);font-variant-numeric:tabular-nums;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}#walletmenu .wrow button{display:inline-flex;width:auto;flex:none;height:30px;padding:0 12px;font-size:var(--t-foot);border:1px solid var(--line2);border-radius:999px;align-items:center;justify-content:center}#walletmenu .wnote{padding:12px;color:var(--mute);font-size:var(--t-sub)}
/* No dead gaps: the space between neighbouring links and buttons belongs to them, so a click there still lands. */
header nav a,header nav .nrail,.dtabs a,.chips2 button,.slc a,.dnav a,td.acts .btn,.sheetbox a,nav.tabbar a,nav.tabbar button{position:relative}
header nav a:not(:first-child)::before,header nav .nrail::before{content:"";position:absolute;left:0;right:0;bottom:100%;height:2px}
.dtabs a::before,.chips2 button::before,.slc a::before,td.acts .btn::before{content:"";position:absolute;inset:-4px}
.sheetbox a::before,nav.tabbar a::before,nav.tabbar button::before{content:"";position:absolute;inset:-2px}
.tabbar .sheet a{position:relative}.tabbar .sheet a::before{content:"";position:absolute;inset:-4px}
.apr2{white-space:nowrap}.apr2 .muted{font-size:var(--t-foot);font-weight:400}.sub2{display:flex;align-items:center;gap:4px;flex-wrap:wrap}.sub2 .sep{margin:0 2px}.mi{width:14px;height:14px;border-radius:50%;object-fit:cover;vertical-align:middle}.pc{display:flex;align-items:center;gap:12px;min-width:0}.pl{display:inline-flex;flex:none}.tli{position:relative;width:28px;height:28px;border-radius:50%;background:var(--card2);border:2px solid var(--card);overflow:hidden;display:inline-flex;align-items:center;justify-content:center}.tli+.tli{margin-left:-10px}.tli em{font-style:normal;font-size:var(--t-cap);font-weight:600;color:var(--mute)}.tli img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}
@media (min-width:821px){
td.acts{white-space:nowrap}td.acts .btn{height:30px;padding:0 11px;font-size:var(--t-foot);border-radius:9px;margin-right:6px}td.acts .btn:last-child{margin-right:0}}
@media (min-width:821px) and (max-width:1360px){th.hide,td.hide{display:none}th,td{padding:9px 8px;font-size:var(--t-sub)}td.acts .btn{height:28px;padding:0 9px;font-size:var(--t-foot);margin-right:5px}.pc{gap:8px}.tli{width:24px;height:24px}.tli+.tli{margin-left:-8px}}
@media (min-width:1001px) and (max-width:1280px){main{padding:0 16px}th,td{padding:8px 7px;font-size:var(--t-foot)}td.acts .btn{height:26px;padding:0 8px;font-size:var(--t-cap);margin-right:4px}}
@media (min-width:1001px){.shell{padding-left:232px}.tabbar{display:none!important}
header nav{scrollbar-width:none;position:fixed;left:0;top:0;bottom:0;width:232px;flex-direction:column;flex-wrap:nowrap;align-items:stretch;justify-content:flex-start;gap:2px;padding:16px 12px;overflow-y:auto;background:var(--bg);border-right:1px solid var(--line);z-index:7;order:0!important}
header nav a{display:flex;align-items:center;gap:12px;padding:10px 16px;border-radius:12px;font-size:var(--t-head);font-weight:600;color:var(--soft)}header nav .ng{display:flex;flex-direction:column;gap:2px}header nav .nt{font-size:var(--t-foot);font-weight:600;color:var(--mute);padding:12px 16px 4px}header nav .ng:first-child .nt{padding-top:4px}
header nav .nbot{margin-top:auto;border-top:1px solid var(--line);padding-top:8px}header nav .nbot .nt{display:none}
header nav .nrail{display:flex;align-items:center;gap:12px;padding:10px 16px;height:auto!important;border-radius:12px;background:none;border:0;color:var(--mute);font:inherit;font-size:var(--t-head);font-weight:600;cursor:pointer}header nav .nrail:hover{background:var(--card);color:var(--text)}header nav .nrail svg{flex:none;transition:transform .2s}
html[data-rail] .shell{padding-left:72px}html[data-rail] header nav{width:72px;padding:14px 8px;overflow-x:hidden}html[data-rail] header nav .nt{display:none}html[data-rail] header nav a,html[data-rail] header nav .nrail{justify-content:center;padding:10px 0}html[data-rail] header nav a span,html[data-rail] header nav .nrail span{display:none}html[data-rail] header nav .nrail svg{transform:rotate(180deg)}html[data-rail] header nav .ng+.ng{margin-top:8px;border-top:1px solid var(--line);padding-top:8px}
header nav a svg{flex:none;color:var(--mute)}header nav a:hover{background:var(--card);color:var(--text)}header nav a.on{background:var(--card2);color:var(--text)}header nav a.on svg{color:var(--blue)}
header{padding-left:max(clamp(16px,3vw,56px),calc((100vw - 232px - 2200px)/2))}}
@media (max-width:1000px){header nav{display:none}body{padding-bottom:calc(72px + env(safe-area-inset-bottom))}
.tabbar{display:flex;position:fixed;left:0;right:0;bottom:0;z-index:60;background:rgba(17,17,20,.96);-webkit-backdrop-filter:blur(14px);backdrop-filter:blur(14px);border-top:1px solid var(--line2);padding:4px 8px calc(4px + env(safe-area-inset-bottom))}
.tabbar>a,.tabbar summary{flex:1 1 0;min-width:0;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:3px;min-height:52px;padding:8px 2px;border-radius:12px;font-size:var(--t-cap);font-weight:600;color:var(--mute);list-style:none;cursor:pointer;-webkit-tap-highlight-color:transparent}
.tabbar summary::-webkit-details-marker{display:none}
.tabbar .on{color:var(--text)}.tabbar>a.on svg,.tabbar summary.on svg{color:var(--blue)}
.tabbar details{flex:1 1 0;min-width:0;position:static}
.tabbar .sheet{position:absolute;left:8px;right:8px;bottom:calc(100% + 10px);display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:8px;padding:12px;background:var(--card2);border:1px solid var(--line2);border-radius:20px;box-shadow:var(--lift)}
.tabbar .sheet a{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;min-height:78px;padding:12px 4px;border-radius:14px;font-size:var(--t-foot);font-weight:600;color:var(--soft);text-align:center}.tabbar .sheet a:hover{background:var(--card)}.tabbar .sheet a.on{background:var(--card);color:var(--text)}.tabbar .sheet a.on svg{color:var(--blue)}.tabbar .sheet svg{width:24px;height:24px}}
@media (max-width:820px){th,td{white-space:normal;overflow-wrap:break-word;padding:8px 12px}td:first-child>a,td:last-child>a{white-space:nowrap}.scroll{overflow-x:visible}
table.stack,table.stack tbody{display:block;width:100%}table.stack thead{display:none}
table.stack tr{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:12px 16px;padding:16px 16px;border-bottom:1px solid var(--line)}
table.stack td{display:block;padding:0;border:0;text-align:left!important;min-width:0}table.stack td:first-child{grid-column:1/-1}
table.stack td[data-label]:not(:first-child)::before{content:attr(data-label);display:block;color:var(--mute);font-size:var(--t-cap);text-transform:none;letter-spacing:0;margin-bottom:2px;font-family:var(--font)}
table.stack td.hide{display:block}table.stack td{overflow-wrap:anywhere}table.s3 tr{grid-template-columns:minmax(0,1fr)}table.s3 td:first-child{font-weight:600}
table.pools td.acts,table.stack td.acts{display:flex;gap:12px;grid-column:1/-1;margin-top:4px}table.stack td.acts:empty{display:none}table.stack td.acts .btn{flex:1 1 0;height:44px;border-radius:12px;font-size:var(--t-head);font-weight:600;justify-content:center;box-shadow:none}table.stack td.acts .btn:not(.go){background:var(--card2);border:1px solid var(--line2);color:var(--text)}table.pools tr{grid-template-columns:repeat(3,minmax(0,1fr));gap:8px 12px;padding:16px 16px}
table.pools td:first-child{grid-column:1/3;font-size:var(--t-head)}
table.pools td[data-label=Risk]{grid-column:3;grid-row:1;justify-self:end;align-self:start}
table.pools td[data-label=Asset]{grid-column:1/-1}
table.pools td.stk:empty{display:none}table.pools tr:has(td.stk:not(:empty)){grid-template-columns:repeat(4,auto);justify-content:space-between}table.pools tr:has(td.stk:not(:empty)) td:first-child{grid-column:1/4}table.pools tr:has(td.stk:not(:empty)) td[data-label=Risk]{grid-column:4}
table.pools td[data-label="Volume 24h"],table.pools td[data-label="vs hold"]{display:none}
table.pools td.up{color:var(--green);font-size:var(--t-head);font-weight:600}
table.pools td[data-label=Risk]::before{display:none}
table.pools td[data-label]:not(:first-child)::before{margin-bottom:1px}}
@media (max-width:640px){
header{padding-left:12px!important;padding-right:12px!important}footer{padding-left:12px!important;padding-right:12px!important}
main{padding:0 var(--pad)}
section.panel{margin-left:calc(var(--pad)*-1);margin-right:calc(var(--pad)*-1);border-radius:0;border-left:0;border-right:0}
.ph{padding:12px 12px!important}
table.stack tr{padding:12px 12px!important}.pad{padding-left:12px;padding-right:12px}
.ph{flex-wrap:wrap;gap:2px 12px;padding:16px 16px}
}
section.bar:has(>.sr),section.bar:has(h1.sr){padding-top:8px;padding-bottom:2px;margin-top:0}
html.nav::before{content:"";position:fixed;top:0;left:0;height:2px;width:100%;background:var(--blue);transform-origin:left;animation:navp .9s ease-out forwards;z-index:99}@keyframes navp{from{transform:scaleX(.05)}to{transform:scaleX(.9)}}
header .sp{flex:1}header nav{order:1}header .sp{order:2}header .nw{order:3}header .wal{order:4}header #themebtn{order:5}header #bellbtn{order:6}.nw{font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600;font-size:var(--t-head);color:var(--text);white-space:nowrap;padding:0 4px}.nw[hidden]{display:none}
.hb{position:relative;display:inline-flex;align-items:center;justify-content:center;gap:8px;min-width:40px;height:40px;padding:0 12px;background:transparent;border:1px solid var(--line2);border-radius:12px;color:var(--soft);font-size:var(--t-sub);font-weight:600;cursor:pointer;font-family:inherit}.hb:hover{color:var(--text);border-color:var(--mute)}
.hb.wal{padding:0 16px;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:400;color:var(--text)}.hb.wal.off{background:var(--text);border-color:transparent;color:var(--bg);font-family:inherit;font-weight:600}
.badge{position:absolute;top:2px;right:2px;min-width:15px;height:15px;padding:0 3.5px;border-radius:999px;background:var(--blue);color:var(--bg);font-size:var(--t-cap2);font-weight:600;line-height:15px;text-align:center;pointer-events:none}
.i-sun{display:none}html[data-theme=light] .i-sun{display:block}html[data-theme=light] .i-moon{display:none}
.sheetbox{position:fixed;top:62px;right:max(12px,calc((100vw - 2200px)/2));z-index:85;width:min(390px,calc(100vw - 16px));max-height:76vh;overflow:auto;background:var(--card);border:1px solid var(--line2);border-radius:16px;box-shadow:var(--lift);padding:0}.sheetbox[hidden]{display:none}
#walletmenu{width:min(296px,calc(100vw - 16px))}
.wm-head{display:flex;align-items:center;gap:12px;padding:14px 16px;border-bottom:1px solid var(--line)}
.wm-av{width:38px;height:38px;border-radius:50%;display:grid;place-items:center;font-weight:600;font-size:var(--t-sub);color:#fff;flex:none}
.wm-id b{display:block;font-size:var(--t-head);color:var(--text)}.wm-id span{display:block;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);color:var(--mute)}
.wm-sec{padding:6px;border-bottom:1px solid var(--line)}.wm-sec:last-child{border-bottom:0}
#walletmenu a,#walletmenu button{display:flex;align-items:center;justify-content:space-between;gap:10px;width:100%;text-align:left;padding:9px 10px;border:0;background:none;color:var(--text);font:inherit;font-size:var(--t-sub);font-weight:400;border-radius:9px;cursor:pointer}
#walletmenu a:hover,#walletmenu button:hover{background:var(--card2)}
.wm-l{display:inline-flex;align-items:center;gap:10px}.wm-l svg{color:var(--soft);flex:none}
.nf-head{display:flex;align-items:center;justify-content:space-between;padding:13px 16px;border-bottom:1px solid var(--line)}
.nf-head b{font-size:var(--t-head);color:var(--text)}.nf-head button{height:auto!important;padding:0!important;border:0!important;background:none!important;color:var(--mute)!important;font-size:var(--t-foot)!important;cursor:pointer}.nf-head button:hover{color:var(--text)!important}
.nf-item{display:flex;align-items:flex-start;gap:12px;padding:12px 16px;border-bottom:1px dashed var(--line);color:var(--text);text-decoration:none}
.nf-item:hover{background:var(--card2);color:var(--text)}.nf-item:last-child{border-bottom:0}
.nf-ico{width:34px;height:34px;border-radius:50%;display:grid;place-items:center;flex:none;margin-top:2px}
.nf-ico.bad{background:var(--red-soft);color:var(--red)}.nf-ico.warn{background:var(--amber-soft);color:var(--amber)}.nf-ico.ok{background:var(--green-soft);color:var(--green)}
.nf-body{flex:1;min-width:0}.nf-body b{display:block;font-size:var(--t-sub);font-weight:600;color:var(--text)}.nf-body p{margin:3px 0 0;font-size:var(--t-foot);color:var(--mute);line-height:1.4}
.nf-meta{display:flex;align-items:center;gap:6px;flex:none;font-size:var(--t-cap);color:var(--mute);margin-top:2px}
.nf-dot{width:7px;height:7px;border-radius:50%;background:var(--blue)}
.nf-foot{display:block;text-align:center;padding:11px 16px;border-top:1px solid var(--line);font-size:var(--t-sub);font-weight:400;color:var(--soft);background:var(--well)}.nf-foot:hover{color:var(--text)}
.sheetbox .empty{padding:22px 16px;color:var(--mute);text-align:center;font-size:var(--t-sub)}
html[data-theme=light]{--bg:#F5F5F7;--bg2:#EFEFF2;--well:#F5F5F7;--card:#FFFFFF;--card2:#F2F2F4;--line:#E5E5EA;--line2:#D2D2D7;--text:#1D1D1F;--soft:#424245;--mute:#6A6A6F;--accent:#B5450F;--accent-soft:rgba(181,69,15,.1);--blue:#3358D6;--blue-soft:rgba(51,88,214,.12);--green:#0B7A53;--green-soft:rgba(11,122,83,.1);--amber:#8C5A00;--amber-soft:rgba(140,90,0,.1);--red:#C42B21;--red-soft:rgba(196,43,33,.1);color-scheme:light;background:#F5F5F7}
html[data-theme=light] header{background:rgba(255,255,255,.94)}html[data-theme=light] .tabbar{background:rgba(255,255,255,.96)}html[data-theme=light] body{background:var(--bg)}
html[data-theme=light] .hero2::before{opacity:.14}html[data-theme=light] .hero-r .chat{background:rgba(255,255,255,.88)}
@media (max-width:640px){header .hbar{height:40px}header .hbar .hb{height:34px}header .hbar .badge{top:0;right:0;min-width:13px;height:13px;padding:0 3px;font-size:var(--t-cap2);line-height:13px}header .nw{height:40px}header .nw::before{width:32px;height:32px}header .wal{height:40px}header .wal .av{width:32px;height:32px}header nav{display:none}.sheetbox{top:58px;right:8px}}
.sr{position:absolute!important;width:1px;height:1px;margin:-1px;padding:0;overflow:hidden;clip:rect(0 0 0 0);white-space:nowrap;border:0}
@media (max-width:900px){.hero h1{font-size:var(--t-large)}.hero{padding:44px 0 24px}.steps,.qs,.cards,.plans,.cols,.cols2{grid-template-columns:minmax(0,1fr)}.strip{grid-template-columns:repeat(2,minmax(0,1fr))}.hide{display:none}}
.badge[hidden]{display:none!important}
/* A phone has no room for the page name and the balance: the name wins, the balance is one tap away. */
@media (max-width:430px){header .nw{display:none!important}}
/* calm theme: neutral surfaces, one accent, no red brand */
.up,table.pools td.up,table.pools td a:not(.btn){color:var(--text)}@media (hover:hover){table.pools td a:not(.btn):hover{color:var(--blue)}}
.grade,.grade.ok,.grade.up,.grade.warn{color:var(--text);background:var(--card2);border-color:transparent}
button.go,.btn.go{box-shadow:none;border-radius:10px}
.hero h1 em,.hero2 h1 em{background:none;-webkit-background-clip:border-box;background-clip:border-box;color:var(--blue)}
h1,h2{letter-spacing:var(--tight)}table td.n,.mono,.v,.stats b{font-variant-numeric:tabular-nums}

/* unslop: sentence case labels, no shouting caps, calm muted secondary text */
th,.k,.fld>label,.fh label,.bh,.mtile .k,.e3 span,.ph2,.cl,.hrow .o i{text-transform:none!important;letter-spacing:0!important}
th{font-size:var(--t-foot);font-weight:400;color:var(--mute)}
.k,.fld>label,.fh label,.mtile .k,.ph2{font-size:var(--t-sub);font-weight:400;color:var(--mute)}
.bh{font-size:var(--t-foot);font-weight:400}.e3 span{font-size:var(--t-foot);font-weight:400}

/* Filters: every control the same height, font and chevron; the two checkboxes are toggle chips. */


"#;

/// The theme before the first paint, and small watch screens to their own app (`watch_page.rs`). A watch opens a site from a
/// link in a message, so a portfolio link keeps its wallet. Checked twice: the watch can report its width only once the page is read.
const THEME_JS: &str = r#"<script>(function(){var p=location.pathname;if(/[?&]embed=1/.test(location.search)||/^\/(sign|terms|privacy|risk|widgets)/.test(p))return;function go(){if(Math.min(innerWidth,screen.width)>280)return;var m=p.match(/^\/portfolio\/([^\/]+)/),w=m&&m[1],k=/^0x[0-9a-fA-F]{40}$/.test(w)?"btb_wallet":/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(w)?"btb_sol":"";if(k){document.cookie="btb_wallet=; path=/; max-age=0";document.cookie="btb_sol=; path=/; max-age=0";document.cookie=k+"="+w+"; path=/; max-age=31536000; SameSite=Lax"}location.replace(w==="demo"?"/watch?demo=1":"/watch")}go();addEventListener("DOMContentLoaded",go)})();try{if(window.top!==window&&/[?&]embed=1/.test(location.search))document.documentElement.classList.add("embed")}catch(e){}try{if(localStorage.getItem("btb-theme")==="light")document.documentElement.setAttribute("data-theme","light");if(localStorage.getItem("btb-rail")==="1")document.documentElement.setAttribute("data-rail","")}catch(e){}</script>"#;

/// Chrome fetches the next page before the tap lands: the tabs right after load (Portfolio is kept ready by `bell` instead), any other page link when a finger
/// touches it (or the mouse rests on it). Only GET pages; never the API, sign links, sign-in or the app start redirect.
const SPEC_RULES: &str = r#"<script type="speculationrules">{"prefetch":[{"urls":["/pools","/swap","/mine"],"eagerness":"eager"},{"where":{"and":[{"href_matches":"/*"},{"not":{"href_matches":["/portfolio*","/api/*","/auth/*","/sign/*","/s/*","/app","/notifications","/mcp","/x402*","/call/*"]}},{"not":{"selector_matches":"[download],[target=_blank],[rel~=nofollow]"}}]},"eagerness":"moderate"}]}</script>"#;

const SITE_JS: &str = r#"window.__ng=()=>{let st={};try{st=JSON.parse(localStorage.getItem('btb-ng')||'{}')}catch(_){}document.querySelectorAll('header nav .ng[data-g]').forEach(g=>g.classList.toggle('shut',st[g.dataset.g]===undefined?innerHeight<1100&&/^(Advanced|Developers)$/.test(g.dataset.g)&&!g.querySelector('a.on'):!!st[g.dataset.g]))};window.__ng();
document.addEventListener('click',e=>{const t=e.target.closest&&e.target.closest('header nav .nt');if(!t)return;const g=t.parentElement;g.classList.toggle('shut');let st={};try{st=JSON.parse(localStorage.getItem('btb-ng')||'{}')}catch(_){}st[g.dataset.g]=g.classList.contains('shut');try{localStorage.setItem('btb-ng',JSON.stringify(st))}catch(_){}});
document.addEventListener('click',e=>{if(e.target.closest&&e.target.closest('#nprof')){const w=document.getElementById('walletbtn');if(w)w.click()}});if(document.documentElement.classList.contains('embed'))addEventListener('keydown',e=>{if(e.key==='Escape'&&!e.defaultPrevented&&window.parent.__drClose)window.parent.__drClose()});if(document.documentElement.classList.contains('embed'))document.addEventListener('click',e=>{if(e.defaultPrevented||e.button||e.metaKey||e.ctrlKey||e.shiftKey)return;const a=e.target.closest&&e.target.closest('a[href]');if(!a||a.target==='_blank')return;const u=new URL(a.href,location.href);if(u.origin!==location.origin)return;e.preventDefault();e.stopPropagation();if(/^\/(pools\/[^\/]+\/[^\/]+\/add|earn\/(deposit|withdraw)|sell|lp\/)/.test(u.pathname)){u.searchParams.set('embed','1');location.href=u.href}else window.parent.location.href=u.href},true);(()=>{const w=document.getElementById('drw'),f=document.getElementById('drf');if(!w||!f||document.documentElement.classList.contains('embed'))return;const PANEL=/^\/(pools\/[^\/]+\/[^\/]+\/add|earn\/(deposit|withdraw)|sell|lp\/[a-z0-9]+\/\d+)\/?$/;let home='';const close=()=>{if(home){const h=home;home='';w.hidden=true;f.removeAttribute('src');document.documentElement.style.overflow='';window.__go?window.__go(h):location.href=h;return}w.hidden=true;f.removeAttribute('src');document.documentElement.style.overflow='';if(window.__drDirty){window.__drDirty=0;if(window.__pfPoll&&document.getElementById('pf'))window.__pfPoll()}};window.__drClose=close;const open=(u,sim)=>{u.searchParams.set('embed','1');f.src=u.pathname+u.search+(sim?'':u.hash);w.hidden=false;document.documentElement.style.overflow='hidden'};
document.addEventListener('click',e=>{if(e.defaultPrevented||e.button||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey)return;const a=e.target.closest&&e.target.closest('a[href]');if(!a)return;let u;try{u=new URL(a.href,location.href)}catch(_){return}const sim=u.hash==='#sim'&&/^\/pools\/[^\/]+\/[^\/]+\/?$/.test(u.pathname);if(sim&&u.pathname===location.pathname)return;if(u.origin!==location.origin||!sim&&!PANEL.test(u.pathname))return;e.preventDefault();e.stopPropagation();open(u,sim)},true);
/* A panel page opened by its own address (a shared link, a reload) is the same sheet on a phone; closing it goes to its list. */
if(PANEL.test(location.pathname)&&matchMedia('(max-width:760px)').matches){home=location.pathname.startsWith('/pools')?'/pools':location.pathname.startsWith('/earn')?'/earn':'/portfolio';open(new URL(location.href))}
(()=>{const g=document.getElementById('drg'),b=w.querySelector('.drp');let y=null;g.addEventListener('pointerdown',e=>{y=e.clientY;b.style.animation='none';b.style.transition='none';try{g.setPointerCapture(e.pointerId)}catch(_){}});g.addEventListener('pointermove',e=>{if(y!==null)b.style.transform='translateY('+Math.max(0,e.clientY-y)+'px)'});const up=e=>{if(y===null)return;const d=e.clientY-y;y=null;b.style.transition='transform .2s';if(d>90){b.style.transform='translateY(100%)';setTimeout(()=>{close();b.style.cssText=''},200)}else b.style.transform=''};g.addEventListener('pointerup',up);g.addEventListener('pointercancel',up)})();document.getElementById('drx').addEventListener('click',close);document.getElementById('drb').addEventListener('click',close);addEventListener('keydown',e=>{if(e.key==='Escape'&&!w.hidden)close()})})();(()=>{const of=window.fetch.bind(window),fc=new Map(),FTTL=30000,FRAG=/^\/(swap\/(catalog|tokens)|[a-z-]+\/data|notifications)$/;window.fetch=function(i,o){try{const u=new URL(typeof i==='string'?i:i.url,location.href),m=((o&&o.method)||(i&&i.method)||'GET').toUpperCase();if(m==='GET'&&u.origin===location.origin&&FRAG.test(u.pathname)&&u.pathname!=='/notifications'){const k=u.pathname+u.search,c=fc.get(k);if(c&&Date.now()-c.at<FTTL)return Promise.resolve(new Response(c.body,{status:200,headers:c.h}));return of(i,o).then(r=>{if(r.ok){const h={'content-type':r.headers.get('content-type')||'text/plain'};r.clone().text().then(b=>fc.set(k,{body:b,at:Date.now(),h}))}return r})}}catch(_){}return of(i,o)}})();
(()=>{const i=document.getElementById('hsq'),r=document.getElementById('hsr'),P=document.getElementById('hs'),B=document.getElementById('hsbtn'),E=document.getElementById('hsesc');if(!i||!r||!P||!B)return;
const KEYS={'/portfolio':'H','/pools':'P','/earn':'E','/funding':'F','/tokenized-stocks/venues':'S','/scanners':'C','/intel':'I','/swap':'X','/swap/bridge':'B','/ask':'A','/docs':'D'};
const GOTO=[...document.querySelectorAll('header nav .ng>a')].map(a=>({l:a.textContent.trim(),d:a.title,u:a.getAttribute('href'),s:a.querySelector('svg').innerHTML}));
{const n=GOTO.findIndex(g=>g.u==='/swap');if(n>=0)GOTO.splice(n+1,0,{l:'Bridge',d:'Move tokens to another chain',u:'/swap/bridge',s:GOTO[n].s})}
GOTO.forEach(g=>g.k=KEYS[g.u]?['G',KEYS[g.u]]:[]);
const ic=p=>'<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">'+p+'</svg>';
const esc=x=>String(x==null?'':x).replace(/[&<>"]/g,m=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[m]));
const isAddr=q=>/^0x[0-9a-fA-F]{40}$/.test(q)||/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(q);
const paintGoto=(q,hasPools)=>{const lq=(q||'').toLowerCase();const items=GOTO.filter(g=>!lq||(g.l+' '+g.d).toLowerCase().includes(lq)||g.u.includes(lq));let h='';if(isAddr(q)){const sh=esc(q.slice(0,8)+'...'+q.slice(-4)),eq=encodeURIComponent(q);const scan='<a'+(hasPools?' class="on"':'')+' href="/scan?token='+eq+'"><span class="cmd-l">'+ic('<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>')+'<span>Scan token safety &amp; pools for <b class="mono">'+sh+'</b></span></span></a>';const port='<a'+(!hasPools?' class="on"':'')+' href="/portfolio/'+eq+'"><span class="cmd-l">'+ic('<circle cx="12" cy="8" r="4"/><path d="M4 20a8 8 0 0 1 16 0"/>')+'<span>Open wallet portfolio <b class="mono">'+sh+'</b></span></span></a>';const swap='<a href="/swap?tokenOut='+eq+'"><span class="cmd-l">'+ic('<path d="M16 3l4 4-4 4"/><path d="M20 7H4"/><path d="M8 21l-4-4 4-4"/><path d="M4 17h16"/>')+'<span>Swap token <b class="mono">'+sh+'</b></span></span></a>';const ask='<a href="/ask?q='+encodeURIComponent('Analyze '+q)+'"><span class="cmd-l">'+ic('<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>')+'<span>Ask BTB about <b class="mono">'+sh+'</b></span></span></a>';h+='<div class="cmd-sec">'+(hasPools?'Token &amp; address':'Address')+'</div>'+(hasPools?scan+swap+port+ask:port+scan+ask)}if(items.length){h+='<div class="cmd-sec">Go to</div>'+items.map((g,idx)=>'<a'+(idx===0&&!h?' class="on"':'')+' href="'+g.u+'"><span class="cmd-l">'+ic(g.s)+'<span>'+esc(g.l)+'<i class="cmd-d">'+esc(g.d)+'</i></span></span><span class="cmd-keys">'+g.k.map(x=>'<kbd>'+x+'</kbd>').join('')+'</span></a>').join('')}r.innerHTML=h;r.hidden=false;cur=0};
const openP=()=>{for(const id of ['walletmenu','notifs']){const e=document.getElementById(id);if(e)e.hidden=true}P.hidden=false;paintGoto(i.value.trim());i.focus();i.select();if(i.value.trim())run()},closeP=()=>{P.hidden=true};
window.__openSearch=openP;
B.addEventListener('click',e=>{e.stopPropagation();P.hidden?openP():closeP()});
if(E)E.addEventListener('click',()=>closeP());
let gAt=0;
addEventListener('keydown',e=>{const inInp=/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName)||document.activeElement.isContentEditable;if((e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==='k'){e.preventDefault();P.hidden?openP():closeP();return}if(e.key==='Escape'&&!P.hidden){closeP();return}if(inInp)return;if(e.key==='/'){e.preventDefault();openP();return}const k=e.key.toLowerCase();if(k==='g'){gAt=Date.now();return}if(Date.now()-gAt<900){const hit=GOTO.find(x=>x.k[1]&&x.k[1].toLowerCase()===k);if(hit){e.preventDefault();gAt=0;window.__go?window.__go(hit.u):(location.href=hit.u)}}});
let t=0,c=null,cur=0;
const lg=(l,sym)=>{const s=String(l||''),u=s.indexOf('https://')===0||s.indexOf('/logo/')===0?'<img src="'+esc(s)+'" alt="" loading="lazy" onerror="this.remove()">':'';return '<span class="tl2"><em>'+esc(String(sym||'?').charAt(0).toUpperCase())+'</em>'+u+'</span>'};
function paint(d,q){const ps=d.pools||[];paintGoto(q,ps.length>0);if(ps.length){r.innerHTML+='<div class="cmd-sec">Pools &amp; tokens</div>'+ps.map(p=>{const s=String(p.pair||'').split(/[-/]/),L=p.logos||[];return '<a href="'+esc(p.href)+'"><span class="cmd-l"><span class="pl2">'+lg(L[0],s[0])+lg(L[1],s[1])+'</span><span class="hl"><b>'+esc(p.pair)+'</b> <i>'+esc(p.chain)+' · '+esc(p.dex)+'</i></span></span><span class="hr"><b>'+esc(p.apr)+' APR</b> <i>'+esc(p.tvl)+'</i></span></a>'}).join('')+(d.total>ps.length?'<a class="hmore" href="/pools?q='+encodeURIComponent(q)+'">See all '+d.total+' results</a>':'')}cur=0}
function run(){const q=i.value.trim();paintGoto(q);if(!q)return;if(c)c.abort();c=new AbortController();fetch('/search/live?q='+encodeURIComponent(q),{signal:c.signal,cache:'no-store'}).then(x=>x.json()).then(d=>{if(i.value.trim()===q)paint(d,q)}).catch(()=>{})}
i.addEventListener('input',()=>{clearTimeout(t);t=setTimeout(run,90)});
i.addEventListener('keydown',e=>{const a=[...r.querySelectorAll('a')];if(e.key==='Escape'){closeP();B.focus();return}if(e.key==='ArrowDown'||e.key==='ArrowUp'){if(!a.length)return;e.preventDefault();cur=(cur+(e.key==='ArrowDown'?1:-1)+a.length)%a.length;a.forEach((x,k)=>x.classList.toggle('on',k===cur));a[cur].scrollIntoView({block:'nearest'});return}if(e.key==='Enter'){e.preventDefault();if(cur>=0&&a[cur]){a[cur].click();return}const q=i.value.trim();closeP();location.href=q?'/pools?q='+encodeURIComponent(q):'/pools'}});
P.addEventListener('click',e=>{if(e.target===P)closeP()});
r.addEventListener('click',e=>{if(e.target.closest('a'))setTimeout(()=>{closeP();i.value=''},50)});})();document.addEventListener('click',e=>{const rb=e.target.closest&&e.target.closest('.nrail');if(rb){const on=document.documentElement.toggleAttribute('data-rail');try{localStorage.setItem('btb-rail',on?'1':'0')}catch(_){}return}const b=e.target.closest&&e.target.closest('[data-copy]');if(!b)return;const t=document.getElementById(b.dataset.copy);if(t&&navigator.clipboard){navigator.clipboard.writeText(t.textContent).then(()=>window.toast('Copied','ok'),()=>window.toast('Could not copy. Select the text instead.','err'))}});const __label=()=>{document.querySelectorAll('table').forEach(t=>{const hs=[...t.querySelectorAll('thead th')];const f=t.querySelector('tbody tr');const cols=hs.length||(f?f.children.length:0);if(cols<3)return;const h=hs.map(x=>x.textContent.trim());t.classList.add('stack');if(cols===3)t.classList.add('s3');t.querySelectorAll('tbody tr').forEach(r=>[...r.children].forEach((c,i)=>{if(h[i])c.setAttribute('data-label',h[i])}))});};__label();window.__label=()=>{__label();window.__fold&&window.__fold()};(()=>{const cache=new Map(),TTL=20000,MAXAGE=600000;const skip=u=>u.origin!==location.origin||/^\/(sign|s\/|s$|api|account|try|status|offline|logo|favicon|manifest|sw\.js|assets\/|swap\/go|portfolio\/[^\/]+\/do)/.test(u.pathname);const key=u=>u.pathname+u.search;
async function pull(u){const k=key(u);const r=await fetch(u.href,{credentials:'same-origin',headers:{'x-btb-page':'1'}});if(!r.ok||!/text\/html/.test(r.headers.get('content-type')||''))throw 0;const e={html:await r.text(),at:Date.now(),url:new URL(r.url)};if(!/id="pf"[^>]*data-state="(loading|partial)"/.test(e.html)){cache.set(k,e);cache.set(key(e.url),e)}return e}
async function load(u,force){const k=key(u),c=cache.get(k),age=c?Date.now()-c.at:0;if(c&&!force&&age<MAXAGE){if(age>TTL&&!c.busy){c.busy=1;pull(u).catch(()=>{c.busy=0})}return c}return pull(u)}
function run(code){const s=document.createElement('script');s.textContent=code;document.body.appendChild(s);s.remove()}
function swap(e){const d=new DOMParser().parseFromString(e.html,'text/html'),m=d.querySelector('main');if(!m)throw 0;{const bm=d.querySelector('meta[name=btb-build]'),cm=document.querySelector('meta[name=btb-build]');if(bm&&cm&&bm.content!==cm.content)throw 0}document.title=d.title;for(const sel of ['header nav','header .hd','nav.tabbar','footer']){const a=document.querySelector(sel),b=d.querySelector(sel);if(a&&b)a.innerHTML=b.innerHTML}const cur=document.querySelector('main');cur.innerHTML=m.innerHTML;cur.querySelectorAll('script:not([type])').forEach(o=>run(o.textContent));window.__label&&window.__label();window.__ng&&window.__ng();window.__np&&window.__np();window.__uiInit&&window.__uiInit();d.querySelectorAll('script[data-page]').forEach(o=>run(o.textContent));scrollTo(0,0)}
async function go(u,push){document.documentElement.classList.add('nav');try{const e=await load(u,false);swap(e);if(push)history.pushState({},'',e.url.pathname+e.url.search+u.hash);const at=u.hash&&document.getElementById(u.hash.slice(1));if(at)at.scrollIntoView()}catch(_){location.href=u.href;return}document.documentElement.classList.remove('nav')}
const pre=a=>{try{const u=new URL(a.href,location.href);if(!skip(u)&&!cache.has(key(u)))load(u).catch(()=>{})}catch(_){}};
addEventListener('click',ev=>{if(ev.defaultPrevented||ev.button||ev.metaKey||ev.ctrlKey||ev.shiftKey||ev.altKey)return;const a=ev.target.closest&&ev.target.closest('a[href]');if(!a||a.target||a.hasAttribute('download'))return;const u=new URL(a.href,location.href);if(skip(u)||(u.pathname===location.pathname&&u.search===location.search&&u.hash))return;ev.preventDefault();go(u,true)});
addEventListener('submit',ev=>{const f=ev.target;if(ev.defaultPrevented||(f.method||'get').toLowerCase()!=='get')return;const u=new URL(f.getAttribute('action')||location.pathname,location.href);if(skip(u))return;const q=new URLSearchParams(new FormData(f));q.forEach((v,k)=>{if(v==='')q.delete(k)});u.search=q.toString();ev.preventDefault();go(u,true)});
addEventListener('popstate',()=>go(new URL(location.href),false));
['pointerdown','touchstart','mouseover','focusin'].forEach(t=>addEventListener(t,e=>{const a=e.target.closest&&e.target.closest('a[href]');if(a)pre(a)},{passive:true}));
if(navigator.serviceWorker)navigator.serviceWorker.addEventListener('message',ev=>{const m=ev.data||{};if(m.t!=='btb-fresh')return;const u=new URL(m.u),e={html:m.html,at:Date.now(),url:u};cache.set(key(u),e);if(key(u)!==location.pathname+location.search)return;const main=document.querySelector('main'),a=document.activeElement,pop=document.querySelector('.pop');if(!main||(location.pathname!=='/'&&(main.querySelector('script:not([type])')||/<script data-page/.test(m.html)))||(pop&&!pop.hidden)||(a&&main.contains(a)&&/INPUT|SELECT|TEXTAREA/.test(a.tagName))||String(getSelection()))return;const y=scrollY;try{swap(e)}catch(_){return}scrollTo(0,y)});
window.__go=p=>go(new URL(p,location.href),true);window.__drop=()=>cache.clear();window.__warm=p=>{const u=new URL(p,location.href),c=cache.get(key(u));if(!c||Date.now()-c.at>120000)pull(u).catch(()=>{})};history.replaceState({},'',location.href)})();(()=>{const $=i=>document.getElementById(i);const wb=$('walletbtn'),tb=$('themebtn'),bb=$('bellbtn'),bg=$('bellbadge'),nf=$('notifs'),wm=$('walletmenu');if(!wb)return;
const ck=n=>{const m=document.cookie.match(new RegExp('(?:^|; )'+n+'=([^;]+)'));return m?decodeURIComponent(m[1]):''};
const isSol=a=>/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(a);
{const l=ck('btb_wallet');if(isSol(l)){document.cookie='btb_sol='+l+'; path=/; max-age=31536000; SameSite=Lax';document.cookie='btb_wallet=; path=/; max-age=0'}}
const cw=()=>{const m=ck('btb_wallet');return /^0x[0-9a-fA-F]{40}$/.test(m)?m:''};
const cs=()=>{const m=ck('btb_sol');return isSol(m)?m:''};
const sh=a=>a.length>12?a.slice(0,6)+'...'+a.slice(-4):a;
const BEAR=(n=>'url(/bears.webp) '+(n%8)/7*100+'% '+(n>>3)/7*100+'%/800% 800%')(Math.random()*64|0);
const prim=()=>cw()||cs();
function np(){const w=prim(),n=$('npn'),i=$('npi'),a=$('npav');if(!n)return;if(w){a.textContent='';a.style.background=BEAR;n.textContent=sh(w);const nw=$('networth');i.textContent=(nw&&nw.textContent?nw.textContent+' net worth':'Connected')+(cw()&&cs()?' · 2 wallets':'')}else{a.textContent='?';a.style.background='';n.textContent='Connect wallet';i.textContent='Not connected'}}window.__np=np;
function paintW(){np();const w=prim();if(w){wb.title=(cw()?'Ethereum '+cw():'')+(cw()&&cs()?' · ':'')+(cs()?'Solana '+cs():'');wb.innerHTML='<span class="av" style="background:'+BEAR+'"></span><span class="mono" style="font-size:var(--t-sub);font-weight:400">'+sh(w)+'</span><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>'}else{wb.title='';wb.textContent='Connect'}wb.classList.toggle('off',!w)}
const go=p=>window.__go?window.__go(p):(location.href=p);
/* After connecting, the person stays where they are; the wallet is read behind and Portfolio is ready when they open it. */
const landed=()=>{window.__drop&&window.__drop();paintW();bell();const p=location.pathname;if(p==='/')go('/pools');else if(/^\/portfolio/.test(p))go('/portfolio');else if(!/^\/pools/.test(p))go(p+location.search)};
async function connectEth(){try{const e=window.ethereum;if(!e){wm.innerHTML='<div class="wm-sec"><div class="wnote">No Ethereum wallet found in this browser. Open BTB in your wallet app, or paste an address on the Portfolio page.</div><a href="/portfolio?change=1">Paste an address</a></div>';wm.hidden=false;return}const a=(await e.request({method:'eth_requestAccounts'}))[0];if(!a)return;document.cookie='btb_wallet='+a+'; path=/; max-age=31536000; SameSite=Lax';landed()}catch(_){}}
function solProvider(){return (window.phantom&&window.phantom.solana)||window.solflare||(window.backpack&&window.backpack.solana)||window.solana||null}
async function connectSol(){try{const p=solProvider();if(!p){wm.innerHTML='<div class="wm-sec"><div class="wnote">No Solana wallet found in this browser. Install Phantom, Solflare or Backpack, then try again.</div><a href="https://phantom.app/download" target="_blank" rel="noopener noreferrer">Get Phantom</a></div>';wm.hidden=false;return}const r=await p.connect();const pk=String((r&&r.publicKey)||p.publicKey||'');if(!isSol(pk))return;document.cookie='btb_sol='+pk+'; path=/; max-age=31536000; SameSite=Lax';landed()}catch(_){}}
const wic=p=>'<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">'+p+'</svg>';
function menu(){const e=cw(),s=cs(),w=prim();
 let h='';
 if(w){
  const exp=e?'https://etherscan.io/address/'+e:'https://solscan.io/account/'+s;
  const expName=e?'View on Etherscan':'View on Solscan';
  h+='<div class="wm-head"><span class="wm-av" style="background:'+BEAR+'"></span><div class="wm-id"><b>'+(e&&s?'2 wallets':(e?'Ethereum':'Solana'))+'</b><span>'+sh(w)+'</span></div></div>'
   +'<div class="wm-sec">'
   +'<button type="button" data-a="copy"><span class="wm-l">'+wic('<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>')+'<span>Copy address</span></span></button>'
   +'<a href="/portfolio"><span class="wm-l">'+wic('<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 10h18"/>')+'<span>Portfolio</span></span></a>'
   +'<a href="'+exp+'" target="_blank" rel="noopener noreferrer"><span class="wm-l">'+wic('<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/>')+'<span>'+expName+'</span></span></a>'
   +'</div>'
   +'<div class="wm-sec">'
   +(e?'<button type="button" data-a="eth-change"><span class="wm-l">'+wic('<path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>')+'<span>Switch Ethereum wallet</span></span></button>':'<button type="button" data-a="eth-connect"><span class="wm-l">'+wic('<circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/>')+'<span>Connect Ethereum</span></span></button>')
   +(s?'<button type="button" data-a="sol-change"><span class="wm-l">'+wic('<path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>')+'<span>Switch Solana wallet</span></span></button>':'<button type="button" data-a="sol-connect"><span class="wm-l">'+wic('<circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/>')+'<span>Connect Solana</span></span></button>')
   +'<a href="/account"><span class="wm-l">'+wic('<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>')+'<span>API Account</span></span></a>'
   +'</div>'
   +'<div class="wm-sec">'
   +'<button type="button" data-a="theme"><span class="wm-l">'+wic('<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2"/>')+'<span>Theme</span></span><span class="muted">&rsaquo;</span></button>'
   +'<button type="button" data-a="keys"><span class="wm-l">'+wic('<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M6 8h.01M10 8h.01M14 8h.01M18 8h.01M8 12h.01M12 12h.01M16 12h.01M7 16h10"/>')+'<span>Keyboard shortcuts</span></span><kbd>⌘K</kbd></button>'
   +'</div>'
   +'<div class="wm-sec">'
   +'<button type="button" data-a="disconnect"><span class="wm-l">'+wic('<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>')+'<span>Disconnect</span></span></button>'
   +'</div>';
 }else{
  h+='<div class="wm-sec">'
   +'<button type="button" data-a="eth-connect"><span class="wm-l">'+wic('<circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/>')+'<span>Connect Ethereum wallet</span></span></button>'
   +'<button type="button" data-a="sol-connect"><span class="wm-l">'+wic('<circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/>')+'<span>Connect Solana wallet</span></span></button>'
   +'<a href="/portfolio?change=1"><span class="wm-l">'+wic('<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>')+'<span>Paste an address</span></span></a>'
   +'</div>'
   +'<div class="wm-sec">'
   +'<button type="button" data-a="theme"><span class="wm-l">'+wic('<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2"/>')+'<span>Theme</span></span><span class="muted">&rsaquo;</span></button>'
   +'<button type="button" data-a="keys"><span class="wm-l">'+wic('<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M7 16h10"/>')+'<span>Keyboard shortcuts</span></span><kbd>⌘K</kbd></button>'
   +'</div>';
 }
 wm.innerHTML=h;wm.hidden=!wm.hidden;nf.hidden=true}
wb.onclick=()=>menu();
wm.onclick=e=>{const a=e.target.closest('[data-a]');if(a){const k=a.dataset.a;if(k==='copy'){const w=prim();if(w&&navigator.clipboard){navigator.clipboard.writeText(w).then(()=>window.toast('Address copied','ok'),()=>window.toast('Could not copy','err'))}wm.hidden=true;return}wm.hidden=true;if(k==='eth-connect'||k==='eth-change')connectEth();else if(k==='sol-connect'||k==='sol-change')connectSol();else if(k==='theme')tb.click();else if(k==='keys')window.__openSearch&&window.__openSearch();else if(k==='disconnect'){document.cookie='btb_wallet=; path=/; max-age=0';document.cookie='btb_sol=; path=/; max-age=0';try{const p=solProvider();p&&p.disconnect&&p.disconnect()}catch(_){}paintW();bell();go('/portfolio?change=1')}}else if(e.target.closest('a'))wm.hidden=true};
tb.onclick=()=>{const de=document.documentElement,l=de.getAttribute('data-theme')==='light';if(l)de.removeAttribute('data-theme');else de.setAttribute('data-theme','light');try{localStorage.setItem('btb-theme',l?'dark':'light')}catch(_){}};
let bt=0;async function bell(){clearTimeout(bt);try{const r=await fetch('/notifications',{credentials:'same-origin',cache:'no-store'});const c=parseInt(r.headers.get('x-count')||'0',10);const n=r.headers.get('x-networth')||'';const nw=$('networth');if(nw){nw.textContent=n;nw.hidden=!n}np();nf.innerHTML=await r.text();if(c>0){bg.textContent=c>99?'99+':String(c);bg.hidden=false}else bg.hidden=true;if(prim()){if(r.headers.get('x-ready')==='1')window.__warm&&window.__warm('/portfolio');else bt=setTimeout(bell,3000)}}catch(_){}}
bb.onclick=()=>{nf.hidden=!nf.hidden;wm.hidden=true;if(!nf.hidden&&!nf.innerHTML)bell()};nf.onclick=e=>{if(e.target.closest('[data-nf-read]')){nf.querySelectorAll('.nf-dot').forEach(d=>d.remove());bg.hidden=true;return}if(e.target.closest('a'))nf.hidden=true};
addEventListener('click',e=>{if(!e.target.closest('#notifs,#bellbtn'))nf.hidden=true;if(!e.target.closest('#walletmenu,#walletbtn'))wm.hidden=true},true);
paintW();if(prim()){bell();setInterval(bell,60000)}})();
(()=>{const T=['/pools','/swap','/portfolio','/mine'],p=location.pathname,q=p+location.search;
const tabOf=u=>T.find(t=>u===t||u.startsWith(t+'/'))||null,cur=tabOf(p);let ss;try{ss=sessionStorage}catch(_){ss=null}
const get=k=>{try{return ss&&ss.getItem(k)}catch(_){return null}},put=(k,v)=>{try{ss&&ss.setItem(k,v)}catch(_){}};
if(cur){put('btb-tab'+cur,q);document.cookie='btb_tab='+cur+'; path=/; max-age=31536000; samesite=lax'}
const tabs=document.querySelectorAll('.tabbar > a[href]');
tabs.forEach(a=>{const t=a.getAttribute('href');const last=t!==cur&&get('btb-tab'+t);if(last)a.href=last;
a.addEventListener('click',e=>{if(navigator.vibrate)try{navigator.vibrate(8)}catch(_){}
if(t===cur){e.preventDefault();if(q!==t&&!(scrollY>4)){put('btb-tab'+t,t);location.href=t}else scrollTo({top:0,behavior:'smooth'});return}
put('btb-tabnav','1')})});
addEventListener('pagehide',()=>put('btb-y'+q,String(Math.round(scrollY))));
const nav=performance.getEntriesByType&&performance.getEntriesByType('navigation')[0];
if(get('btb-tabnav')==='1'&&!(nav&&nav.type==='back_forward')){put('btb-tabnav','');const y=parseInt(get('btb-y'+q)||'0',10);if(y>0)requestAnimationFrame(()=>scrollTo(0,y))}
const sa=matchMedia('(display-mode: standalone)').matches||navigator.standalone===true,ib=document.getElementById('installapp');
let dp=null;const ios=/iphone|ipad|ipod/i.test(navigator.userAgent);
if(ib&&!sa){if(ios)ib.hidden=false;addEventListener('beforeinstallprompt',e=>{e.preventDefault();dp=e;ib.hidden=false});
ib.addEventListener('click',async e=>{if(!dp)return;e.preventDefault();dp.prompt();try{await dp.userChoice}catch(_){}dp=null;ib.hidden=true})}
addEventListener('appinstalled',()=>{if(ib)ib.hidden=true});
if(sa){let y0=null,d=0,ind=null;const mk=()=>{const i=document.createElement('div');i.setAttribute('aria-hidden','true');i.style.cssText='position:fixed;top:calc(env(safe-area-inset-top) + 8px);left:50%;width:36px;height:36px;margin-left:-18px;border-radius:18px;background:var(--card,#fff);box-shadow:0 2px 10px rgba(0,0,0,.18);display:flex;align-items:center;justify-content:center;z-index:99;opacity:0;transition:opacity .15s';i.innerHTML='<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/></svg>';document.body.appendChild(i);return i};
addEventListener('touchstart',e=>{y0=scrollY<=0&&e.touches.length===1&&!e.target.closest('.sheetbox,.drw,details[open],input,textarea')?e.touches[0].clientY:null;d=0},{passive:true});
addEventListener('touchmove',e=>{if(y0===null)return;d=e.touches[0].clientY-y0;if(d<=0)return;ind=ind||mk();ind.style.opacity=String(Math.min(d/120,1));ind.style.transform='translateY('+Math.min(d/2,60)+'px) rotate('+(d*2)+'deg)'},{passive:true});
addEventListener('touchend',()=>{if(y0!==null&&d>120){if(ind)ind.style.opacity='1';location.reload()}else if(ind){ind.remove();ind=null}y0=null;d=0},{passive:true})}
})();"#;

struct Page<'a> {
    title: &'a str,
    nav: &'a str,
    wallet: Option<&'a str>,
    tools: Vec<&'a str>,
    refresh: Option<u32>,
    extra_js: Option<&'a str>,
    desc: Option<&'a str>,
    canonical: Option<&'a str>,
    noindex: bool,
}

/// The icon shown beside a menu item in the desktop sidebar.
fn nav_svg(id: &str) -> String {
    let d = match id {
        "portfolio" => r#"<path d="M3 7a2 2 0 0 1 2-2h13v4"/><path d="M3 7v11a2 2 0 0 0 2 2h14a1 1 0 0 0 1-1v-9a1 1 0 0 0-1-1H5a2 2 0 0 1-2-2"/><circle cx="16" cy="14" r="1"/>"#,
        "pools" => r#"<path d="M19 5a2 2 0 0 0-2 2v11"/><path d="M9 5a2 2 0 0 0-2 2v11"/><path d="M7 9h10"/><path d="M7 13h10"/><path d="M2 18c.6.5 1.2 1 2.5 1 2.500 0 2.500-2 5-2 2.600 0 2.400 2 5 2 2.500 0 2.500-2 5-2 1.300 0 1.900.5 2.500 1"/>"#,
        "swap" => r#"<path d="M7 4 3 8l4 4"/><path d="M3 8h14"/><path d="m17 20 4-4-4-4"/><path d="M21 16H7"/>"#,
        "bears" => r#"<circle cx="6" cy="6.500" r="2.500"/><circle cx="18" cy="6.500" r="2.500"/><rect x="4.500" y="6.500" width="15" height="14" rx="6"/><path d="M9.500 12.500h.01M14.500 12.500h.01M11 16h2"/>"#,
        "mine" => r#"<path d="M14 10 4 20"/><path d="M7 4c6-1 11 2 13 9"/><path d="M7 4l3 3"/><path d="m20 13-3-3"/>"#,
        "earn" => r#"<path d="M12 21v-8"/><path d="M12 13c0-4 3-7 8-7 0 5-3 8-8 8z"/><path d="M12 15c0-3-2-5-6-5 0 4 2 6 6 6z"/>"#,
        "ask" => r#"<path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/><path d="M9 11h6M9 14h4"/>"#,
        "dexes" => r#"<path d="M4 20V11"/><path d="M10 20V4"/><path d="M16 20v-7"/><path d="M22 20H2"/>"#,
        "rwa" => r#"<path d="M3 21h18"/><path d="M5 21V10"/><path d="M9.5 21V10"/><path d="M14.5 21V10"/><path d="M19 21V10"/><path d="M2 10 12 4l10 6z"/>"#,
        "data" => r#"<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v6c0 1.7 3.6 3 8 3s8-1.3 8-3V5"/><path d="M4 11v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>"#,
        "scan" => r#"<path d="M20 13c0 5-3.500 7.500-8 9-4.500-1.500-8-4-8-9V6c3 0 5.500-1.200 8-3.500C14.500 4.800 17 6 20 6z"/><path d="m9 12 2 2 4-4"/>"#,
        "funding" => r#"<path d="M19 5 5 19"/><circle cx="6.500" cy="6.500" r="2.500"/><circle cx="17.500" cy="17.500" r="2.500"/>"#,
        "tokenized-stocks" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 14l3-3 3 2 4-5"/>"#,
        "scanners" => r#"<path d="M3 12h4l3-7 4 14 3-7h4"/>"#,
        "intel" => r#"<path d="m12 14 4-4"/><path d="M3.300 19a10 10 0 1 1 17.400 0"/>"#,
        "where" => r#"<path d="M12 4v16M8 20h8M5 7h14M5 7l-3 7h6zM19 7l-3 7h6z"/>"#,
        "aero-staking" => r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#,
        "allocate" => r#"<path d="m9 12 2 2 4-4"/><path d="M5 7a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v12H5z"/><path d="M22 19H2"/>"#,
        "smart-lps" => r#"<path d="M18 3H6v6a6 6 0 0 0 12 0z"/><path d="M6 9H4.500a2.500 2.500 0 0 1 0-5H6"/><path d="M18 9h1.500a2.500 2.500 0 0 0 0-5H18"/><path d="M12 15v6"/><path d="M7 21h10"/>"#,
        "developers" => r#"<polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/>"#,
        "try" => r#"<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>"#,
        "pricing" => r#"<path d="M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L3 13V3h10l7.6 7.6a2 2 0 0 1 0 2.8z"/><circle cx="7.5" cy="7.5" r="1.2"/>"#,
        "docs" => r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/><path d="M8 13h8"/><path d="M8 17h5"/>"#,
        "account" => r#"<path d="M20 21a8 8 0 0 0-16 0"/><circle cx="12" cy="8" r="4"/>"#,
        _ => r#"<circle cx="12" cy="12" r="3"/>"#,
    };
    format!(r#"<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{d}</svg>"#)
}

impl<'a> Page<'a> {
    fn new(title: &'a str, nav: &'a str, wallet: Option<&'a str>) -> Self {
        Page { title, nav, wallet, tools: vec![], refresh: None, extra_js: None, desc: None, canonical: None, noindex: false }
    }
    fn render(&self, body: &str) -> String {
        let on = |id: &str| if self.nav == id { r#" class="on" aria-current="page""# } else { "" };
        let link = |i: &nav::Item| format!(r#"<a href="{}" title="{}"{}>{}<span>{}</span></a>"#, i.0, i.3, on(i.2), nav_svg(i.2), i.1);
        let group = |title: &str, items: &[String], bottom: bool| format!(r#"<div class="ng{}" data-g="{title}"><button type="button" class="nt"><span>{title}</span><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg></button>{}</div>"#, if bottom { " nbot" } else { "" }, items.join(""));
        let brand = r#"<div class="nbrand"><a class="nbl" href="/" aria-label="BTB Finance"><img src="/logo.png" width="36" height="36" alt=""><b>BTB Finance</b></a><button type="button" class="nrail" aria-label="Collapse the menu" title="Collapse the menu"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m11 17-5-5 5-5"/><path d="m18 17-5-5 5-5"/></svg></button></div>"#;
        let nav = [
            brand.to_string(),
            nav::GROUPS.iter().map(|(t, items)| group(t, &items.iter().map(&link).collect::<Vec<_>>(), false)).collect::<String>(),
            format!(r#"<div class="ng nbot">{}<button type="button" class="nprof" id="nprof" title="Wallet"><span class="av" id="npav">?</span><span class="npt"><b id="npn">Connect wallet</b><i id="npi">Not connected</i></span></button></div>"#, link(&nav::ACCOUNT)),
        ].join("");
        let _ = self.wallet;
        let theme_js = THEME_JS;
        let tabs: String = nav::TABS.iter().filter_map(|t| nav::find(t)).map(|i| format!(r#"<a href="{}"{}>{}<span>{}</span></a>"#, i.0, on(i.2), nav_svg(i.2), i.1)).collect();
        // More: every other page under the same headings as the sidebar, each with a line on what it is for.
        let sheet_item = |i: &nav::Item| format!(r#"<a href="{}"{}>{}<span><b>{}</b><i>{}</i></span></a>"#, i.0, on(i.2), nav_svg(i.2), i.1, i.3);
        let sheet: String = nav::GROUPS.iter().map(|(t, items)| {
            let rows: String = items.iter().filter(|i| !nav::TABS.contains(&i.2)).map(sheet_item).collect();
            format!(r#"<div class="sh"><h2>{t}</h2>{rows}{}</div>"#, if *t == "Your money" { sheet_item(&nav::ACCOUNT) } else { String::new() })
        }).collect();
        let more_on = nav::find(self.nav).is_some_and(|i| !nav::TABS.contains(&i.2));
        let tabbar = format!(
            r#"<nav class="tabbar" aria-label="Menu">{tabs}<details class="more"><summary{}><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="5" cy="12" r="1.4"/><circle cx="12" cy="12" r="1.4"/><circle cx="19" cy="12" r="1.4"/></svg><span>More</span></summary><div class="sheet">{sheet}<a href="/install" id="installapp" hidden><svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12"/><path d="m7 10 5 5 5-5"/><rect x="4" y="18" width="16" height="3" rx="1"/></svg><span><b>Install app</b><i>Put BTB on your home screen</i></span></a></div></details></nav><script>document.addEventListener("click",function(e){{var d=document.querySelector(".tabbar details");if(d&&d.open&&!d.contains(e.target))d.open=false}})</script>"#,
            if more_on { r#" class="on""# } else { "" },
        );
        // The page's name in the empty part of the top bar; hidden where the page has its own heading.
        let hd = format!(r#"<div class="hd">{}</div>"#, nav::find(self.nav).map(|i| format!("<b>{}</b>", i.1)).unwrap_or_default());
        let refresh = self.refresh.map(|s| format!(r#"<meta http-equiv="refresh" content="{s}">"#)).unwrap_or_default();
        let build = build_id();
        let spec = SPEC_RULES;
        let extra = self.extra_js.map(|j| format!("<script data-page>{}{j}</script>", swap_page::RUN_JS)).unwrap_or_default();
        let desc = self.desc.unwrap_or("Free multi-chain DeFi API & MCP server (alternative to DeBank, Moralis & Zerion): wallet portfolios, LP positions & P&L, liquidity pools, compressed 2 KB token logos, swaps, LI.FI bridge, and unsigned transaction builders.");
        let default_canon = match self.nav {
            "home" => Some(""),
            "data" => Some("/data"),
            "try" => Some("/try"),
            "pricing" => Some("/pricing"),
            "status" => Some("/status"),
            "account" => Some("/account"),
            "pools" => Some("/pools"),
            "dexes" => Some("/dexes"),
            "rwa" => Some("/rwa"),
            "ask" => Some("/ask"),
            "funding" => Some("/funding"),
            "scanners" => Some("/scanners"),
            "intel" => Some("/intel"),
            "smart-lps" => Some("/smart-lps"),
            "mine" => Some("/mine"),
            "earn" => Some("/earn"),
            "portfolio" => Some("/portfolio"),
            "widgets" => Some("/widgets"),
            "scan" => Some("/scan"),
            "swap" => Some("/swap"),
            "allocate" => Some("/allocate"),
            "aero-staking" => Some("/aero-staking"),
            "where" => Some("/where"),
            "docs" => Some("/docs"),
            "developers" => Some("/developers"),
            "tokenized-stocks" => Some("/tokenized-stocks"),
            "report" => Some("/report"),
            _ => None,
        };
        let dated = self.canonical.or(default_canon).and_then(|p| Some((p, legal::changed(p)?))).map(|(p, d)| {
            let v = json!({ "@context": "https://schema.org", "@type": "WebPage", "name": self.title, "url": home_of(p), "dateModified": d, "publisher": { "@type": "Organization", "name": "BTB Finance", "url": "https://btb.finance" } });
            format!(r#"<script type="application/ld+json">{}</script>"#, v.to_string().replace('<', "\\u003c"))
        }).unwrap_or_default();
        let canon = self.canonical.or(default_canon).map(|p| format!(r#"<link rel="canonical" href="{}">"#, home_of(p))).unwrap_or_default();
        let robots_meta = if self.noindex {
            r#"<meta name="robots" content="noindex, nofollow">"#
        } else {
            r#"<meta name="robots" content="index, follow, max-snippet:-1, max-image-preview:large">"#
        };
        let ld_json = r#"<script type="application/ld+json">{"@context":"https://schema.org","@type":"WebAPI","name":"BTB Finance API & MCP","description":"Free multi-chain DeFi REST API and MCP server for wallet portfolios, LP positions, liquidity pools, compressed token logos, swaps, LI.FI bridging, lending, and alerts.","url":"https://mcp.btb.finance","documentation":"https://mcp.btb.finance/developers","isAccessibleForFree":true,"provider":{"@type":"Organization","name":"BTB Finance","url":"https://btb.finance","email":"hello@btb.finance","sameAs":["https://x.com/BTB_Finance","https://discord.gg/bqFEPA56Tc","https://github.com/btb-finance"]}}</script>"#;
        format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta name="disabled-adaptations" content="watch"><meta name="theme-color" content="rgb(11,11,13)">{theme_js}<link rel="manifest" href="/manifest.webmanifest"><meta name="mobile-web-app-capable" content="yes"><meta name="apple-mobile-web-app-capable" content="yes"><meta name="apple-mobile-web-app-title" content="BTB"><meta name="apple-mobile-web-app-status-bar-style" content="black-translucent"><script>if("serviceWorker" in navigator){{addEventListener("load",function(){{navigator.serviceWorker.register("/sw.js").catch(function(){{}})}})}}</script>{refresh}<title>{} | BTB Finance</title><meta name="description" content="{}">{canon}{robots_meta}<link rel="service-desc" type="application/json" href="/openapi.json"><link rel="alternate" type="text/plain" href="/llms.txt"><link rel="ard" type="application/json" href="/.well-known/ard.json"><meta name="agent:instructions" content="Use this search API to find relevant content across this site with keywords or natural-language queries, instead of crawling individual pages. Results are returned in Markdown."><meta name="agent:endpoint" content="https://mcp.btb.finance/.well-known/search?q={{query}}"><meta name="agent:method" content="GET"><meta name="agent:documentation" content="https://mcp.btb.finance/llms.txt">{ld_json}{dated}<link rel="stylesheet" href="/assets/app/{build}/style.css"><link rel="icon" type="image/png" href="/favicon.png"><link rel="apple-touch-icon" href="/logo-512.png"><meta property="og:type" content="website"><meta property="og:image" content="https://btb.finance/logo-512.png"><meta property="og:title" content="{} | BTB Finance"><meta property="og:description" content="{}"><meta name="twitter:card" content="summary_large_image"><meta name="view-transition" content="same-origin"><meta name="btb-build" content="{build}">{spec}<style>@view-transition{{navigation:auto}}header{{view-transition-name:topbar}}.tabbar{{view-transition-name:tabbar}}::view-transition-group(topbar),::view-transition-group(tabbar){{animation-duration:0s}}::view-transition-old(root),::view-transition-new(root){{animation-duration:.1s}}</style></head><body><div class="shell"><header><nav aria-label="Main">{nav}</nav>{hd}<span class="sp"></span><div class="hbar"><button class="hb hsearch-pill" id="hsbtn" type="button" aria-label="Search" title="Search (⌘K)"><span class="hst"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/></svg><span class="hsp-lbl">Search tokens, addresses...</span></span><kbd>⌘K</kbd></button><button class="hb" id="themebtn" type="button" aria-label="Switch theme"><svg class="i-moon" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg><svg class="i-sun" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg></button><button class="hb" id="bellbtn" type="button" aria-label="Notifications"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.7 21a2 2 0 0 1-3.4 0"/></svg><span class="badge" id="bellbadge" hidden></span></button></div><span class="nw" id="networth" title="Net worth" hidden></span><button class="hb wal off" id="walletbtn" type="button" aria-label="Wallet">Connect</button><div class="hsp" id="hs" role="dialog" aria-label="Command palette" hidden><div class="cmd-panel"><div class="cmd-top"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/></svg><input id="hsq" type="search" placeholder="Search pages, actions, tokens..." autocomplete="off" autocapitalize="off" spellcheck="false" aria-label="Search"><button type="button" class="cmd-esc" id="hsesc">Esc</button></div><div class="cmd-list" id="hsr"></div><div class="cmd-foot"><span><kbd>&uarr;</kbd><kbd>&darr;</kbd> Move &nbsp; <kbd>&crarr;</kbd> Open</span><span><kbd>Esc</kbd> Close</span></div></div></div><div class="sheetbox" id="walletmenu" hidden></div><div class="sheetbox" id="notifs" hidden></div><a class="hlogo" href="/" aria-label="BTB Finance"><img src="/logo.png" width="36" height="36" alt="BTB"></a></header><main>{body}</main><footer><a href="/developers">Developers</a><a href="/alternatives">Compare APIs</a><a href="/docs">Docs</a><a href="/pricing">Pricing</a><a href="/status">Status</a><a href="/terms">Terms</a><a href="/risk">Risks</a><a href="/privacy">Privacy</a><a href="/api/v1">API</a><a href="https://discord.gg/bqFEPA56Tc" rel="me noopener" target="_blank">Discord</a><a href="https://x.com/BTB_Finance" rel="me noopener" target="_blank">X</a><a href="https://github.com/btb-finance" rel="me noopener" target="_blank">GitHub</a><a href="mailto:hello@btb.finance">hello@btb.finance</a></footer></div><div class="drw" id="drw" hidden><div class="drb" id="drb"></div><div class="drp" role="dialog" aria-modal="true" aria-label="Panel"><div class="drg" id="drg"></div><button type="button" class="drx" id="drx" aria-label="Close"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M18 6 6 18M6 6l12 12"/></svg></button><iframe id="drf" title="Panel"></iframe></div></div>{tabbar}<script src="/assets/app/{build}/site.js" defer></script><script src="/webmcp.js" defer></script>{extra}</body></html>"#,
            esc(self.title),
            esc(desc),
            esc(self.title),
            esc(desc),
        )
    }
}

/// Pages the older site on btb.finance answers too; search engines are sent there for these. Every other page exists only
/// on this server, and naming btb.finance as its home sent them to a page that is not found. When btb.finance moves to
/// this server, home_of returns btb.finance for every path.
const ON_BTB_FINANCE: &[&str] = &[
    "", "/", "/allocate", "/ask", "/checkins", "/docs", "/nft", "/portfolio", "/privacy", "/risk", "/scan", "/simulate", "/smart-lps", "/swap", "/terms", "/vs",
];
const LP_ON_BTB_FINANCE: &[&str] = &["drippy-finance", "hawkfi", "krystal", "maxfi", "metrix-finance", "revert-finance", "snuggle", "vfat"];

/// The one address search engines should list for a page.
pub(crate) fn public_pages() -> impl Iterator<Item = &'static str> {
    legal::paths()
}

pub(crate) fn home_of(path: &str) -> String {
    if ON_BTB_FINANCE.contains(&path) {
        return format!("https://btb.finance{path}");
    }
    match path.strip_prefix("/vs/") {
        Some(s) if LP_ON_BTB_FINANCE.contains(&s) => format!("https://btb.finance/{s}-alternative"),
        _ => format!("https://mcp.btb.finance{path}"),
    }
}

/// Who may show the sign page in a frame: this site and the Safe app.
const SIGN_FRAMES: &str = "frame-ancestors 'self' https://app.safe.global";

fn ok(body: String, cache: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            ("content-type", "text/html; charset=utf-8"),
            ("cache-control", cache),
            ("strict-transport-security", "max-age=31536000; includeSubDomains"),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "strict-origin-when-cross-origin"),
            ("cross-origin-opener-policy", "same-origin-allow-popups"),
            ("x-frame-options", "SAMEORIGIN"),
        ],
        body,
    )
        .into_response()
}
fn bad(body: String) -> Response {
    (StatusCode::BAD_REQUEST, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], body).into_response()
}
fn note(text: &str, warn: bool) -> String {
    format!(r#"<div class="note{}">{}</div>"#, if warn { " bad" } else { "" }, esc(text))
}

// ---- pages ----

/// GET /: an MCP client asking for an event stream gets what /api/mcp answers (no stream); a browser, the home page.
async fn root_get(State(app): State<App>, h: HeaderMap) -> Response {
    let accept = h.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("");
    if accept.contains("text/event-stream") && !accept.contains("text/html") {
        return crate::mcp_get().await;
    }
    home(app, h).await
}

// ---- sign ----

fn sign_redirect() -> String {
    let mut pg = Page::new("Sign", "", None);
    pg.noindex = true;
    pg.render(r#"<section class="bar"><h1>Opening...</h1><span class="muted">If nothing happens, this link has nothing to sign in it. Ask whoever sent it for a new one.</span></section><script>if(location.hash.length>1)location.replace('/sign/'+location.hash.slice(1))</script>"#)
}

/// GET /sign/{token}/qr.svg: scannable SVG QR code for a valid sign link (so users can scan & sign on mobile).
async fn sign_qr(Path(token): Path<String>, h: HeaderMap) -> Response {
    if !matches!(crate::signlink::open(&token), crate::signlink::Opened::Ok(_)) {
        return (StatusCode::NOT_FOUND, "invalid sign link").into_response();
    }
    let url = format!("{}/sign/{}", crate::base_url(&h), token);
    let Ok(code) = qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::L) else {
        return (StatusCode::BAD_REQUEST, "link too long for qr").into_response();
    };
    let w = code.width();
    let q = 4usize;
    let dim = w + q * 2;
    let mut path = String::with_capacity(w * w * 4);
    for y in 0..w {
        let mut x = 0;
        while x < w {
            if code[(x, y)] == qrcode::Color::Dark {
                let start = x;
                while x < w && code[(x, y)] == qrcode::Color::Dark {
                    x += 1;
                }
                let run = x - start;
                path.push_str(&format!("M{},{}h{}v1h-{}z", start + q, y + q, run, run));
            } else {
                x += 1;
            }
        }
    }
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {dim} {dim}" width="280" height="280" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#fff"/><path d="{path}" fill="#000"/></svg>"##
    );
    (
        StatusCode::OK,
        [
            ("content-type", "image/svg+xml; charset=utf-8"),
            ("cache-control", "public, max-age=900"),
        ],
        svg,
    )
        .into_response()
}

fn hex_u128(v: &Value) -> u128 {
    let s = v.as_str().unwrap_or("0");
    match s.strip_prefix("0x") {
        Some(h) => u128::from_str_radix(if h.is_empty() { "0" } else { h }, 16).unwrap_or(0),
        None => s.parse().unwrap_or(0),
    }
}

/// EVM signing. In a normal wallet: connect, check account and network, refresh a swap's price, send each step in
/// order and report it. Connected as the Safe itself (WalletConnect): each send queues a Safe transaction, reported as
/// such. Inside the Safe app (Safe App iframe): all steps go to the Safe as one batch. Connected as one of the Safe's
/// owners: one signature proposes the whole link to the Safe's queue.
const SIGN_JS: &str = r#"(()=>{const P=JSON.parse(document.getElementById('plan').textContent),$=id=>document.getElementById(id),m=$('msg');
const say=t=>{m.textContent=t};const hx=v=>{v=String(v||'0');return v.startsWith('0x')?v:'0x'+BigInt(v).toString(16)};const sleep=t=>new Promise(r=>setTimeout(r,t));
const post=(u,b)=>fetch(u,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(b)});
const report=(step,hash,safe,batch)=>post('/api/v1/sign-status',{id:P.id,step,hash,safe:!!safe,batch:!!batch}).catch(()=>{});
// Stops before a signature when the terms got worse than shown; the next press goes on with the new ones.
class Changed extends Error{}let least=null;
const fresh=async s=>{if(!s.swap)return s;say('Refreshing the price...');const r=await fetch('/api/v1/sign/fresh/'+P.token+'/'+s.n);const j=await r.json();if(!r.ok)throw new Error(j.error&&j.error.message||'could not refresh the swap');const min=Number(String(j.quote&&j.quote.minReceived||0).replace(/,/g,''));if(j.changed&&(least===null||min<least*0.999)){least=min;throw new Changed(j.changed)}return Object.assign({},s,{to:j.to,data:j.data,value:j.value})};
// A bundle: what is left is built again from live balances, before the first signature and before each next part.
async function rest(){if(!P.bundle)return;say('Reading your live balances...');for(let k=0;;k++){const r=await fetch('/api/v1/sign/rest/'+P.token,{cache:'no-store'});const j=await r.json();
if(r.ok){P.steps=P.steps.slice(0,j.done?P.steps.length:j.from).map(s=>Object.assign(s,{done:true})).concat(j.steps);if(j.changed)throw new Changed(j.changed);return}
const t=j.error&&j.error.message||'could not build the rest';if(k<8&&/still confirming|read back yet/.test(t)){await sleep(2500);continue}throw new Error(t)}}
const KEY='btb-batch-'+P.id,mark=v=>{try{v?localStorage.setItem(KEY,v):localStorage.removeItem(KEY)}catch(_){}},marked=()=>{try{return localStorage.getItem(KEY)}catch(_){return null}};
// Follows a batch the wallet took. It is remembered in this browser until it has a result, so it is never sent twice.
async function follow(eth,v){const{id,ns}=JSON.parse(v);say('Sent as one transaction. Waiting for it to confirm...');for(let i=0;i<150;i++){const st=await eth.request({method:'wallet_getCallsStatus',params:[id]}).catch(()=>null);
if(st&&st.status>=200){const rc=st.receipts||[],h=(rc[rc.length-1]||{}).transactionHash;if(h)await all(ns,h,false,true);mark(null);if(st.status===200){P.steps.forEach(s=>{if(ns.includes(s.n))s.done=true});return true}
say('It failed on chain, so none of these steps happened.');setTimeout(()=>location.reload(),2500);return false}await sleep(2000)}
say('Still pending in your wallet. Check there, then reload this page.');return false}
const NO=/not support|unsupported|unknown method|4200|5710|5740|5750|-32601/i;
let single=false;
/* null: this wallet cannot; else whether it worked */
async function batched(a,eth,cid){const t=group();if(single||P.safe||t.length<2)return null;if(!await window.btbCan(P.chainId)){single=true;return null}const calls=[];for(const s of t){const f=await fresh(s);calls.push({to:f.to,data:f.data||'0x',value:hx(f.value)})}
say('Your wallet signs '+t.length+' steps as one: everything happens, or nothing does. '+(t.length<todo().length?'One more confirmation follows: it needs the number of your new position. ':'')+'Confirm it in your wallet.');
let r;try{r=await eth.request({method:'wallet_sendCalls',params:[{version:'2.0.0',from:a,chainId:cid,atomicRequired:true,calls}]})}
catch(e){if((e&&e.code===4001)||!NO.test(((e&&e.message)||'')+' '+((e&&e.code)||'')))throw e;single=true;return null}
const v=JSON.stringify({id:r&&r.id?r.id:r,ns:t.map(s=>s.n)});mark(v);return follow(eth,v)}
const todo=()=>P.steps.filter(s=>!s.done);
// What can go into one transaction: up to a step that needs the number of a position opened before it.
const group=()=>{const t=todo(),i=t.findIndex((s,k)=>k>0&&s.waits);return i<0?t:t.slice(0,i)};
const all=(ns,h,safe,batch)=>Promise.all(ns.map(n=>report(n,h,safe,batch)));
// Inside the Safe app: the Safe Apps protocol over postMessage.
const inFrame=window.parent!==window;let rid=0;const wait={};
window.addEventListener('message',e=>{const d=e.data;if(d&&d.id&&wait[d.id]){wait[d.id](d);delete wait[d.id]}});
const sapp=(method,params)=>new Promise((res,rej)=>{const id='btb'+(++rid);wait[id]=d=>d.success===false?rej(new Error(d.error||'Safe refused')):res(d.data);window.parent.postMessage({id,method,params,env:{sdkVersion:'9.1.0'}},'*');setTimeout(()=>{if(wait[id]){delete wait[id];rej(new Error('no answer from the Safe app'))}},120000)});
async function viaSafeApp(){const info=await sapp('getSafeInfo',{});if(!info||String(info.safeAddress).toLowerCase()!==P.wallet.toLowerCase()){say('This Safe is '+(info&&info.safeAddress)+', but the link is for '+P.wallet+'. Open it in that Safe.');return}
if(Number(info.chainId)!==Number(P.chainId)){say('Switch the Safe app to the right network for this link.');return}
await rest();const g=group(),txs=[];for(const s of g){const f=await fresh(s);txs.push({to:f.to,value:BigInt(hx(f.value)).toString(),data:f.data||'0x'})}
say('Confirm in the Safe: '+txs.length+' step'+(txs.length>1?'s':'')+' as one transaction.');const r=await sapp('sendTransactions',{txs,params:{}});
await all(g.map(s=>s.n),r.safeTxHash,true);say('Queued in the Safe. It runs once enough owners sign and someone executes it.');setTimeout(()=>location.reload(),2500)}
async function propose(a,eth){await rest();say('Preparing the Safe transaction...');const r=await fetch('/api/v1/safe/prepare/'+P.token);const j=await r.json();if(!r.ok){say(j.error||'could not prepare');return}
say('Sign the Safe transaction in your wallet (a signature, no gas). Nonce '+j.nonce+'.');const sig=await eth.request({method:'eth_signTypedData_v4',params:[a,JSON.stringify(j.typedData)]});
const p=await post('/api/v1/safe/propose',{token:P.token,sender:a,signature:sig,nonce:j.nonce});const q=await p.json();if(!p.ok){say('The Safe did not take it: '+(q.error||''));return}
await all(j.steps,q.safeTxHash,true);say('Proposed: it is in every owner’s Safe queue now. '+(P.safe.threshold>1?'It needs '+(P.safe.threshold-1)+' more owner signature(s), then anyone executes it.':'Execute it in the Safe app.'));setTimeout(()=>location.reload(),3000)}
async function direct(a,eth){const cid='0x'+Number(P.chainId).toString(16);if((await eth.request({method:'eth_chainId'}))!==cid){say('Switching network in your wallet...');await eth.request({method:'wallet_switchEthereumChain',params:[{chainId:cid}]})}
const old=marked();if(old&&!await follow(eth,old))return;let part=null;
for(;;){if(part===null){await rest();if(!todo().length)break;const r=await batched(a,eth,cid);if(r===false)return;if(r)continue}
const s0=todo()[0];if(!s0||(P.safe&&s0.waits&&P.steps.some(x=>x.done)))break;if(part!==null&&s0.part!==part&&!P.safe){part=null;continue}part=s0.part;const s=await fresh(s0);
say((P.steps.length>1?'Your wallet confirms the steps one by one. ':'')+'Step '+s.n+' of '+P.steps.length+(s.label?' ('+s.label+')':'')+': confirm it in your wallet.');
const h=await eth.request({method:'eth_sendTransaction',params:[{from:a,to:s.to,data:s.data||'0x',value:hx(s.value)}]});
if(P.safe){await report(s.n,h,true);s0.done=true;say('Step '+s.n+' queued in the Safe.');continue}
await report(s.n,h);say('Step '+s.n+' sent. Waiting for it to confirm...');let ok=false;
for(let i=0;i<150&&!ok;i++){const r=await eth.request({method:'eth_getTransactionReceipt',params:[h]}).catch(()=>null);if(r){if(r.status==='0x0'){say('Step '+s.n+' failed on chain. Nothing after it was sent.');setTimeout(()=>location.reload(),2500);return}ok=true}else await sleep(2000)}
if(!ok){say('Step '+s.n+' has not confirmed yet. Reload this page in a moment to continue.');return}s0.done=true}
say(P.safe?'Queued in the Safe. It runs once enough owners sign and someone executes it.':'All signed. Checking on chain...');setTimeout(()=>location.reload(),1500)}
async function go(b){b.disabled=true;try{if(inFrame){await viaSafeApp();b.disabled=false;return}
const eth=window.ethereum;if(!eth){say('No wallet in this browser. Open this page in your wallet app, in a browser with a wallet extension'+(P.safe?', or use Open in Safe.':'.'));b.disabled=false;return}
const[a]=await eth.request({method:'eth_requestAccounts'});const me=(a||'').toLowerCase();
if(me===P.wallet.toLowerCase()){await direct(a,eth)}
else if(P.safe&&P.safe.owners.map(o=>o.toLowerCase()).includes(me)){await propose(a,eth)}
else{say('This is for '+P.wallet+'. Switch to that account'+(P.safe?' (or to one of the Safe’s owners)':'')+' and try again.')}}
catch(e){if(e instanceof Changed){b.textContent='Sign at the new price';say(e.message+' Nothing was sent. Press again to go on.');b.disabled=false;return}
const some=P.steps.some(s=>s.done);say(e&&e.code===4001?(some?'Cancelled in your wallet. The steps before it are done; press again to continue.':'Cancelled in your wallet. Nothing was sent.'):'Stopped: '+((e&&(e.shortMessage||e.message))||e))}b.disabled=false}
const b=$('sign');if(b)b.addEventListener('click',()=>go(b));if(inFrame&&b){b.textContent='Queue in this Safe'}
// Say how this wallet will sign before anything is pressed, when it is already connected.
else if(b&&!P.safe&&todo().length>1&&window.ethereum)window.ethereum.request({method:'eth_accounts'}).then(async l=>{if(!l||!l[0]||l[0].toLowerCase()!==P.wallet.toLowerCase())return;const one=await window.btbCan(P.chainId);if(!b.disabled)say(one?(group().length<todo().length?'Two confirmations: your wallet signs '+group().length+' steps as one, then the rest, which needs the number of your new position.':'Your wallet can sign all steps as one: everything happens, or nothing does.'):'Your wallet confirms '+todo().length+' transactions one after the other. If it stops halfway, come back to this page to continue.')}).catch(()=>{})})();"#;

/// Solana signing (Wallet Standard: Phantom, Solflare, Backpack...): each step is built fresh by the API when signed.
const SOL_JS: &str = r#"(()=>{const P=JSON.parse(document.getElementById('plan').textContent),$=id=>document.getElementById(id),say=t=>{$('msg').textContent=t};
const W=[];const add=(...ws)=>{for(const w of ws){if(w.chains&&w.chains.some(c=>c.startsWith('solana:'))&&w.features&&w.features['solana:signAndSendTransaction']&&w.features['standard:connect']&&!W.some(x=>x.name===w.name))W.push(w)}draw();return()=>{}};
const api={register:add};window.addEventListener('wallet-standard:register-wallet',e=>{try{e.detail(api)}catch(_){}});try{window.dispatchEvent(new CustomEvent('wallet-standard:app-ready',{detail:api}))}catch(_){}
const B58='123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';const b58=u=>{let n=0n;for(const b of u)n=n*256n+BigInt(b);let s='';while(n>0n){s=B58[Number(n%58n)]+s;n/=58n}for(const b of u){if(b!==0)break;s='1'+s}return s};
const fromB64=b=>Uint8Array.from(atob(b),c=>c.charCodeAt(0));let wallet=null,acct=null;
const toB64=u=>{let s='';for(const b of u)s+=String.fromCharCode(b);return btoa(s)};
const KEYARG={build_add_liquidity:'positionMint',build_pump_launch:'mint'};
async function freshKey(){try{const k=await crypto.subtle.generateKey({name:'Ed25519'},false,['sign','verify']);const pub=new Uint8Array(await crypto.subtle.exportKey('raw',k.publicKey));return{k,pub,addr:b58(pub)}}catch(_){return null}}
const cu=(u,o)=>{let v=0,sh=0,n=0;for(;;){const b=u[o+n];v|=(b&127)<<sh;n++;if(!(b&128))break;sh+=7}return[v,n]};
async function addSig(t,fk){const[ns,a]=cu(t,0),ms=a+64*ns,m=t.subarray(ms);let o=(m[0]&128)?1:0;const req=m[o];o+=3;const[,b]=cu(m,o);o+=b;
for(let i=0;i<req;i++){const k=m.subarray(o+32*i,o+32*i+32);if(k.every((x,j)=>x===fk.pub[j])){t.set(new Uint8Array(await crypto.subtle.sign('Ed25519',fk.k.privateKey,m)),a+64*i);return true}}return false}
function draw(){const box=$('wallets');if(!box||acct)return;box.innerHTML='';if(!W.length){box.textContent='No Solana wallet found in this browser. Open Phantom, Solflare or Backpack, then reload.';return}
for(const w of W){const b=document.createElement('button');b.className='btn';b.textContent=w.name;b.onclick=()=>connect(w);box.appendChild(b)}}
async function connect(w){try{const r=await w.features['standard:connect'].connect();acct=r.accounts.find(a=>a.address===P.wallet)||r.accounts[0];wallet=w;
if(!acct||acct.address!==P.wallet){say('Connected '+(acct&&acct.address)+', but this is for '+P.wallet+'. Switch account in '+w.name+'.');acct=null;return}
$('wallets').innerHTML='';$('sign').hidden=false;say('Connected '+w.name+'. Press Sign.')}catch(_){say('Not connected.')}}
$('sign').onclick=async()=>{for(const s of P.steps){if(s.done)continue;try{say('Step '+s.n+': building it fresh and checking it...');
const fk=KEYARG[s.tool]&&wallet.features['solana:signTransaction']?await freshKey():null;const args=Object.assign({},s.args);if(fk)args[KEYARG[s.tool]]=fk.addr;
const r=await fetch(P.routes[s.tool],{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(args)});const j=await r.json();
if(!r.ok||!j.transaction){say((j.error&&j.error.message)||j.signLinkWithheld||'BTB could not build this step.');return}
if(j.simulation&&j.simulation.status==='reverted'){say('The dry run failed on Solana, so nothing was sent.'+(j.simulation.logs?' Last log: '+j.simulation.logs.slice(-1)[0]:''));return}
if(j.simulation&&j.simulation.status==='skipped'){say(j.simulation.reason||'The dry run could not run, so nothing was sent.');return}
say('Step '+s.n+': confirm in '+wallet.name+'.');let sig;
if(fk){const[o]=await wallet.features['solana:signTransaction'].signTransaction({account:acct,chain:'solana:mainnet',transaction:fromB64(j.transaction.data)});
const t=new Uint8Array(o.signedTransaction);if(!await addSig(t,fk)){say('The wallet changed the transaction in a way BTB cannot finish. Nothing was sent.');return}
say('Step '+s.n+': sending...');const q=await fetch('/api/v1/solana/send',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({transaction:toB64(t)})});const z=await q.json().catch(()=>({}));
if(!q.ok||!z.signature){say('Solana did not accept it, so nothing happened: '+((z.error&&z.error.message)||'unknown error'));return}sig=z.signature}
else{const[o]=await wallet.features['solana:signAndSendTransaction'].signAndSendTransaction({account:acct,chain:'solana:mainnet',transaction:fromB64(j.transaction.data)});sig=b58(o.signature)}await fetch('/api/v1/sign-status',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({id:P.id,step:s.n,hash:sig})}).catch(()=>{});s.done=true;say('Step '+s.n+' sent.');
if(P.steps.some(x=>!x.done)){say('Step '+s.n+' sent. Waiting for it to confirm before the next step...');let ok=false;for(let k=0;k<45&&!ok;k++){await new Promise(f=>setTimeout(f,1500));try{const t=await (await fetch('/api/v1/tools/tx_status?chain=solana&hash='+encodeURIComponent(sig),{cache:'no-store'})).json();if(t.status==='failed'){say('Step '+s.n+' failed on Solana, so the next step was not sent.');return}ok=t.status==='confirmed'}catch(_){}}
if(!ok){say('Step '+s.n+' has not confirmed yet. Press Sign again in a moment to continue with the next step.');return}}}
catch(e){say(/reject|cancel|denied/i.test(e&&e.message||'')?'Declined in your wallet. Nothing was sent.':'The wallet stopped it, so nothing was sent ('+((e&&e.message)||'no reason given')+'). Press Sign to try again with a fresh build.');return}}
say('All sent. Checking on chain...');setTimeout(()=>location.reload(),3000)};draw()})();"#;

async fn sign(State(app): State<App>, h: HeaderMap, Path(token): Path<String>) -> Response {
    let mut pg = Page::new("Review and sign", "", None);
    pg.noindex = true;
    pg.tools.extend(["sign_status", "explain_tx"]);
    let mut plan = match signlink::open(&token) {
        signlink::Opened::Ok(p) => p,
        signlink::Opened::Invalid => return bad(pg.render(&note("This link was changed or cut short. Ask whoever sent it for a new one.", true))),
        signlink::Opened::Unavailable => return bad(pg.render(&note("Signing is not set up on this server.", true))),
    };
    // A bundle opened later than it was built, or stopped halfway: build it again from live balances before showing it.
    let mut stuck = None;
    if plan["bundle"].is_array() && let Ok(now) = api(&app, "sign_status", args(&[("signLink", json!(token))])).await {
        let part = crate::bundle::confirmed(&now);
        let old = chrono::Utc::now().timestamp_millis() - plan["builtAt"].as_i64().unwrap_or(0) > 300_000;
        let waits = now["steps"].as_array().into_iter().flatten().any(|x| !matches!(x["status"].as_str(), Some("confirmed" | "failed" | "not_signed_yet")));
        if now["done"] != true && !waits && (part > 0 || old && now["linkExpired"] != true) && let Some(snap) = crate::snapshot_now(&app).await {
            let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
            match crate::bundle::refresh(&token, &now, &ctx).await {
                Ok(_) => if let signlink::Opened::Ok(p) = signlink::open(&token) { plan = p },
                Err(e) => stuck = Some(e.0),
            }
        }
    }
    let chain_id = plan["chainId"].as_i64().unwrap_or(0);
    let solana = plan["vm"] == "solana";
    let w = s(&plan, "wallet").to_string();
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_default();
    // In parallel: what was signed, the Safe (if the wallet is one), the decoded calls, and a dry run now.
    let sim_steps: Vec<(String, String, u128)> = steps.iter().map(|x| (s(x, "to").to_string(), x["data"].as_str().unwrap_or("0x").to_string(), hex_u128(&x["value"]))).collect();
    let (status, safe, explained) = futures::join!(
        api(&app, "sign_status", args(&[("signLink", json!(token))])),
        async { if solana { None } else { crate::safe::info(&app.http, chain_id, &w).await } },
        async { if solana { None } else { api(&app, "explain_tx", args(&[("signLink", json!(token))])).await.ok() } },
    );
    let status = status.ok();
    // Steps already sent are never dry run again (their tokens have moved): only the ones still to sign are.
    let sent_state = |n: usize| status.as_ref().and_then(|s| s["steps"].as_array()).and_then(|a| a.iter().find(|r| r["step"].as_u64() == Some(n as u64))).and_then(|r| r["status"].as_str()).is_some_and(|x| matches!(x, "confirmed" | "pending" | "unknown" | "failed" | "queued" | "ready_to_execute"));
    let mut todo: Vec<usize> = (0..sim_steps.len()).filter(|i| !sent_state(i + 1)).collect();
    let all_sent = todo.is_empty() && !sim_steps.is_empty();
    // Staking a position this link opens can only be checked once its number exists.
    let later = todo.iter().skip(1).position(|i| steps[*i]["waits"] == true).map(|at| todo.split_off(at + 1)).unwrap_or_default();
    let todo_steps: Vec<crate::sim::Step> = todo.iter().map(|i| { let (t, d, v) = &sim_steps[*i]; crate::sim::Step { to: t, data: d, value: *v } }).collect();
    let (dry_todo, sim_changes, queue, gas_price_res) = futures::join!(
        async { if solana || todo_steps.is_empty() { vec![] } else { crate::sim::steps(&app.http, chain_id, &w, &todo_steps).await } },
        async { if solana || all_sent || todo_steps.is_empty() { vec![] } else { crate::sim::changes(&app.http, chain_id, &w, &todo_steps).await } },
        async { match &safe { Some(i) => crate::safe::queued(&app.http, chain_id, &w, i.nonce).await, None => vec![] } },
        async {
            if solana || all_sent {
                None
            } else {
                crate::rpcpool::post(&app.http, chain_id, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_gasPrice", "params": [] }), std::time::Duration::from_secs(6))
                    .await
                    .ok()
                    .and_then(|v| v["result"].as_str().and_then(|h| u128::from_str_radix(h.trim_start_matches("0x"), 16).ok()))
            }
        }
    );
    let mut dry_now: Vec<Value> = vec![Value::Null; sim_steps.len()];
    for (k, i) in todo.iter().enumerate() {
        if let Some(d) = dry_todo.get(k) { dry_now[*i] = d.clone(); }
    }
    for i in later { dry_now[i] = json!({ "status": "not reached" }); }
    // What the wallet pays and gets: from the receipts once every step is sent, else from the dry run of what is left.
    // Money sent to someone else is shown on its own: in the net it would hide what a swap before it brought in.
    let receipt_rows: Vec<(String, String, f64)> = status.as_ref().and_then(|s| s["walletChanges"].as_array()).into_iter().flatten().filter(|c| c["kind"].is_null())
        .map(|c| (s(c, "token").to_string(), s(c, "symbol").to_string(), c["amount"].as_f64().unwrap_or(0.0))).collect();
    // Debts and deposits at a lender: rows of their own, never "paid" or "got".
    let mut lender: Vec<(String, String, f64)> = status.as_ref().filter(|_| all_sent).and_then(|x| x["walletChanges"].as_array()).into_iter().flatten().filter(|c| c["kind"].is_string()).map(|c| (s(c, "label").to_string(), s(c, "of").to_string(), c["amount"].as_f64().unwrap_or(0.0).abs())).collect();
    let left: Vec<Value> = todo.iter().filter_map(|i| steps.get(*i).cloned()).collect();
    let coin_key = |t: &str| if t == "native" || t.starts_with("0xeeee") { crate::outcome::coin_key(chain_id) } else { (chain_id, t.to_string()) };
    let wrapped_key = crate::outcome::coin_key(chain_id);
    let (money, sent, native_px) = if solana {
        (vec![], vec![], None)
    } else if all_sent {
        let sent = status.as_ref().and_then(|x| x["sent"].as_array().cloned()).unwrap_or_default();
        let rows = crate::signlink::before_sending(&receipt_rows, &sent);
        let mut keys: Vec<(i64, String)> = rows.iter().map(|r| coin_key(&r.0)).chain(sent.iter().map(|x| coin_key(s(x, "token")))).collect();
        keys.push(wrapped_key.clone());
        let px = crate::portfolio::prices(&app.http, &keys).await;
        let rows = rows.into_iter().map(|(t, sym, a)| (sym, a, px.get(&coin_key(&t)).map(|p| p * a))).collect::<Vec<_>>();
        let sent = sent.into_iter().map(|x| { let u = px.get(&coin_key(s(&x, "token"))).zip(x["amount"].as_f64()).map(|(p, a)| p * a); (x, u) }).collect::<Vec<_>>();
        (rows, sent, px.get(&wrapped_key).copied())
    } else {
        let mut keys: Vec<(i64, String)> = sim_changes.iter().map(|(t, _)| coin_key(t)).collect();
        // A token that only passes through nets to nothing, so the dry run's changes do not list it.
        keys.extend(left.iter().filter_map(|x| x["to"].as_str()).map(|t| (chain_id, t.to_lowercase())));
        keys.push(wrapped_key.clone());
        let (px, sent, metas) = futures::join!(
            crate::portfolio::prices(&app.http, &keys),
            crate::signlink::sends(&app.http, chain_id, &w, &left),
            futures::future::join_all(sim_changes.iter().map(|(t, _)| {
                let app = app.clone();
                let t = t.clone();
                async move {
                    if t.starts_with("0xeeee") {
                        (crate::txstatus::native_symbol(chain_id).unwrap_or("ETH").to_string(), 18)
                    } else {
                        crate::swap::token_meta(&app.http, &app.tokens, chain_id, &t).await.map(|m| (m.0, m.1)).unwrap_or(("?".into(), 18))
                    }
                }
            }))
        );
        let net: Vec<(String, String, f64)> = sim_changes.iter().zip(metas).map(|((t, d), (sym, dec))| (if t.starts_with("0xeeee") { "native".into() } else { t.to_lowercase() }, sym, *d as f64 / 10f64.powi(dec as i32))).collect();
        let ofs = futures::future::join_all(net.iter().map(|(t, sym, _)| crate::outcome::of(&app.http, chain_id, t, sym))).await;
        let net: Vec<_> = net.into_iter().zip(ofs).filter_map(|(r, o)| match o { Some(o) => { lender.push((o.label(r.2 > 0.0).into(), o.symbol, r.2.abs())); None } None => Some(r) }).collect();
        // Without a dry run there is nothing to split.
        let rows = if net.is_empty() { vec![] } else { crate::signlink::before_sending(&net, &sent) };
        let rows = rows.into_iter().map(|(t, sym, a)| (sym, a, px.get(&coin_key(&t)).map(|p| p * a))).collect::<Vec<_>>();
        let sent = sent.into_iter().map(|x| { let u = px.get(&coin_key(s(&x, "token"))).zip(x["amount"].as_f64()).map(|(p, a)| p * a); (x, u) }).collect::<Vec<_>>();
        (rows, sent, px.get(&wrapped_key).copied())
    };
    let chain = if solana { "Solana".to_string() } else { crate::portfolio::chain_label(chain_id) };
    let native = crate::txstatus::native_symbol(chain_id).unwrap_or("ETH");
    let st: Vec<Value> = status.as_ref().and_then(|s| s["steps"].as_array().cloned()).unwrap_or_default();
    let done = status.as_ref().is_some_and(|s| s["done"] == true);
    let failed = st.iter().any(|x| x["status"] == "failed");
    let queued = st.iter().any(|x| matches!(x["status"].as_str(), Some("queued" | "ready_to_execute")));
    let has_swap = steps.iter().any(|x| !x["swap"].is_null());
    // A Safe signs over hours, not minutes: its link stays usable (every step is dry run again right here).
    let expired = chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0) && (safe.is_none() || has_swap);
    // A bundle stopped halfway is continued from here, also after its 15 minutes.
    let finished = status.as_ref().map(crate::bundle::confirmed).unwrap_or(0);
    // The source side of a bridge is confirmed: nothing is left to sign, the money is on its way.
    let bridge = crate::signlink::bridge_of(&plan).cloned();
    let stage = status.as_ref().and_then(|x| x["bridge"]["stage"].as_str()).unwrap_or("").to_string();
    let bridging = !done && !stage.is_empty();
    let halfway = plan["bundle"].is_array() && !done && finished > 0 && !bridging;
    let expired = expired && !halfway;
    let state = if done { (if bridge.is_some() { "Delivered" } else { "Signed" }, "ok") } else if stage == "failed" { ("Not delivered", "warn") } else if bridging { ("On its way", "info") } else if halfway { ("Partly done", "warn") } else if failed { ("Failed", "warn") } else if queued { ("Queued in the Safe", "info") } else if expired { ("Expired", "muted") } else { ("Waiting for signature", "up") };
    let who = match &safe { Some(i) => format!("the Safe <span class=\"mono\" title=\"{}\">{}</span> ({} of {} owners)", esc(&w), esc(&short(&w)), i.threshold, i.owners.len()), None => format!("<span class=\"mono\" title=\"{}\">{}</span>", esc(&w), esc(&short(&w))) };
    let mut body = format!(
        r#"<section class="bar signtop"><div style="display:flex;flex-wrap:wrap;gap:4px 12px;align-items:baseline"><h1>{}</h1><span class="{}" style="font-weight:600">{}</span></div><span class="muted">{who} on {}</span></section>"#,
        esc(s(&plan, "title")), state.1, state.0, esc(&chain),
    );
    // One sentence on what this does, then the one warning that matters most; the rest is listed under it.
    if done || bridging {
        if let Some(t) = status.as_ref().and_then(|x| x["summary"].as_str()) { body.push_str(&format!(r#"<p class="signsay">{}</p>"#, esc(t))); }
    } else {
        if halfway {
            let labels = plan["partLabels"].as_array().cloned().unwrap_or_default();
            let part = |i: usize| steps.get(i).and_then(|x| x["part"].as_u64()).unwrap_or(0) as usize;
            let next = part(finished);
            let mut names: Vec<String> = (0..finished).map(part).filter(|p| *p != next).filter_map(|p| labels.get(p).and_then(|l| l.as_str()).map(String::from)).collect();
            names.dedup();
            let now: Vec<String> = status.as_ref().and_then(|x| x["walletChanges"].as_array()).into_iter().flatten().filter(|c| c["amount"].as_f64().unwrap_or(0.0) > 0.0).map(|c| format!("{} {}", crate::outcome::say(c["amount"].as_f64().unwrap_or(0.0)), s(c, "symbol"))).collect();
            body.push_str(&note(&format!("{finished} of {} transactions are done{}. {} The rest below was built again from your live balances.", steps.len(), if names.is_empty() { String::new() } else { format!(": {}", names.join("; ")) }, if now.is_empty() { "Your money is in your wallet or in the positions named above.".to_string() } else { format!("In your wallet now from these steps: {}.", now.join(", ")) }), false));
        } else if let Some(t) = plan["summary"].as_str() {
            body.push_str(&format!(r#"<p class="signsay">{}</p>"#, esc(t)));
        }
        if let Some(t) = plan["note"].as_str() { body.push_str(&note(t, true)); }
        if let Some(t) = plan["warning"].as_str() { body.push_str(&note(t, true)); }
        if let Some(t) = plan["sendTo"].as_str() { body.push_str(&format!(r#"<p>Sends to <span class="mono" style="overflow-wrap:anywhere">{}</span></p>"#, esc(t))); }
        let all: Vec<&str> = plan["warnings"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        if !all.is_empty() {
            body.push_str(&format!(r#"<details class="qdet"><summary><span>All notes ({})</span><span class="chev"></span></summary>{}</details>"#, all.len(), all.iter().map(|x| format!("<p>{}</p>", esc(x))).collect::<String>()));
        }
    }
    // A coin launch: the coin itself, as everyone will see it.
    if let Some(l) = plan["launch"]["rows"].as_array() {
        let img = s(&plan["launch"], "image");
        let pic = if img.starts_with("https://") { format!(r#"<img src="{}" alt="The coin's picture" width="72" height="72" style="border-radius:14px;margin:12px 0 4px">"#, esc(img)) } else { String::new() };
        body.push_str(&format!(r#"<section class="sumcard2">{pic}{}</section>"#, l.iter().map(|r| format!(r#"<div class="sr1"><div class="k">{}</div><div class="vals" style="overflow-wrap:anywhere">{}</div></div>"#, esc(r[0].as_str().unwrap_or("")), esc(r[1].as_str().unwrap_or("")))).collect::<String>()));
    }
    // The summary: what you pay, what you get, fees, network cost.
    if !solana {
        let fmt = |a: f64| crate::pools::num_text((a.abs() * 1e6).round() / 1e6);
        let line = |r: &(String, f64, Option<f64>)| format!(r#"<div class="mline"><span class="amt">{} {}</span><span class="muted">{}</span></div>"#, fmt(r.1), esc(&r.0), r.2.map(|u| format!("${}", crate::pools::num_text((u.abs() * 100.0).round() / 100.0))).unwrap_or_default());
        // Change from rounding in a bundle is not worth a line.
        let money: Vec<_> = if plan["bundle"].is_array() { money.into_iter().filter(|r| r.2.is_none_or(|u| u.abs() >= 0.005)).collect() } else { money };
        let pay: String = money.iter().filter(|r| r.1 < 0.0).map(line).collect();
        let get: String = money.iter().filter(|r| r.1 > 0.0).map(line).collect();
        let gas_units: u64 = dry_now.iter().filter_map(|d| d["gasUsed"].as_u64()).sum();
        let paid_gas = status.as_ref().and_then(|s| s["gasPaid"].as_str()).and_then(|g| g.split_whitespace().next()).and_then(|g| g.parse::<f64>().ok());
        let gas_usd = if all_sent {
            paid_gas.zip(native_px).map(|(g, p)| g * p)
        } else if gas_units > 0 {
            gas_price_res.zip(native_px).map(|(g, p)| gas_units as f64 * g as f64 / 1e18 * p)
        } else { None };
        // What a bridge brings arrives on the other chain, so no receipt here shows it.
        let get = match &bridge {
            Some(b) => {
                let d = status.as_ref().map(|x| x["bridge"].clone()).unwrap_or(Value::Null);
                let amount = if done { d["received"].as_str().map(String::from) } else { b["receive"].as_str().map(|r| format!("about {r}")) }.unwrap_or_default();
                let link = d["receivingLink"].as_str().filter(|l| l.starts_with("https://")).map(|l| format!(r#"<div class="muted" style="font-size:var(--t-foot)"><a href="{}">Delivery transaction</a></div>"#, esc(l))).unwrap_or_default();
                format!(r#"{get}<div class="mline"><span class="amt">{}</span><span class="muted">on {}</span></div>{link}"#, esc(&amount), esc(s(b, "to")))
            }
            None => get,
        };
        let fee = s(&plan, "fee");
        let gone: String = sent.iter().map(|(x, u)| format!(r#"{}<div class="muted mono" style="font-size:var(--t-foot);overflow-wrap:anywhere">to {}</div>"#, line(&(s(x, "symbol").to_string(), x["amount"].as_f64().unwrap_or(0.0), *u)), esc(s(x, "to")))).collect();
        let row = |k: &str, v: &str| format!(r#"<div class="sr1"><div class="k">{k}</div><div class="vals">{v}</div></div>"#);
        let quiet = |t: &str| format!(r#"<div class="muted">{t}</div>"#);
        let mut rows = String::new();
        // A plain send has neither a price nor a result: only the send is shown.
        if gone.is_empty() || !pay.is_empty() || !get.is_empty() {
            let swaps = has_swap || plan["bundle"].as_array().into_iter().flatten().any(|x| matches!(x["do"].as_str(), Some("swap" | "sell_all" | "sell_many")));
            let approvals = !steps.is_empty() && steps.iter().all(|x| s(x, "data").starts_with("0x095ea7b3"));
            let none = if swaps && all_sent { format!("The amount in {native} could not be read right now. It is in the transaction linked under Steps") } else if approvals { "Nothing: this only gives an approval".to_string() } else if all_sent { "No tokens came back to the wallet".to_string() } else { "No tokens come back to the wallet".to_string() };
            rows.push_str(&row(if all_sent { "You paid" } else { "You pay" }, &if pay.is_empty() { quiet("No tokens leave your wallet (only gas)") } else { pay }));
            if !get.is_empty() || lender.is_empty() && !plan["added"].as_array().is_some_and(|x| !x.is_empty()) { rows.push_str(&row(if all_sent { "You got" } else { "You get" }, &if get.is_empty() { quiet(&none) } else { get })); }
        }
        for (label, sym, a) in &lender {
            rows.push_str(&row(label, &format!(r#"<div class="mline"><span class="amt">{} {}</span></div>"#, fmt(*a), esc(sym))));
        }
        for x in plan["added"].as_array().into_iter().flatten() {
            rows.push_str(&row(if all_sent { "Added to position" } else { "Goes into the position" }, &format!(r#"<div class="mline"><span class="amt">{} {}</span><span class="muted">{}</span></div>"#, fmt(x["amount"].as_f64().unwrap_or(0.0)), esc(s(x, "symbol")), esc(s(x, "to")))));
        }
        if !gone.is_empty() { rows.push_str(&row(if all_sent { "You sent" } else { "You send" }, &gone)); }
        body.push_str(&format!(
            r#"<section class="sumcard2">{rows}<details class="qdet"><summary><span>Fees and network</span><span class="chev"></span></summary><div class="qr"><span>Fees</span><b>{}</b></div><div class="qr"><span>Network</span><b>{}</b></div></details></section>"#,
            if fee.is_empty() { "None from BTB" } else { fee },
            match gas_usd { Some(u) if all_sent => format!("${} in {native} for gas, paid", if u < 0.01 { "under 0.01".to_string() } else { crate::pools::num_text((u * 100.0).round() / 100.0) }), Some(u) => format!("about ${} in {native} for gas", if u < 0.01 { "0.01".to_string() } else { crate::pools::num_text((u * 100.0).round() / 100.0) }), None => format!("gas, paid in {native}") },
        ));
    }
    if let Some(i) = &safe {
        let page = format!("{}/sign/{}", crate::base_url(&h), token);
        let open = crate::safe::open_in_safe(chain_id, &w, &page);
        let clash = queue.iter().any(|q| q["nonce"].as_u64() == Some(i.nonce));
        body.push_str(&format!(
            r#"<section class="panel"><div class="ph"><h2>This wallet is a Safe</h2>{}</div><div class="pad"><p style="margin:0 0 8px;color:var(--soft)">Signing here queues one Safe transaction{}. It runs once {} of the {} owners sign and someone executes it. Owners can sign with their own wallet below (one signature, no gas), or open this page inside the Safe app.</p><div class="muted" style="font-size:var(--t-sub)">Safe nonce now: <span class="mono">{}</span>{}{}</div></div></section>"#,
            open.map(|u| format!(r#"<a class="btn go" href="{}" target="_blank" rel="noopener">Open in Safe</a>"#, esc(&u))).unwrap_or_default(),
            if steps.len() > 1 { format!(" with all {} steps bundled, run in order and all or nothing", steps.len()) } else { String::new() },
            i.threshold, i.owners.len(), i.nonce,
            if queue.is_empty() { String::new() } else { format!(" · {} transaction(s) already waiting in its queue", queue.len()) },
            if clash { " · another queued transaction already holds this nonce, so this one takes the next free one" } else { "" },
        ));
    }
    let dry_label = {
        let verdicts: Vec<&str> = todo.iter().filter_map(|i| dry_now[*i]["status"].as_str()).collect();
        if all_sent { ("sent", "muted") } else if verdicts.iter().any(|x| *x == "reverted") { ("dry run fails", "warn") } else if !verdicts.is_empty() && verdicts.iter().all(|x| matches!(*x, "passed" | "not reached")) { ("dry run passes", "ok") } else { ("", "muted") }
    };
    body.push_str(&format!(r#"<details class="panel stepsd"><summary><span>Steps <span class="cnt">{}</span></span><span class="{}">{}</span><span class="chev"></span></summary><div class="scroll"><table><thead>"#, steps.len(), dry_label.1, dry_label.0));
    // Once everything is sent there is nothing left to dry run.
    body.push_str(&format!(r#"<tr><th>#</th><th>Step</th><th>What it calls</th><th class="n">Sends</th>{}<th>Status</th></tr></thead><tbody>"#, if all_sent { "" } else { "<th>Dry run now</th>" }));
    let decoded: Vec<Value> = explained.as_ref().and_then(|e| e["steps"].as_array().cloned()).unwrap_or_default();
    let mut js_steps = vec![];
    for (i, x) in steps.iter().enumerate() {
        let n = i + 1;
        let row = st.iter().find(|r| r["step"].as_u64() == Some(n as u64));
        let state = row.and_then(|r| r["status"].as_str()).unwrap_or("not_signed_yet");
        let value = hex_u128(&x["value"]);
        let dec = decoded.get(i);
        let what = match dec {
            Some(d) => format!("{}{}<div class=\"muted mono\" style=\"font-size:var(--t-foot)\">{}</div>", esc(d["knownAs"].as_str().unwrap_or(&short(s(x, "to")))), d["function"].as_str().map(|f| format!(": <span class=\"mono\">{}</span>", esc(f.split('(').next().unwrap_or(f)))).unwrap_or_default(), esc(&brief_args(&d["args"]))),
            None if solana => "built when you sign".into(),
            None => format!("<span class=\"mono muted\">{}</span>", esc(&short(s(x, "to")))),
        };
        let dry = if all_sent { String::new() } else { format!(r#"<td class="wrap">{}</td>"#, if sent_state(n) { r#"<span class="muted">sent, see status</span>"#.to_string() } else { match dry_now.get(i).and_then(|d| d["status"].as_str()) {
            Some("passed") => r#"<span class="ok">passes</span>"#.to_string(),
            Some("reverted") => format!(r#"<span class="warn">fails: {}</span>"#, esc(dry_now[i]["reason"].as_str().unwrap_or("would revert"))),
            Some("not reached") => r#"<span class="muted">after the step before</span>"#.into(),
            _ if solana => r#"<span class="muted">when you sign</span>"#.into(),
            _ => r#"<span class="muted">n/a</span>"#.into(),
        } }) };
        let status = match state {
            "confirmed" => match row.and_then(|r| r["link"].as_str()).filter(|l| l.starts_with("https://")) {
                Some(l) => format!(r#"<a href="{}">confirmed</a>"#, esc(l)),
                None => r#"<span class="ok">confirmed</span>"#.into(),
            },
            "queued" | "ready_to_execute" => {
                let sf = &row.unwrap()["safe"];
                let label = if state == "queued" { format!("queued: {} of {} signed", sf["signatures"], sf["required"]) } else { "ready to execute".into() };
                match sf["link"].as_str() { Some(l) => format!(r#"<a href="{}" target="_blank" rel="noopener">{label}</a>"#, esc(l)), None => format!(r#"<span class="up">{label}</span>"#) }
            }
            "failed" => r#"<span class="warn">failed</span>"#.into(),
            "pending" | "unknown" => r#"<span class="info">sent</span>"#.into(),
            _ => r#"<span class="muted">to sign</span>"#.into(),
        };
        body.push_str(&format!(r#"<tr><td class="n">{n}</td><td class="wrap">{}</td><td class="wrap">{what}</td><td class="n">{}</td>{dry}<td>{status}</td></tr>"#, esc(s(x, "label")), if value > 0 { format!("{} {native}", amount(&format!("{}", value as f64 / 1e18))) } else { "0".into() }));
        let is_done = matches!(state, "confirmed" | "pending" | "unknown" | "queued" | "ready_to_execute");
        js_steps.push(if solana { json!({ "n": n, "tool": x["solana"]["tool"], "args": x["solana"]["args"], "done": is_done }) } else { json!({ "n": n, "part": x["part"], "waits": x["waits"], "label": x["label"], "to": x["to"], "data": x["data"], "value": x["value"], "swap": !x["swap"].is_null(), "done": is_done }) });
    }
    body.push_str("</tbody></table></div></details>");
    if let Some(alerts) = explained.as_ref().and_then(|e| e["alerts"].as_array()).filter(|a| !a.is_empty()) {
        body.push_str(&note(&format!("Check before signing: {}", alerts.iter().filter_map(|a| a.as_str()).collect::<Vec<_>>().join(" ")), true));
    }
    if done {
        body.push_str(&note("Every step confirmed on chain. This page stays as the receipt.", false));
    } else if bridging {
        if stage != "failed" {
            body.push_str(&note("Nothing is left to sign. This page updates on its own when the money arrives.", false));
            pg.refresh = Some(15);
        }
    } else if let Some(why) = stuck.as_ref().filter(|_| !expired) {
        body.push_str(&note(&format!("The remaining steps cannot be built right now: {why}"), true));
        body.push_str(r#"<div class="signbar"><a class="go big" href="">Try again</a></div>"#);
    } else if expired {
        body.push_str(&note("This expired: links last 15 minutes so prices and amounts stay fresh. Ask your AI to build it again.", false));
    } else if queued {
        body.push_str(&note("Queued in the Safe. Other owners sign it in the Safe app; this page updates on its own.", false));
        pg.refresh = Some(15);
    } else if solana {
        let routes = json!({ "build_pump_claim": "/api/v1/solana/pump/claim", "build_pump_launch": "/api/v1/solana/pump/launch", "build_swap": "/api/v1/solana/swap", "build_add_liquidity": "/api/v1/build/add-liquidity" });
        let plan_js = json!({ "id": plan["id"], "wallet": w, "steps": js_steps, "routes": routes }).to_string().replace('<', "\\u003c");
        body.push_str(&format!(r#"<div class="signbar"><div id="wallets" style="display:flex;flex-wrap:wrap;gap:8px"></div><div><button id="sign" class="go big" hidden>Sign</button></div><span id="msg" class="muted" role="status" aria-live="polite">Connect the Solana wallet {} to sign. Each step is built fresh and checked when you sign.</span></div><script type="application/json" id="plan">{plan_js}</script>"#, esc(&short(&w))));
        pg.extra_js = Some(SOL_JS);
    } else {
        let safe_js = safe.as_ref().map(|i| json!({ "threshold": i.threshold, "owners": i.owners, "nonce": i.nonce })).unwrap_or(Value::Null);
        let plan_js = json!({ "id": plan["id"], "token": token, "wallet": w, "chainId": chain_id, "steps": js_steps, "safe": safe_js, "bundle": plan["bundle"].is_array() }).to_string().replace('<', "\\u003c");
        let hint = if safe.is_some() { "Connect the Safe or one of its owners.".to_string() } else { format!("Signing as {}", short(&w)) };
        body.push_str(&format!(r#"<div class="signbar"><button id="sign" class="go big">{}</button><span id="msg" class="muted" role="status" aria-live="polite">{}</span></div><script type="application/json" id="plan">{plan_js}</script>"#, if safe.is_some() { "Sign for the Safe" } else if halfway { "Continue" } else { "Sign in wallet" }, esc(&hint)));
        pg.extra_js = Some(SIGN_JS);
    }
    if !done && !failed && st.iter().any(|x| x["status"] == "pending") {
        pg.refresh = Some(6);
    }
    let mut r = ok(pg.render(&body), "no-store");
    // "Open in Safe" shows this page in a frame at app.safe.global: that site may, no other.
    r.headers_mut().remove("x-frame-options");
    r.headers_mut().insert("content-security-policy", axum::http::HeaderValue::from_static(SIGN_FRAMES));
    r
}

// ---- docs: built from the API's own catalog (GET /api/v1) and MCP tools/list ----


// ---- the data site ----

fn contact() -> String {
    std::env::var("BTB_CONTACT").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| "https://btb.finance".into())
}
fn contact_link(label: &str) -> String {
    let c = contact();
    let href = if c.contains('@') && !c.starts_with("mailto:") { format!("mailto:{c}") } else { c };
    format!(r#"<a class="btn go" href="{}">{}</a>"#, esc(&href), esc(label))
}
fn code(id: &str, text: &str) -> String {
    format!(r#"<div class="copybox"><pre class="code" id="{id}">{}</pre><button data-copy="{id}" style="position:absolute;top:6px;right:6px;height:24px;font-size:var(--t-cap)">Copy</button></div>"#, esc(text))
}

/// What is covered right now, from the live data: pools and chains in the snapshot, protocols in the registry, RWA
/// tokens, lending and vault markets, tools.
async fn coverage(app: &App) -> (usize, usize, usize, usize, usize, usize) {
    let snap = crate::snapshot_now(app).await;
    let pools = snap.as_ref().map(|s| s.pools.len()).unwrap_or(0);
    let chains = snap.as_ref().map(|s| s.chains.len()).unwrap_or(0);
    let protocols = crate::registry::protocols().len();
    let rwa = api(app, "rwa_tokens", args(&[("limit", json!(1))])).await.ok().and_then(|v| v["matched"].as_u64()).unwrap_or(0) as usize;
    let markets = app.index.markets.read().await.len();
    let tools = tools::definitions().len();
    (pools, chains, protocols, rwa, markets, tools)
}

struct Dataset {
    id: &'static str,
    name: &'static str,
    what: &'static str,
    tools: &'static [&'static str],
    sample_tool: &'static str,
    sample_args: &'static str,
}

const DATASETS: &[Dataset] = &[
    Dataset { id: "wallets", name: "Wallet portfolios", what: "Any wallet's full DeFi position across 50+ chains and Solana: tokens, LP positions with range and fees, lending and debt with health factor, staking, locks, vaults, claimable rewards, net worth. Illiquid airdrops are not counted. Plus recent activity.", tools: &["wallet_overview", "wallet_portfolio", "wallet_positions", "wallet_tokens", "token_balance", "wallet_activity"], sample_tool: "wallet_tokens", sample_args: r#"{"wallet":"0x4225fc4876c4fcda39c12e237df5437b81dd1869","chain":"base","minUsd":10}"# },
    Dataset { id: "pools", name: "Liquidity pools", what: "Every DEX pool worth knowing on 40+ chains: TVL, volume, fees, measured APR, rewards (Merkl), a risk grade with reasons, wash-trading flags, earnings estimates and range simulations.", tools: &["top_pools", "search_pools", "pool_details", "compare_pools", "best_pools_for", "estimate_lp_earnings", "lp_range_sim", "chain_summary", "dex_summary"], sample_tool: "top_pools", sample_args: r#"{"chain":"base","sortBy":"fees","maxRisk":"B","limit":5}"# },
    Dataset { id: "yields", name: "Yields and rates", what: "Every way to earn on a token, ranked on the same terms: lending, vaults, staking (ETH and SOL), savings, LPs, tokenized treasuries, Pendle fixed rates and sponsored incentives, with 1, 7 and 30 day history.", tools: &["compare_yield", "lending_rates", "staking_rates", "pendle_markets", "merkl_incentives"], sample_tool: "compare_yield", sample_args: r#"{"token":"USDC","chain":"base","limit":5}"# },
    Dataset { id: "borrowing", name: "Borrowing", what: "Where any token can be borrowed against, across Aave, Compound, Spark, Euler, Fluid, Kamino, Venus and every Morpho market: max LTV, borrow APY, liquidity left. Loan health and liquidation prices.", tools: &["borrow_options", "loan_health"], sample_tool: "borrow_options", sample_args: r#"{"collateral":"cbBTC","chain":"base","limit":5}"# },
    Dataset { id: "tokens", name: "Tokens and real world assets", what: "Token addresses on every chain, prices, swap quotes, safety checks (honeypots, taxes, mint and freeze authority), and 1,500+ tokenized treasuries, funds, stocks, gold and pre-IPO tokens with issuer, chains, yield and who can buy them.", tools: &["find_token", "quote_swap", "quick_token_check", "token_safety", "rwa_tokens"], sample_tool: "rwa_tokens", sample_args: r#"{"type":"treasury","limit":5}"# },
    Dataset { id: "protocols", name: "Protocol registry", what: "160+ protocols researched for machines: official contract addresses per chain with their source, the functions to call, APIs, risks. Any contract's ABI and live reads.", tools: &["list_protocols", "get_protocol", "get_abi", "read_contract"], sample_tool: "get_protocol", sample_args: r#"{"protocol":"aave-v3","chain":"base"}"# },
    Dataset { id: "transactions", name: "Transactions", what: "Unsigned transactions for swaps, bridges, LP deposits, lending, borrowing and claims, each dry run step by step; decoding of any transaction or sign link before signing; status of any transaction.", tools: &["build_swap", "build_bridge", "build_add_liquidity", "build_lend", "build_borrow", "build_tx", "explain_tx", "tx_status"], sample_tool: "tx_status", sample_args: r#"{"chain":"ethereum","hash":"0x5c504ed432cb51138bcf09aa5e8a410dd4a1e204ef84bfed1be16dfba1b22060"}"# },
];

/// One-click install links for the AI apps, carrying this server's MCP address.
fn install_links(mcp: &str) -> (String, String, String) {
    use base64::Engine;
    let enc = |x: &str| x.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    (
        format!("https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=BTB%20Finance&connectorUrl={}", enc(mcp)),
        format!("cursor://anysphere.cursor-deeplink/mcp/install?name=btb-finance&config={}", enc(&base64::engine::general_purpose::STANDARD.encode(json!({ "url": mcp }).to_string()))),
        format!("vscode:mcp/install?{}", enc(&json!({ "name": "btb-finance", "type": "http", "url": mcp }).to_string())),
    )
}

/// The first row of a tool's answer, or None when the call failed or took too long (the home page never waits long).
async fn quick(app: &App, tool: &str, a: Map<String, Value>) -> Option<Value> {
    tokio::time::timeout(std::time::Duration::from_secs(20), api(app, tool, a)).await.ok()?.ok()
}

/// The home page answers at once from a copy kept for the address it was asked on; the copy is rebuilt in the
/// background once a minute while people visit, so its live answers stay fresh without making anyone wait.
async fn home(app: App, h: HeaderMap) -> Response {
    static PAGES: std::sync::LazyLock<std::sync::Mutex<HashMap<String, (Instant, String, bool)>>> = std::sync::LazyLock::new(Default::default);
    static BUSY: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);
    let base = crate::base_url(&h);
    let cached = PAGES.lock().unwrap().get(&base).cloned();
    let stale = cached.as_ref().is_none_or(|(at, _, full)| at.elapsed() > std::time::Duration::from_secs(if *full { 60 } else { 3 }));
    if stale && BUSY.lock().unwrap().insert(base.clone()) {
        let (app2, b2) = (app.clone(), base.clone());
        let job = tokio::spawn(async move {
            let (html, full) = home_page::build(&app2, &b2).await;
            PAGES.lock().unwrap().insert(b2.clone(), (Instant::now(), html, full));
            BUSY.lock().unwrap().remove(&b2);
        });
        if cached.is_none() {
            let _ = job.await;
        }
    }
    // Someone else's visit is building the first copy: wait for it, never answer with an empty page.
    for _ in 0..150 {
        if PAGES.lock().unwrap().contains_key(&base) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let Some((html, full)) = PAGES.lock().unwrap().get(&base).map(|(_, h, f)| (h.clone(), *f)) else {
        return (StatusCode::SERVICE_UNAVAILABLE, [("retry-after", "3"), ("refresh", "3"), ("cache-control", "no-store")], "Starting up. This page reloads by itself.").into_response();
    };
    // A page with a card still missing is not worth keeping anywhere.
    ok(html, if full { "public, max-age=30" } else { "no-store" })
}

/// 2807 -> "2,807".
pub(crate) fn thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "2026-12-06T07:28:41.584Z" -> "6 Dec, 07:28 UTC"; anything else is returned unchanged.
fn nice_time(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.with_timezone(&chrono::Utc).format("%-d %b, %H:%M UTC").to_string()).unwrap_or_else(|_| iso.to_string())
}

/// What an investment becomes if a token's market cap grows from `cap` to each target: the plain multiple math, one line per target.
#[cfg(test)]
fn cap_scenario(cap: f64, invest: f64, targets: &[(f64, &str)]) -> String {
    let money = |x: f64| format!("${}", thousands(x.round().max(0.0) as u64));
    let mut lines = vec![format!("If the market cap grows from {} to:", money(cap))];
    for (t, label) in targets {
        let x = t / cap;
        lines.push(format!("{label}: {}x, so {} becomes {}", thousands(x.round() as u64), money(invest), money(invest * x)));
    }
    if let Some((t, _)) = targets.last() {
        let x = t / cap;
        lines.push(format!("At the top that is {} of profit on {}.", money(invest * x - invest), money(invest)));
    }
    lines.push("Plain math, not a prediction: it assumes your share of the supply stays the same.".to_string());
    lines.join("\n")
}

fn pct_plain(x: f64) -> String {
    crate::pools::num_text((x * 100.0).round() / 100.0)
}

async fn data(State(app): State<App>, h: HeaderMap) -> Response {
    let mut pg = Page::new("Datasets: Live Multi-Chain DeFi Data Catalog", "data", None);
    pg.tools.push("GET /api/v1");
    let base = crate::base_url(&h);
    let (claude, _, _) = install_links(&base);
    let cat = crate::rest_catalog(&base);
    let (pools, chains, protocols, rwa, markets, _) = coverage(&app).await;
    let route_of: HashMap<String, String> = cat["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| (s(r, "tool").to_string(), s(r, "path").to_string()))
        .collect();

    let colors = [
        ("wallets", "#D946EF"),
        ("pools", "#3B82F6"),
        ("yields", "#34D399"),
        ("borrowing", "#22D3EE"),
        ("tokens", "#8B8CF8"),
        ("protocols", "#F59E0B"),
        ("transactions", "#EF2B33"),
    ];
    let color_of = |id: &str| colors.iter().find(|(k, _)| *k == id).map(|(_, c)| *c).unwrap_or("#3B82F6");

    let nav_pills: String = DATASETS
        .iter()
        .map(|d| format!(r##"<a class="dt-pill" href="#{}">{}<span>{}</span></a>"##, d.id, esc(d.name), d.tools.len()))
        .collect();

    let mut body = format!(
        r#"<div class="dt-wrap">
<section class="dt-hero">
<h1>DeFi datasets</h1>
<p>Every dataset below is available over REST JSON and MCP, with tools covering pools, wallets, yields, borrowing, RWAs, and token checks.</p>
<div class="hm-ctas"><a class="btn go" href="/try">Try in playground</a><a class="btn" href="/account">Get API key</a><a class="btn" href="/pricing">Pricing</a><a class="btn" href="/api/v1">Raw JSON</a></div>
</section>
<section class="dt-stats" aria-label="Live dataset counts">
<div class="dt-stat"><b>{pools}</b><span>Liquidity pools</span></div>
<div class="dt-stat"><b>{chains}+</b><span>Chains indexed</span></div>
<div class="dt-stat"><b>{protocols}</b><span>Protocols</span></div>
<div class="dt-stat"><b>{rwa}</b><span>RWA tokens</span></div>
<div class="dt-stat"><b>{markets}</b><span>Yield &amp; borrow markets</span></div>
</section>
<nav class="dt-nav" aria-label="Jump to dataset">{nav_pills}</nav>
<div class="dt-list">"#
    );

    for d in DATASETS {
        let rows: String = d
            .tools
            .iter()
            .map(|t| {
                let route = match route_of.get(*t) {
                    Some(p) => format!(r#"<span class="dt-m get">REST</span><span class="mono" style="font-size:var(--t-foot)">{}</span>"#, esc(p)),
                    None => r#"<span class="dt-m mcp">MCP</span><span class="muted" style="font-size:var(--t-foot)">tools/call</span>"#.into(),
                };
                let pr = crate::x402::price(t);
                let price_str = if pr == 0.0 { "free".to_string() } else { format!("${pr:.2}") };
                let try_cell = if t.starts_with("build_") {
                    format!(r#"<a class="dt-try" href="/docs#tool-{t}">Docs &rarr;</a>"#)
                } else {
                    format!(r#"<a class="dt-try" href="/try?tool={t}">Try &rarr;</a>"#)
                };
                format!(
                    r#"<tr><td><a class="mono" style="font-weight:600" href="/docs#tool-{t}">{t}</a></td><td>{route}</td><td class="dt-price">{price_str}</td><td style="text-align:right">{try_cell}</td></tr>"#
                )
            })
            .collect();

        // Build runnable REST curl (substituting {path} params from sample_args) + MCP curl.
        let sample_map = serde_json::from_str::<Map<String, Value>>(d.sample_args).unwrap_or_default();
        let rest_sample = route_of.get(d.sample_tool).map(|raw_path| {
            let mut resolved = raw_path.clone();
            let mut qs: Vec<String> = Vec::new();
            for (k, v) in &sample_map {
                let val_s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                let ph = format!("{{{k}}}");
                if resolved.contains(&ph) {
                    resolved = resolved.replace(&ph, &urlenc(&val_s));
                } else {
                    qs.push(format!("{k}={}", urlenc(&val_s)));
                }
            }
            format!("curl -s '{base}{resolved}{}{}'", if qs.is_empty() { "" } else { "?" }, qs.join("&"))
        });
        let mcp_sample = format!(
            "curl -s '{base}' \\\n  -H 'content-type: application/json' \\\n  -d '{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"{}\",\"arguments\":{}}}}}'",
            d.sample_tool, d.sample_args
        );
        let snippets = match rest_sample {
            Some(r) => format!(
                r#"<div class="k">REST example ({})</div>{}<div class="k" style="margin-top:4px">Same call via MCP</div>{}"#,
                d.sample_tool,
                code(&format!("c-rest-{}", d.id), &r),
                code(&format!("c-mcp-{}", d.id), &mcp_sample)
            ),
            None => format!(r#"<div class="k">MCP example ({})</div>{}"#, d.sample_tool, code(&format!("c-mcp-{}", d.id), &mcp_sample)),
        };

        body.push_str(&format!(
            r#"<section id="{}" class="dt-card">
<div class="dt-head"><div class="dt-head-l">{}<h2>{}</h2><span class="pr-badge">{} tools</span></div><a class="btn" style="height:34px;font-size:var(--t-foot)" href="/try?tool={}&amp;args={}">Run example in playground &rarr;</a></div>
<div class="dt-grid">
<div class="dt-left"><p>{}</p><div class="scroll"><table class="dt-tbl"><thead><tr><th>Tool</th><th>Endpoint</th><th>Price</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></div>
<div class="dt-right">{snippets}</div>
</div>
</section>"#,
            d.id,
            chip(d.id, color_of(d.id)),
            esc(d.name),
            d.tools.len(),
            d.sample_tool,
            esc(&urlenc(d.sample_args)),
            esc(d.what),
        ));
    }

    body.push_str(&format!(
        r#"</div>
<section class="cta"><div style="width:48px;height:48px;border-radius:12px;background:var(--blue);color:var(--bg);font-family:var(--mono);font-weight:600;font-size:var(--t-head);display:grid;place-items:center;margin:0 auto 14px">BTB</div><h2>Query every chain from one endpoint.</h2><p style="color:var(--soft);max-width:520px;margin:0 auto 24px;font-size:var(--t-head)">Test any dataset live in the playground, create a free 120 req/min API key, or connect BTB straight to Claude.</p><div class="ais"><a class="btn go big" href="/try">Open playground</a><a class="btn big" href="/account">Get API key</a><a class="btn big" href="{}">Add to Claude</a></div></section>
</div>"#,
        esc(&claude)
    ));
    ok(pg.render(&body), "public, max-age=300")
}

fn urlenc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The playground: any read tool with JSON arguments, run on the live API. Build tools are left out here.
const TRY_JS: &str = r#"(()=>{
const catEl=document.getElementById('try-catalog');if(!catEl)return;
const CAT=JSON.parse(catEl.textContent);const BY=Object.fromEntries(CAT.tools.map(t=>[t.name,t]));
const $=id=>document.getElementById(id);
let cur=BY[CAT.initial]?CAT.initial:(CAT.tools[0]?.name||'top_pools');
let inputMode='form',outTab='json',snipLang='curl',lastRaw='';

const esc=s=>String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
const hiJson=str=>esc(str).replace(/("(?:\\u[a-fA-F0-9]{4}|\\[^u]|[^\\"])*"(\s*:)?|\b(?:true|false|null)\b|-?\d+(?:\.\d*)?(?:[eE][+\-]?\d+)?)/g,m=>{
  if(/^"/.test(m))return/:$/.test(m)?'<span class="jk">'+m+'</span>':'<span class="js">'+m+'</span>';
  if(/true|false|null/.test(m))return'<span class="jb">'+m+'</span>';
  return'<span class="jn">'+m+'</span>';
});

function renderList(q){
  const term=(q||'').trim().toLowerCase();
  const list=$('tr-list');list.innerHTML='';
  CAT.tools.filter(t=>!term||t.name.toLowerCase().includes(term)||t.description.toLowerCase().includes(term)).forEach(t=>{
    const b=document.createElement('button');b.type='button';b.className='tr-item'+(t.name===cur?' on':'');
    b.innerHTML='<span class="tn">'+esc(t.name)+'</span><span class="tp">'+(t.price>0?'$'+t.price.toFixed(2):'free')+'</span>';
    b.onclick=()=>selectTool(t.name,null,false);
    list.appendChild(b);
  });
}

function getArgs(){
  try{const v=JSON.parse($('tr-json').value.trim()||'{}');return(v&&typeof v==='object'&&!Array.isArray(v))?v:{}}catch(_){return null}
}

function renderForm(tool,vals){
  const box=$('tr-fields');box.innerHTML='';
  const props=(tool.schema&&tool.schema.properties)||{};
  const req=new Set((tool.schema&&tool.schema.required)||[]);
  const keys=Object.keys(props);
  if(!keys.length){box.innerHTML='<div class="muted" style="grid-column:1/-1;font-size:var(--t-sub)">This tool takes no arguments, click <b>Run tool</b> directly.</div>';return}
  keys.forEach(k=>{
    const p=props[k]||{};const f=document.createElement('div');f.className='tr-fld';
    const ty=Array.isArray(p.type)?p.type.join('|'):(p.type||'string');
    const lbl=document.createElement('label');
    lbl.innerHTML=esc(k)+(req.has(k)?'<em>*</em>':'')+'<span>'+esc(ty)+'</span>';
    f.appendChild(lbl);
    let inp;
    if(Array.isArray(p.enum)&&p.enum.length){
      inp=document.createElement('select');
      const blank=document.createElement('option');blank.value='';blank.textContent='(default)';inp.appendChild(blank);
      p.enum.forEach(opt=>{const o=document.createElement('option');o.value=String(opt);o.textContent=String(opt);inp.appendChild(o)});
      if(vals[k]!=null)inp.value=String(vals[k]);
    }else if(ty==='boolean'){
      inp=document.createElement('select');
      [['','(default)'],['true','true'],['false','false']].forEach(([v,t])=>{const o=document.createElement('option');o.value=v;o.textContent=t;inp.appendChild(o)});
      if(vals[k]!=null)inp.value=String(vals[k]);
    }else{
      inp=document.createElement('input');
      inp.type=(ty==='number'||ty==='integer')?'number':'text';
      if(ty==='number')inp.step='any';
      inp.placeholder=p.default!=null?String(p.default):(ty==='array'?'comma-separated or JSON array':'');
      if(vals[k]!=null)inp.value=(typeof vals[k]==='object')?JSON.stringify(vals[k]):String(vals[k]);
    }
    inp.dataset.key=k;inp.dataset.type=ty;
    const sync=()=>{
      const a=getArgs()||{};const raw=inp.value.trim();
      if(raw===''){delete a[k]}
      else if(ty==='boolean'){a[k]=(raw==='true')}
      else if(ty==='number'||ty==='integer'){const n=Number(raw);if(Number.isFinite(n))a[k]=n}
      else if(ty==='array'||ty==='object'){try{a[k]=JSON.parse(raw)}catch(_){a[k]=ty==='array'?raw.split(',').map(x=>x.trim()).filter(Boolean):raw}}
      else{a[k]=raw}
      $('tr-json').value=JSON.stringify(a,null,2);
      renderSnippets();
    };
    inp.addEventListener('input',sync);inp.addEventListener('change',sync);
    f.appendChild(inp);
    if(p.description){const sm=document.createElement('small');sm.textContent=p.description;f.appendChild(sm)}
    box.appendChild(f);
  });
}

function renderSnippets(){
  const raw=$('tr-json').value.trim()||'{}';
  let compact='{}';try{compact=JSON.stringify(JSON.parse(raw))}catch(_){compact=raw}
  const key=$('tr-key').value.trim();
  const base=CAT.base;
  let txt='';
  if(snipLang==='curl'){
    const kh=key?" \\\n  -H 'x-api-key: "+key+"'":"";
    txt="curl -s '"+base+"' \\\n  -H 'content-type: application/json'"+kh+" \\\n  -d '{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\""+cur+"\",\"arguments\":"+compact+"}}'";
  }else if(snipLang==='js'){
    const kh=key?",\n    'x-api-key': '"+key+"'":"";
    txt="const res = await fetch('"+base+"', {\n  method: 'POST',\n  headers: {\n    'content-type': 'application/json'"+kh+"\n  },\n  body: JSON.stringify({\n    jsonrpc: '2.0',\n    id: 1,\n    method: 'tools/call',\n    params: { name: '"+cur+"', arguments: "+raw+" }\n  })\n});\nconst rpc = await res.json();\nconst data = JSON.parse(rpc.result.content[0].text);\nconsole.log(data);";
  }else{
    const kh=key?", 'x-api-key': '"+key+"'":"";
    txt="import json, requests\n\nr = requests.post(\n    '"+base+"',\n    headers={'content-type': 'application/json'"+kh+"},\n    json={\n        'jsonrpc': '2.0',\n        'id': 1,\n        'method': 'tools/call',\n        'params': {'name': '"+cur+"', 'arguments': "+raw+"}\n    }\n).json()\ndata = json.loads(r['result']['content'][0]['text'])\nprint(data)";
  }
  $('tr-snip-code').textContent=txt;
}

function selectTool(name,overrideArgs,autoRun){
  const t=BY[name];if(!t)return;
  cur=name;
  $('tr-name').textContent=t.name;
  $('tr-desc').textContent=t.description;
  $('tr-price').textContent=t.price>0?('Free tier · $'+t.price.toFixed(2)+' overflow'):'Always free ($0.00)';
  $('tr-doclink').href='/docs#tool-'+encodeURIComponent(t.name);
  const initialStr=overrideArgs!=null?overrideArgs:t.example;
  let parsed={};try{parsed=JSON.parse(initialStr||'{}')}catch(_){parsed={}}
  $('tr-json').value=JSON.stringify(parsed,null,2);
  $('tr-schema-code').innerHTML=hiJson(JSON.stringify(t.schema||{},null,2));
  renderForm(t,parsed);
  renderSnippets();
  renderList($('tr-search').value);
  const sel=$('tr-select');if(sel)sel.value=cur;
  const u=new URL(location.href);u.searchParams.set('tool',cur);u.searchParams.delete('args');history.replaceState(null,'',u);
  if(autoRun)runTool();
}

async function runTool(){
  const args=getArgs();
  if(args===null){
    $('tr-status').className='tr-status err';$('tr-status').textContent='Invalid JSON';$('tr-status').hidden=false;
    $('tr-out').textContent='Arguments must be a valid JSON object (e.g. {"chain":"base"}).';$('tr-empty').hidden=true;$('tr-out').hidden=false;
    return;
  }
  const btn=$('tr-run');btn.disabled=true;btn.textContent='Running…';
  $('tr-status').hidden=true;$('tr-latency').textContent='';$('tr-size').textContent='';
  const t0=performance.now();
  try{
    const headers={'content-type':'application/json'};
    const key=$('tr-key').value.trim();if(key)headers['x-api-key']=key;
    const r=await fetch('/',{method:'POST',headers,body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:cur,arguments:args}})});
    const ms=Math.round(performance.now()-t0);
    const rpc=await r.json();
    let payload=rpc,isErr=!r.ok||!!rpc.error;
    if(rpc.result&&Array.isArray(rpc.result.content)&&rpc.result.content[0]&&typeof rpc.result.content[0].text==='string'){
      isErr=isErr||!!rpc.result.isError;
      try{payload=JSON.parse(rpc.result.content[0].text)}catch(_){payload=rpc.result.content[0].text}
    }else if(rpc.error){payload=rpc.error}
    lastRaw=typeof payload==='string'?payload:JSON.stringify(payload,null,2);
    $('tr-status').className='tr-status '+(isErr?'err':'ok');
    $('tr-status').textContent=isErr?'Error':'200 OK';
    $('tr-status').hidden=false;
    $('tr-latency').textContent=ms+' ms';
    $('tr-size').textContent=(new Blob([lastRaw]).size/1024).toFixed(1)+' KB';
    $('tr-empty').hidden=true;$('tr-out').hidden=false;
    $('tr-out').innerHTML=typeof payload==='string'?esc(lastRaw):hiJson(lastRaw);
    setOutTab('json');
  }catch(e){
    $('tr-status').className='tr-status err';$('tr-status').textContent='Network error';$('tr-status').hidden=false;
    lastRaw=String(e);$('tr-out').textContent=lastRaw;$('tr-empty').hidden=true;$('tr-out').hidden=false;
  }finally{
    btn.disabled=false;btn.textContent='Run';
  }
}

function setOutTab(k){
  outTab=k;
  document.querySelectorAll('[data-outtab]').forEach(b=>b.classList.toggle('on',b.dataset.outtab===k));
  document.querySelectorAll('[data-outpane]').forEach(p=>{p.hidden=p.dataset.outpane!==k});
}

$('tr-search').addEventListener('input',e=>renderList(e.target.value));
const trSel=$('tr-select');if(trSel)trSel.addEventListener('change',e=>selectTool(e.target.value,null,false));
$('tr-run').addEventListener('click',runTool);
$('tr-json').addEventListener('input',()=>{const a=getArgs();if(a)renderForm(BY[cur],a);renderSnippets()});
$('tr-json').addEventListener('keydown',e=>{if((e.metaKey||e.ctrlKey)&&e.key==='Enter'){e.preventDefault();runTool()}});
$('tr-key').addEventListener('input',renderSnippets);
$('tr-fmt').addEventListener('click',()=>{const a=getArgs();if(a)$('tr-json').value=JSON.stringify(a,null,2)});
$('tr-reset').addEventListener('click',()=>selectTool(cur,BY[cur].example,false));
$('tr-copy-out').addEventListener('click',function(){if(!lastRaw)return;navigator.clipboard.writeText(lastRaw);this.textContent='Copied';setTimeout(()=>this.textContent='Copy',1200)});
$('tr-copy-snip').addEventListener('click',function(){navigator.clipboard.writeText($('tr-snip-code').textContent);this.textContent='Copied';setTimeout(()=>this.textContent='Copy',1200)});
$('tr-share').addEventListener('click',function(){const u=new URL(location.href);u.searchParams.set('tool',cur);const a=getArgs();if(a&&Object.keys(a).length)u.searchParams.set('args',JSON.stringify(a));navigator.clipboard.writeText(u.toString());this.textContent='Copied';setTimeout(()=>this.textContent='Share',1200)});

document.querySelectorAll('[data-inmode]').forEach(b=>b.addEventListener('click',()=>{
  inputMode=b.dataset.inmode;
  document.querySelectorAll('[data-inmode]').forEach(x=>x.classList.toggle('on',x===b));
  $('tr-fields').hidden=inputMode!=='form';$('tr-jsonwrap').hidden=inputMode!=='json';
}));
document.querySelectorAll('[data-outtab]').forEach(b=>b.addEventListener('click',()=>setOutTab(b.dataset.outtab)));
document.querySelectorAll('[data-sniplang]').forEach(b=>b.addEventListener('click',()=>{
  snipLang=b.dataset.sniplang;
  document.querySelectorAll('[data-sniplang]').forEach(x=>x.classList.toggle('on',x===b));
  renderSnippets();
}));
document.querySelectorAll('[data-preset]').forEach(b=>b.addEventListener('click',()=>{
  selectTool(b.dataset.preset,b.dataset.pargs,true);
}));

selectTool(cur,CAT.initialArgs,CAT.autoRun);
})();"#;

fn try_example_args(tool: &str) -> &'static str {
    if let Some(d) = DATASETS.iter().find(|d| d.sample_tool == tool) {
        return d.sample_args;
    }
    match tool {
        "top_pools" => r#"{"chain":"base","sortBy":"fees","limit":5}"#,
        "compare_yield" => r#"{"token":"USDC","chain":"base","limit":5}"#,
        "borrow_options" => r#"{"collateral":"ETH","borrow":"USDC","limit":5}"#,
        "rwa_tokens" => r#"{"query":"NVDA","limit":6}"#,
        "wallet_overview" | "wallet_portfolio" | "wallet_positions" | "wallet_tokens" | "wallet_activity" => r#"{"wallet":"0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"}"#,
        "dex_summary" => r#"{"minTvlUsd":1000000}"#,
        "token_safety" => r#"{"chain":"base","address":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}"#,
        "token_price" => r#"{"chain":"base","address":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}"#,
        "loan_health" => r#"{"wallet":"0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"}"#,
        "lp_range_sim" => r#"{"chain":"base","pool":"0xb2cc224c1c9fee385f8ad6a55b4d94e92359dc59","amountUsd":10000,"rangePct":10}"#,
        _ => "{}",
    }
}

async fn try_it(State(_app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Interactive API & MCP Playground", "try", None);
    pg.noindex = true;
    let base = crate::base_url(&h);
    let mut list: Vec<Value> = tools::definitions()
        .into_iter()
        .filter(|t| !s(t, "name").starts_with("build_"))
        .collect();
    list.sort_by(|a, b| s(a, "name").cmp(s(b, "name")));

    let initial = qm
        .get("tool")
        .filter(|t| list.iter().any(|d| s(d, "name") == t.as_str()))
        .cloned()
        .unwrap_or_else(|| "top_pools".into());
    let initial_args = qm.get("args").cloned();
    let auto_run = qm.contains_key("args") || qm.contains_key("tool");

    let catalog_tools: Vec<Value> = list
        .iter()
        .map(|t| {
            let name = s(t, "name");
            json!({
                "name": name,
                "description": s(t, "description"),
                "price": crate::x402::price(name),
                "example": try_example_args(name),
                "schema": t["inputSchema"],
            })
        })
        .collect();
    let catalog = json!({
        "base": base,
        "initial": initial,
        "initialArgs": initial_args,
        "autoRun": auto_run,
        "tools": catalog_tools,
    })
    .to_string()
    .replace('<', "\\u003c");

    let presets: &[(&str, &str, &str)] = &[
        ("Top Base Pools", "top_pools", r#"{"chain":"base","sortBy":"fees","limit":5}"#),
        ("Best USDC Yields", "compare_yield", r#"{"token":"USDC","chain":"base","limit":5}"#),
        ("Cheapest ETH Borrow", "borrow_options", r#"{"collateral":"ETH","borrow":"USDC","limit":5}"#),
        ("Tokenized NVDA", "rwa_tokens", r#"{"query":"NVDA","limit":6}"#),
        ("Vitalik's Wallet", "wallet_overview", r#"{"wallet":"0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"}"#),
        ("DEX Fee Yield", "dex_summary", r#"{"minTvlUsd":1000000}"#),
        ("USDC Safety Check", "token_safety", r#"{"chain":"base","address":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}"#),
    ];
    let preset_html: String = presets
        .iter()
        .map(|(lbl, tool, pargs)| format!(r#"<button type="button" class="tr-preset" data-preset="{tool}" data-pargs="{}">{lbl}</button>"#, esc(pargs)))
        .collect();

    let select_opts: String = list
        .iter()
        .map(|d| {
            let n = d["name"].as_str().unwrap_or("");
            let p = crate::x402::price(n);
            let ptxt = if p > 0.0 { format!(" (${p:.2})") } else { " (free)".into() };
            format!(r#"<option value="{n}">{n}{ptxt}</option>"#)
        })
        .collect();

    pg.extra_js = Some(TRY_JS);
    let body = format!(
        r#"<div class="tr-wrap">
<section class="tr-top"><div><h1>Playground</h1><p>Test any of {} read tools and inspect the JSON response.</p></div><div class="row"><a class="btn" href="/docs">Docs</a><a class="btn go" href="/account">API key</a></div></section>
<div class="tr-presets">{preset_html}</div>
<div class="tr-mobpick"><select id="tr-select" aria-label="Select tool">{select_opts}</select></div>
<div class="tr-shell">
<aside class="tr-side"><input id="tr-search" class="tr-search" type="search" placeholder="Filter tools…" autocomplete="off"><div id="tr-list" class="tr-list"></div></aside>
<div class="tr-main">
<section class="tr-panel">
<div class="tr-phead"><div class="tr-title"><code id="tr-name" class="mono"></code><span id="tr-price" class="pr-badge"></span></div><a id="tr-doclink" class="muted" style="font-size:var(--t-foot)" href="/docs">Docs &rarr;</a></div>
<p id="tr-desc" class="tr-desc"></p>
<div class="tr-body">
<div class="tr-bar"><div class="hm-tabs"><button type="button" class="hm-tab on" data-inmode="form">Form</button><button type="button" class="hm-tab" data-inmode="json">JSON</button></div><div class="row"><button type="button" id="tr-reset" style="height:30px;font-size:var(--t-foot)">Reset</button><button type="button" id="tr-fmt" style="height:30px;font-size:var(--t-foot)">Format</button></div></div>
<div id="tr-fields" class="tr-fields"></div>
<div id="tr-jsonwrap" hidden><textarea id="tr-json" class="tr-jsonin" spellcheck="false" aria-label="Arguments JSON"></textarea></div>
<div class="tr-runrow"><button type="button" id="tr-run" class="btn go" style="min-width:120px">Run</button><input id="tr-key" class="tr-keyin" type="password" placeholder="Optional x-api-key" autocomplete="off"><button type="button" id="tr-share" style="height:38px;font-size:var(--t-foot)">Share</button></div>
</div>
</section>
<section class="tr-panel">
<div class="tr-phead"><div class="hm-tabs"><button type="button" class="hm-tab on" data-outtab="json">Response</button><button type="button" class="hm-tab" data-outtab="code">Code</button><button type="button" class="hm-tab" data-outtab="schema">Schema</button></div><div class="tr-meta"><span id="tr-status" class="tr-status" hidden></span><span id="tr-latency"></span><span id="tr-size"></span><button type="button" id="tr-copy-out" style="height:30px;font-size:var(--t-foot)">Copy</button></div></div>
<div data-outpane="json"><div id="tr-empty" class="tr-empty">Click <b>Run</b> or pick an example above.</div><pre id="tr-out" class="tr-out" hidden></pre></div>
<div data-outpane="code" hidden><div style="padding:12px 16px 0;display:flex;justify-content:space-between;align-items:center;gap:8px"><div class="hm-tabs"><button type="button" class="hm-tab on" data-sniplang="curl">cURL</button><button type="button" class="hm-tab" data-sniplang="js">JS</button><button type="button" class="hm-tab" data-sniplang="py">Python</button></div><button type="button" id="tr-copy-snip" style="height:30px;font-size:var(--t-foot)">Copy</button></div><pre id="tr-snip-code" class="tr-out" style="margin-top:10px"></pre></div>
<div data-outpane="schema" hidden><pre id="tr-schema-code" class="tr-out"></pre></div>
</section>
</div>
</div>
</div><script type="application/json" id="try-catalog">{catalog}</script>"#,
        list.len()
    );
    ok(pg.render(&body), "no-store")
}

async fn pricing(State(_app): State<App>, h: HeaderMap) -> Response {
    let pg = Page::new("Pricing", "pricing", None);
    let base = crate::base_url(&h);
    let (claude, _, _) = install_links(&base);

    // Group all live tools by their actual x402::price() so the table is never out of sync with the engine.
    let mut free_tools: Vec<String> = Vec::new();
    let mut p01: Vec<String> = Vec::new();
    let mut p02: Vec<String> = Vec::new();
    let mut p03: Vec<String> = Vec::new();
    let mut p05: Vec<String> = Vec::new();
    for def in crate::tools::legacy_definitions() {
        let Some(name) = def["name"].as_str() else { continue };
        let cents = (crate::x402::price(name) * 100.0).round() as u64;
        match cents {
            _ if crate::x402::price(name) > 0.0 && cents == 0 => p01.push(name.to_string()),
            0 => free_tools.push(name.to_string()),
            1 => p01.push(name.to_string()),
            2 => p02.push(name.to_string()),
            3 => p03.push(name.to_string()),
            _ => p05.push(name.to_string()),
        }
    }
    for list in [&mut free_tools, &mut p01, &mut p02, &mut p03, &mut p05] {
        list.sort();
    }
    let render_tools = |list: &[String], cap: usize| -> String {
        let mut s: String = list
            .iter()
            .take(cap)
            .map(|t| format!(r#"<a class="pr-tool" href="/try?tool={t}">{t}</a>"#))
            .collect();
        if list.len() > cap {
            s.push_str(&format!(r#"<a class="pr-tool" href="/api/v1/pricing">+{} more</a>"#, list.len() - cap));
        }
        s
    };

    let mut body = String::from(r#"<div class="pr-wrap">"#);

    // 1. Hero
    body.push_str(
        r#"<section class="pr-hero">
<h1>Pricing</h1>
<p>Start free. Pay only when you need more.</p>
</section>"#,
    );

    // 2. Three plans: the price is what people look for, so it leads; each one says what it adds to the one before.
    body.push_str(&format!(
        r#"<section class="pr-grid">
<div class="pr-card"><h2>Free</h2><div class="pr-price"><b>$0</b><span>forever</span></div>
<p class="pr-desc">For your AI assistant, a side project or a first try.</p>
<ul class="pr-list"><li>20 calls a minute with no signup</li><li>120 calls a minute with a free key</li><li>Every tool, every chain</li><li>Building transactions is always free</li></ul>
<div class="pr-act"><a class="btn" href="/account">Get a free key</a></div></div>
<div class="pr-card hot"><h2>Pay as you go</h2><div class="pr-price"><b>$0.01</b><span>to $0.05 a call</span></div>
<p class="pr-desc">For apps and agents in production. No monthly fee.</p>
<ul class="pr-list"><li><b>Everything in Free, plus:</b></li><li>No limit per minute</li><li>Pay in USDC from a balance, or per call with x402</li><li>Failed calls are never charged</li></ul>
<div class="pr-act"><a class="btn go" href="/account">Start with USDC</a></div></div>
<div class="pr-card"><h2>Enterprise</h2><div class="pr-price"><b>Custom</b></div>
<p class="pr-desc">For wallets, funds and platforms with many users.</p>
<ul class="pr-list"><li><b>Everything in Pay as you go, plus:</b></li><li>Your users' wallets refreshed every 5 minutes</li><li>Webhooks for balances, loans and ranges</li><li>Private MCP gateway and your own limits</li></ul>
<div class="pr-act">{}</div></div>
</section>"#,
        contact_link("Contact us").replace("btn go", "btn")
    ));

    // 3. Economics: DIY Web3 Stack vs BTB Finance
    body.push_str(
        r#"<section><div class="hm-head"><h2>Running your own stack vs. BTB</h2><p>What it costs to maintain RPCs, indexers, and wallet APIs yourself compared to calling BTB.</p></div>
<div class="pr-econ">
<div class="pr-ecard"><h3><span>Building it yourself</span><span class="pr-badge">$900 to $2,700+/mo</span></h3>
<div class="pr-erow"><span>Archive &amp; multi-chain RPCs (50+ chains + Solana)</span><b>$300 to $1,200/mo</b></div>
<div class="pr-erow"><span>Wallet &amp; DeFi position tracking APIs</span><b>$200 to $700/mo</b></div>
<div class="pr-erow"><span>Indexers, price feeds &amp; CPU/GPU compute workers</span><b>$400 to $800+/mo</b></div>
<div class="pr-erow"><span>Engineering time maintaining ABIs &amp; broken nodes</span><b>Weeks / quarter</b></div>
</div>
<div class="pr-ecard btb"><h3><span>Using BTB Finance</span><span class="pr-badge" style="color:var(--green);border-color:color-mix(in srgb,var(--green) 40%,transparent)">$0 fixed / mo</span></h3>
<div class="pr-erow"><span>50+ EVM chains &amp; Solana RPC pooling &amp; caching</span><b>Included</b></div>
<div class="pr-erow"><span>Multi-chain wallets, V3/V4 LPs &amp; loan health</span><b>Included</b></div>
<div class="pr-erow"><span>LP range sims, risk grades &amp; wash-filtered APRs</span><b>Included</b></div>
<div class="pr-erow"><span>Free 120 req/min key + $0.01 to $0.05 overflow calls</span><b>Pay only usage</b></div>
</div>
</div></section>"#,
    );

    // 4. Live Per-Tool Pricing Schedule (auto-generated from x402::price)
    body.push_str(&format!(
        r#"<section id="rates"><div class="hm-head"><h2>Per-call rates</h2><p>Free tier calls cost $0 up to your rate limit. Past the limit, each call is billed at the rate below. JSON feed: <a class="mono" href="/api/v1/pricing">/api/v1/pricing</a>.</p></div>
<div class="pr-bands">
<div class="pr-band"><div class="pr-bandhead"><b>$0.00</b><span>Free</span></div><p>Unsigned transaction builders &amp; sign status checks are always free.</p><div class="pr-tools">{}</div></div>
<div class="pr-band"><div class="pr-bandhead"><b>$0.01</b><span>Standard</span></div><p>Pool lists, DEX summaries, market snapshots. A single token price is only $0.002.</p><div class="pr-tools">{}</div></div>
<div class="pr-band"><div class="pr-bandhead"><b>$0.02</b><span>Analytics</span></div><p>RWA registries, Pendle/Merkl yields, loan health &amp; pool comparisons.</p><div class="pr-tools">{}</div></div>
<div class="pr-band"><div class="pr-bandhead"><b>$0.03</b><span>Deep Sim</span></div><p>LP range backtests, calldata decoding, token safety &amp; position scans.</p><div class="pr-tools">{}</div></div>
<div class="pr-band"><div class="pr-bandhead"><b>$0.05</b><span>Full Scan</span></div><p>Complete multi-chain wallet portfolios &amp; cross-chain borrow routing.</p><div class="pr-tools">{}</div></div>
</div></section>"#,
        render_tools(&free_tools, 10),
        render_tools(&p01, 10),
        render_tools(&p02, 10),
        render_tools(&p03, 10),
        render_tools(&p05, 10),
    ));

    // 5. Two Payment Rails: API Key vs x402 v2
    body.push_str(&format!(
        r#"<section id="start"><div class="hm-head"><h2>Two ways to pay</h2><p>Use a prepaid API key or pay per request in USDC with x402. No monthly subscription.</p></div>
<div class="hm-conn-grid">
<div class="hm-lcard"><h3>1. Prepaid API key (best for apps)</h3><p style="color:var(--soft);margin:0;font-size:var(--t-head)">Connect your wallet at <a href="/account">/account</a>, click <b>Make my API key</b>, and top up any amount in USDC. Free up to 120 req/min; overflow deducts automatically from your balance.</p>
{}
<div class="hm-ctas" style="margin-top:auto"><a class="btn go" href="/account">Create key &amp; top up</a><a class="btn" href="/docs">Auth docs</a></div></div>
<div class="hm-lcard"><h3>2. x402 v2 pay-per-call (best for agents)</h3><p style="color:var(--soft);margin:0;font-size:var(--t-head)">No account or API key required. When a request hits HTTP <span class="mono">402</span>, read the <span class="mono">PAYMENT-REQUIRED</span> header, sign a gasless USDC authorization, and retry with <span class="mono">PAYMENT-SIGNATURE</span>.</p>
<div class="pr-chains"><span class="pr-chain">USDC · Base</span><span class="pr-chain">USDC · Polygon</span><span class="pr-chain">USDC · Arbitrum</span><span class="pr-chain">USDC · Solana</span></div>
{}
<div class="hm-ctas" style="margin-top:auto"><a class="btn" href="/api/v1/pricing">Inspect x402 schema</a><a class="btn" href="/docs">Integration guide</a></div></div>
</div></section>"#,
        code("c-p1", &format!("# Free anonymous call (20 req/min)\ncurl -s '{base}/api/v1/pools?chain=base&limit=3'\n\n# With your wallet API key (120 req/min free + prepaid overflow)\ncurl -s '{base}/api/v1/pools?chain=base' \\\n  -H 'x-api-key: YOUR_API_KEY'")),
        code("c-p2", &format!("# Discover accepted chains, USDC contracts & exact tool prices\ncurl -s '{base}/api/v1/pricing'\n\n# Repeat a 402 call with signed payment. Failed tools are never settled\ncurl -s '{base}/api/v1/wallet/0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045' \\\n  -H 'PAYMENT-SIGNATURE: <base64-x402-payload>'")),
    ));

    // 6. Billing FAQ
    body.push_str(
        r#"<section><div class="hm-head"><h2>Good to know</h2></div>
<div class="hm-faqgrid">
<div class="hm-faqcard"><h3>Am I ever charged if a tool call fails?</h3><p>No. For both prepaid API keys and x402 payments, settlement only occurs after the tool returns a valid response. Errors and upstream timeouts are never billed.</p></div>
<div class="hm-faqcard"><h3>Does the payer need gas for x402 USDC calls?</h3><p>No. You only sign an off-chain authorization; the facilitator verifies and settles the USDC transfer on Base, Polygon, Arbitrum, or Solana without requiring native gas.</p></div>
<div class="hm-faqcard"><h3>What data do you store about my users?</h3><p>Only public blockchain addresses passed in queries, never names, emails, or passwords. Every wallet response includes the exact timestamp it was read.</p></div>
<div class="hm-faqcard"><h3>Do transaction tools take custody of funds?</h3><p>Never. All <span class="mono">build_*</span> tools are free ($0.00) and return unsigned transactions + dry-run previews. Users always review and sign in their own wallet.</p></div>
</div></section>"#,
    );

    // 7. Signature 3D Closing Banner
    body.push_str(&format!(
        r#"<section class="cta"><div style="width:48px;height:48px;border-radius:12px;background:var(--blue);color:var(--bg);font-family:var(--mono);font-weight:600;font-size:var(--t-head);display:grid;place-items:center;margin:0 auto 14px">BTB</div><h2>Start free. Scale on demand.</h2><p style="color:var(--soft);max-width:520px;margin:0 auto 24px;font-size:var(--t-head)">Generate an API key with your wallet in 10 seconds, or plug BTB straight into Claude with zero setup.</p><div class="ais"><a class="btn go big" href="/account">Create free API key</a><a class="btn big" href="{}">Add to Claude</a><a class="btn big" href="/try">Try playground</a></div></section>"#,
        esc(&claude)
    ));

    body.push_str("</div>");
    ok(pg.render(&body), "public, max-age=300")
}

async fn status(State(app): State<App>) -> Response {
    let mut pg = Page::new("Status", "status", None);
    pg.noindex = true;
    pg.refresh = Some(60);
    let snap = crate::snapshot_now(&app).await;
    let updated = snap.as_ref().and_then(|s| s.updated_at).and_then(|t| chrono::DateTime::from_timestamp_millis(t as i64));
    let age = updated.map(|u| (chrono::Utc::now() - u).num_minutes());
    let rwa = api(&app, "rwa_tokens", args(&[("limit", json!(1))])).await.ok();
    let st = crate::stats::report();
    let (pools, chains, protocols, rwa_n, markets, ntools) = coverage(&app).await;
    let row = |name: &str, state: &str, detail: String, good: bool| format!(r#"<tr><td>{}</td><td class="{}">{}</td><td class="muted">{}</td></tr>"#, esc(name), if good { "ok" } else { "warn" }, esc(state), esc(&detail));
    let mut body = String::from(r#"<section class="bar"><h1 class="sr">Status</h1></section><div class="scroll"><table><thead><tr><th>Data</th><th>State</th><th>Detail</th></tr></thead><tbody>"#);
    body.push_str(&row("Pools", if age.is_some_and(|a| a < 30) { "fresh" } else { "stale" }, format!("{pools} pools on {chains} chains, updated {} min ago", age.map(|a| a.to_string()).unwrap_or_else(|| "?".into())), age.is_some_and(|a| a < 30)));
    body.push_str(&row("Yield markets", if markets > 0 { "live" } else { "loading" }, format!("{markets} lending, vault and staking markets"), markets > 0));
    body.push_str(&row("Real world assets", if rwa_n > 0 { "live" } else { "loading" }, format!("{rwa_n} tokens, built {}", rwa.as_ref().and_then(|r| r["updatedAt"].as_str()).unwrap_or("?")), rwa_n > 0));
    body.push_str(&row("Protocol registry", "live", format!("{protocols} protocols"), true));
    body.push_str(&row("Wallets", "live", "read in full at most hourly per wallet, kept warm for wallets asked about in the last week".into(), true));
    body.push_str(&row("Tools", "live", format!("{ntools} tools over REST and MCP"), true));
    body.push_str("</tbody></table></div>");
    let durable = if st["durable"].as_bool() == Some(true) { "Postgres (persistent)" } else { "In-memory" };
    body.push_str(&format!(
        r#"<div class="strip"><div><div class="k">API and MCP calls (30 days / today)</div><div class="v">{} / {}</div></div><div><div class="k">Site calls (30 days)</div><div class="v">{}</div></div><div><div class="k">Paid calls (30 days)</div><div class="v">{} (${})</div></div><div><div class="k">Unique callers (24h / all)</div><div class="v">{} / {}</div></div><div><div class="k">Keyed callers</div><div class="v">{}</div></div><div><div class="k">Analytics store</div><div class="v" style="font-size:var(--t-head)">{}</div></div></div>"#,
        st["api"]["calls"], st["api"]["callsToday"], st["webApp"]["calls"], st["paid"]["last30d"]["calls"], st["paid"]["last30d"]["usd"], st["uniqueCallers"]["last24h"], st["uniqueCallers"]["allTime"], st["uniqueCallers"]["keyed"], durable
    ));
    body.push_str(r#"<section class="panel"><div class="ph"><h2>API &amp; MCP callers</h2><a href="/api/v1/stats" style="font-size:var(--t-foot)">Full JSON</a></div><div class="scroll"><table><thead><tr><th>Caller</th><th>Type</th><th>Origin / User-Agent</th><th>Last tool</th><th class="n">Calls</th><th class="n">Errors</th></tr></thead><tbody>"#);
    let callers = st["topCallers"].as_array().cloned().unwrap_or_default();
    if callers.is_empty() {
        body.push_str(r#"<tr><td colspan="6" class="muted">No external API or MCP callers recorded yet.</td></tr>"#);
    } else {
        for c in callers.iter().take(25) {
            let src = if !s(c, "origin").is_empty() { s(c, "origin") } else { s(c, "userAgent") };
            body.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td class="mono">{}</td><td class="muted" style="max-width:260px;overflow:hidden;text-overflow:ellipsis">{}</td><td class="mono">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
                esc(s(c, "label")), esc(s(c, "kind")), esc(src), esc(s(c, "lastTool")), c["calls"], c["errors"]
            ));
        }
    }
    body.push_str("</tbody></table></div></section>");
    body.push_str(r#"<section class="panel"><div class="ph"><h2>AI visibility (crawlers &amp; referrals)</h2><a href="/report" style="font-size:var(--t-foot)">Live report &rarr;</a></div><div class="scroll"><table><thead><tr><th>Source</th><th>Type</th><th class="n">Hits / Visits</th></tr></thead><tbody>"#);
    let crawlers = st["aiVisibility"]["crawlers"].as_array().cloned().unwrap_or_default();
    let referrals = st["aiVisibility"]["referrals"].as_array().cloned().unwrap_or_default();
    if crawlers.is_empty() && referrals.is_empty() {
        body.push_str(r#"<tr><td colspan="3" class="muted">No AI crawler hits or AI assistant referrals recorded since boot yet.</td></tr>"#);
    } else {
        for c in &crawlers {
            body.push_str(&format!(r#"<tr><td><b>{}</b></td><td class="mono">crawler</td><td class="n">{}</td></tr>"#, esc(s(c, "bot")), c["hits"]));
        }
        for r in &referrals {
            body.push_str(&format!(r#"<tr><td><b>{}</b></td><td class="mono">referral</td><td class="n">{}</td></tr>"#, esc(s(r, "source")), r["visits"]));
        }
    }
    body.push_str("</tbody></table></div></section>");
    body.push_str(r#"<section class="panel"><div class="ph"><h2>Daily traffic (last 14 days)</h2></div><div class="scroll"><table><thead><tr><th>Day (UTC)</th><th class="n">Calls</th><th class="n">Errors</th><th class="n">Average ms</th></tr></thead><tbody>"#);
    for d in st["daily"].as_array().into_iter().flatten().take(14) {
        body.push_str(&format!(r#"<tr><td class="mono">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#, esc(s(d, "day")), d["calls"], d["errors"], d["avgMs"]));
    }
    body.push_str("</tbody></table></div></section>");
    body.push_str(r#"<section class="panel"><div class="ph"><h2>Most used tools (30 days)</h2><a href="/api/v1/stats" style="font-size:var(--t-foot)">JSON</a></div><div class="scroll"><table><thead><tr><th>Tool</th><th class="n">Calls</th><th class="n">Errors</th><th class="n">Average ms</th></tr></thead><tbody>"#);
    for t in st["tools"].as_array().into_iter().flatten().take(15) {
        body.push_str(&format!(r#"<tr><td class="mono">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#, esc(s(t, "name")), t["calls"], t["errors"], t["avgMs"]));
    }
    body.push_str("</tbody></table></div></section>");
    ok(pg.render(&body), "no-store")
}

// ---- account: sign in with a wallet, key, balance, top-up, usage ----

const ACCOUNT_JS: &str = r#"(()=>{const $=id=>document.getElementById(id);
const say=(t,kind)=>{const el=$('msg');if(!el)return;if(t&&window.toast)window.toast(t,kind);if(!t||kind==='ok'){el.hidden=true;return}el.hidden=false;el.className='ac-toast'+(kind?' '+kind:'');el.textContent=t};
const api=async(p,o)=>{const r=await fetch(p,Object.assign({credentials:'same-origin',headers:{'content-type':'application/json'}},o||{}));const j=await r.json().catch(()=>({}));if(!r.ok)throw new Error(j.error||('HTTP '+r.status));return j};
const usd=x=>'$'+Number(x||0).toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:4});
const chainName=id=>({1:'Ethereum',8453:'Base',137:'Polygon',42161:'Arbitrum',10:'Optimism'}[Number(id)]||('Chain '+id));
const eth=window.ethereum;
async function signIn(){if(!eth){say('No wallet detected in this browser. Open this page in your wallet app or install a browser wallet extension.','err');return}
try{const[a]=await eth.request({method:'eth_requestAccounts'});const {message}=await api('/api/v1/auth/message?wallet='+a);
say('Sign the free verification message in your wallet (no gas, not a transaction).');
const sig=await eth.request({method:'personal_sign',params:[message,a]});await api('/api/v1/auth/verify',{method:'POST',body:JSON.stringify({wallet:a,signature:sig})});location.reload()}catch(e){say(e.code===4001?'Sign-in cancelled in your wallet.':'Could not sign in: '+e.message,'err')}}
async function load(){let d;try{d=await api('/api/v1/account')}catch(_){$('out').hidden=false;$('in').hidden=true;say('');return}
$('in').hidden=false;$('out').hidden=true;say('');
const a=d.account;$('wallet').textContent=a.wallet;$('bal').textContent=usd(a.balanceUsd);
$('calls').textContent=Number(d.last24h.calls||0).toLocaleString('en-US');$('spent').textContent=usd(d.last24h.spentUsd);
const ks=d.keys||[];
$('keys-list').innerHTML=ks.length?ks.map(k=>'<tr><td><b>'+k.name.replace(/</g,'&lt;')+'</b></td><td class="mono muted">'+k.prefix+'••••</td><td class="muted">'+new Date((k.created||0)*1000).toLocaleDateString()+'</td><td class="n"><button type="button" data-revkey="'+k.id+'" style="height:26px;padding:0 10px;font-size:var(--t-foot)">Revoke</button></td></tr>').join(''):'<tr><td colspan="4" class="muted">No API keys yet. Create one above. You can have up to 20 named keys.</td></tr>';
$('use').innerHTML=d.usage.length?d.usage.map(u=>'<tr><td><a class="mono" style="font-weight:600" href="/try?tool='+encodeURIComponent(u.tool)+'">'+u.tool+'</a></td><td class="n"><span class="ac-cost '+(u.costUsd?'paid':'free')+'">'+(u.costUsd?usd(u.costUsd):'free')+'</span></td><td class="n muted">'+new Date(u.at*1000).toLocaleString()+'</td></tr>').join(''):'<tr><td colspan="3" class="muted">No API calls recorded yet. Try one in the playground.</td></tr>';
const by={};d.usage.forEach(u=>{if(!by[u.tool])by[u.tool]={n:0,c:0};by[u.tool].n++;by[u.tool].c+=Number(u.costUsd||0)});
const br=Object.entries(by).sort((x,y)=>y[1].n-x[1].n);
$('bytool').innerHTML=br.length?br.map(([k,v])=>'<tr><td class="mono">'+k+'</td><td class="n">'+v.n+'</td><td class="n">'+usd(v.c)+'</td></tr>').join(''):'<tr><td colspan="3" class="muted">No tool usage yet.</td></tr>';
window.__USAGE=d.usage;
$('tops').innerHTML=d.topups.length?d.topups.map(t=>'<tr><td class="n" style="color:var(--green);font-weight:600">'+usd(t.usd)+'</td><td>'+chainName(t.chainId)+'</td><td class="mono">'+t.tx.slice(0,14)+'…</td><td class="n muted">'+new Date(t.at*1000).toLocaleString()+'</td></tr>').join(''):'<tr><td colspan="4" class="muted">No USDC top-ups yet.</td></tr>';
const c=$('chain');c.innerHTML=d.topup.chains.map(x=>'<option value="'+x.chainId+'" data-usdc="'+x.usdc+'">USDC on '+x.chain+'</option>').join('');
$('payto').textContent=d.topup.payTo;window.PAYTO=d.topup.payTo;
if(!d.topup.open){$('topform').hidden=true;$('topclosed').hidden=false}
try{$('heard').hidden=!!localStorage.getItem('btb-heard')}catch(_){}
loadAlerts(a.wallet)}
document.addEventListener('click',async e=>{const b=e.target.closest&&e.target.closest('[data-heard]');if(!b)return;$('heard').hidden=true;try{localStorage.setItem('btb-heard','1')}catch(_){}
if(b.dataset.heard)try{await api('/api/v1/account/heard',{method:'POST',body:JSON.stringify({from:b.dataset.heard})});say('Thank you.','ok')}catch(_){}});
async function loadAlerts(w){try{const r=await api('/api/v1/alerts?wallet='+encodeURIComponent(w));const rows=r.alerts||[];
$('alerts-list').innerHTML=rows.length?rows.map(x=>'<tr><td class="mono">'+x.kind+'</td><td>'+(x.token||x.pool||(x.token_id?'LP #'+x.token_id:'All LPs'))+(x.threshold!=null?' ('+x.threshold+')':'')+'</td><td class="muted">'+(x.last_message||(x.positions&&x.positions.length===1?x.positions[0].state:'Watching'))+'</td><td class="n"><button type="button" data-delal="'+x.id+'" style="height:28px;font-size:var(--t-foot)">Delete</button></td></tr>').join(''):'<tr><td colspan="4" class="muted">No alerts yet. Add a price, APR, or LP out-of-range alert above.</td></tr>'}catch(_){}}
async function addAlert(){const w=$('wallet').textContent.trim(),kind=$('al-kind').value,target=$('al-target').value.trim(),thresh=$('al-thresh').value.trim(),hook=$('al-hook').value.trim();
const body={kind,wallet:w};if(kind==='price_above'||kind==='price_below'){body.token=target;body.chain='base';body.threshold=Number(thresh)}else if(kind==='pool_apr_below'||kind==='pool_apr_above'){body.pool=target;body.threshold=Number(thresh)}else{if(target)body.tokenId=target;if(thresh&&kind!=='lp_back_in_range')body.warnWithinPct=Number(thresh)}if(hook)body.webhookUrl=hook;
try{const r=await api('/api/v1/alerts',{method:'POST',body:JSON.stringify(body)});try{const k=JSON.parse(localStorage.getItem('btb-alert-keys')||'{}');k[r.alert.id]=r.manageKey;localStorage.setItem('btb-alert-keys',JSON.stringify(k))}catch(_){}$('al-target').value='';$('al-thresh').value='';say(r.summary||'Alert created. Checked every 5 minutes.','ok');loadAlerts(w)}catch(e){say(e.message,'err')}}
function exportCsv(){const u=window.__USAGE||[];if(!u.length){say('No usage rows to export.');return}const csv='tool,cost_usd,timestamp\n'+u.map(x=>x.tool+','+(x.costUsd||0)+','+new Date(x.at*1000).toISOString()).join('\n');const b=new Blob([csv],{type:'text/csv'});const a=document.createElement('a');a.href=URL.createObjectURL(b);a.download='btb-api-usage.csv';a.click()}
async function newKey(){const nm=($('keyname')&&$('keyname').value||'').trim();try{const r=await api('/api/v1/account/key',{method:'POST',body:JSON.stringify({name:nm})});if($('keyname'))$('keyname').value='';$('newkey').hidden=false;$('fullkey').textContent=r.key;
const o=location.origin,k=r.key,b64=x=>btoa(JSON.stringify(x)),enc=encodeURIComponent;
$('addc').href='https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=BTB%20Finance&connectorUrl='+enc(o+'/?key='+k);
$('addg').href='cursor://anysphere.cursor-deeplink/mcp/install?name=btb-finance&config='+enc(b64({url:o,headers:{'x-api-key':k}}));
$('addv').href='vscode:mcp/install?'+enc(JSON.stringify({name:'btb-finance',type:'http',url:o,headers:{'x-api-key':k}}));
$('keyurl').textContent=o+'/?key='+k;
const ck=$('ac-curl');if(ck)ck.textContent="curl -s '"+o+"/api/v1/pools?chain=base' -H 'x-api-key: "+k+"'";
say('API key "'+r.name+'" created. Copy it now, your other keys keep working.','ok');load()}catch(e){say(e.message,'err')}}
async function topUp(){const amt=parseFloat($('amt').value);if(!(amt>0)){say('Enter a positive USDC amount.','err');return}if(!eth){say('No wallet detected in this browser.','err');return}
const o=$('chain').selectedOptions[0],cid=Number(o.value),usdc=o.dataset.usdc;
try{const[a]=await eth.request({method:'eth_requestAccounts'});const hex='0x'+cid.toString(16);if((await eth.request({method:'eth_chainId'}))!==hex){say('Switching network in your wallet…');await eth.request({method:'wallet_switchEthereumChain',params:[{chainId:hex}]})}
const raw=BigInt(Math.round(amt*1e6));const data='0xa9059cbb'+window.PAYTO.slice(2).toLowerCase().padStart(64,'0')+raw.toString(16).padStart(64,'0');
say('Confirm the '+amt+' USDC transfer in your wallet.');const tx=await eth.request({method:'eth_sendTransaction',params:[{from:a,to:usdc,data}]});
say('Transaction sent ('+tx.slice(0,12)+'…). Waiting for confirmation…');for(let i=0;i<90;i++){try{const r=await api('/api/v1/account/topup',{method:'POST',body:JSON.stringify({chainId:cid,tx})});say('Credited '+usd(r.creditedUsd)+' to your balance!','ok');load();return}catch(e){if(!/confirmed yet/.test(e.message)){say(e.message+' (tx: '+tx+')','err');return}}await new Promise(r=>setTimeout(r,3000))}
say('Still confirming on chain. Paste this transaction hash below in a moment to credit it: '+tx)}catch(e){say(e.code===4001?'Top-up cancelled in your wallet.':e.message,'err')}}
async function claimTx(){const tx=$('txh').value.trim();if(!tx){say('Paste a 0x transaction hash first.','err');return}try{const r=await api('/api/v1/account/topup',{method:'POST',body:JSON.stringify({chainId:Number($('chain').value),tx})});say('Credited '+usd(r.creditedUsd)+' to your balance!','ok');$('txh').value='';load()}catch(e){say(e.message,'err')}}
$('signin').onclick=signIn;$('mk').onclick=newKey;$('top').onclick=topUp;$('claim').onclick=claimTx;
if($('al-add'))$('al-add').onclick=addAlert;if($('expcsv'))$('expcsv').onclick=exportCsv;
document.addEventListener('click',async e=>{
 const rk=e.target.closest&&e.target.closest('[data-revkey]');if(rk){if(!confirm('Revoke this API key? Apps using it will stop working.'))return;try{await api('/api/v1/account/key/'+encodeURIComponent(rk.dataset.revkey),{method:'DELETE'});say('API key revoked.','ok');load()}catch(err){say(err.message,'err')}return}
 const b=e.target.closest&&e.target.closest('[data-delal]');if(!b)return;let k='';try{k=JSON.parse(localStorage.getItem('btb-alert-keys')||'{}')[b.dataset.delal]||''}catch(_){}if(!k){say('This alert was made in another place. Delete it with the manageKey you got there.','err');return}try{await api('/api/v1/alerts/'+encodeURIComponent(b.dataset.delal),{method:'DELETE',headers:{'x-alert-key':k}});loadAlerts($('wallet').textContent.trim())}catch(err){say(err.message,'err')}});
$('copywal').onclick=function(){navigator.clipboard.writeText($('wallet').textContent);this.textContent='Copied';setTimeout(()=>this.textContent='Copy',1200)};
document.querySelectorAll('[data-amt]').forEach(b=>b.addEventListener('click',()=>{$('amt').value=b.dataset.amt}));
$('logout').onclick=async()=>{await api('/api/v1/auth/logout',{method:'POST'});location.reload()};load()})();"#;

async fn account(h: HeaderMap) -> Response {
    let mut pg = Page::new("Account and API keys", "account", None);
    pg.noindex = true;
    pg.extra_js = Some(ACCOUNT_JS);
    let heard: String = crate::stats::HEARD.iter().map(|x| format!(r#"<button type="button" class="ac-amtbtn" data-heard="{x}">{x}</button>"#)).collect();
    let base = crate::base_url(&h);
    let body = format!(
        r#"<div class="ac-wrap">
<div id="msg" class="ac-toast" hidden></div>

<div id="out" hidden>
<section class="ac-gate">
<div class="ac-gcard hero-in">
<h1>Account &amp; API keys</h1>
<p>Sign in with <b>Google</b> (no crypto wallet needed) or your EVM wallet to create a free API key (120 calls/min), view usage, set alerts, and top up USDC for overflow.</p>
<div class="hm-ctas" style="margin-top:6px"><a class="btn go big" href="/api/v1/auth/google">Sign in with Google</a><button id="signin" class="btn big">Connect wallet</button></div>
<div class="ac-trust"><span>1-click Google or 0-gas wallet</span><span>Shared <code>pl_live_</code> keys also work</span><span>120 free calls/min</span></div>
</div>
<div class="ac-gcard">
<div style="display:flex;align-items:center;gap:14px"><img src="/home-btb-3d.webp" width="68" height="68" alt="BTB Finance" loading="lazy" style="border-radius:50%;object-fit:cover;border:1px solid rgba(255,255,255,.1)"><div><div class="k">What you unlock</div><h2 style="font-size:var(--t-title3);margin:2px 0 0">One key for AI &amp; production apps</h2></div></div>
<div class="ac-perks">
<div class="ac-perk"><b>120 free requests / minute</b><span>6x higher free limit than anonymous IP calls across all read endpoints.</span></div>
<div class="ac-perk"><b>Prepaid USDC overflow (1 USDC = $1)</b><span>Top up any amount to remove per-minute caps; failed calls are never billed.</span></div>
<div class="ac-perk"><b>1-click authenticated AI connectors</b><span>Auto-generated private MCP links for Claude, Cursor, and VS Code.</span></div>
<div class="ac-perk"><b>Live 24h call &amp; spend ledger</b><span>Inspect every tool call, cost, and USDC top-up in real time.</span></div>
</div>
</div>
</section>
</div>

<div id="in" hidden>
<div class="ac-head">
<div><h1>Account</h1></div>
<div style="display:flex;flex-wrap:wrap;gap:10px;align-items:center"><a class="btn" href="/developers" style="height:34px;font-size:var(--t-sub)">API Reference</a><div class="ac-walpill"><span id="wallet"></span><button type="button" id="copywal">Copy</button></div><button id="logout">Sign out</button></div>
</div>

<section class="ac-sum">
<div><div class="k">Balance</div><div class="v" id="bal">$0.00</div><small>Used only past 120 free calls a minute</small></div>
<div><div class="k">Last 24 hours</div><div class="v"><span id="calls">0</span> calls</div><small><span id="spent">$0.00</span> spent. Failed calls are free</small></div>
</section>

<div class="ac-card" id="heard" hidden style="margin-bottom:16px"><div class="ac-chead"><h2>How did you hear about us?</h2><button type="button" data-heard="" style="height:28px;font-size:var(--t-foot)">Skip</button></div>
<div class="ac-cbody"><div style="display:flex;flex-wrap:wrap;gap:8px">{heard}</div><div class="muted" style="font-size:var(--t-foot)">One tap. We only add one to the total, without your account.</div></div></div>

<section class="ac-grid">
<div class="ac-col">
<div class="ac-card">
<div class="ac-chead"><h2>API keys &amp; AI connectors</h2><span class="muted" style="font-size:var(--t-foot)">Up to 20 keys</span></div>
<div class="ac-cbody">
<form class="ac-formrow" onsubmit="return false"><input id="keyname" aria-label="API key name" placeholder="Key name (e.g. My Bot, Claude, Prod)" style="flex:1 1 200px"><button type="button" id="mk" class="btn go">Create key</button></form>
<div id="newkey" hidden style="display:flex;flex-direction:column;gap:12px">
<div class="ac-toast ok" style="margin:0">Copy this API key now. For security it is shown once. Your other keys stay active.</div>
<div style="display:flex;gap:8px;align-items:center"><pre class="code" id="fullkey" style="flex:1;margin:0;padding:10px 12px;overflow-x:auto"></pre><button data-copy="fullkey" style="height:36px;flex:none">Copy key</button></div>
<div><div class="k" style="margin-bottom:8px">1-click install with this key</div><div class="hm-ctas"><a class="btn go" id="addc">Add to Claude</a><a class="btn" id="addg">Cursor</a><a class="btn" id="addv">VS Code</a></div></div>
<div><div class="k" style="margin-bottom:6px">Private MCP connector URL (keep secret)</div><div style="display:flex;gap:8px;align-items:center"><pre class="code" id="keyurl" style="flex:1;margin:0;padding:10px 12px;overflow-x:auto"></pre><button data-copy="keyurl" style="height:36px;flex:none">Copy URL</button></div></div>
</div>
<div class="scroll"><table><thead><tr><th>Name</th><th>Key</th><th>Created</th><th class="n"></th></tr></thead><tbody id="keys-list"></tbody></table></div>
<div><div class="k" style="margin-bottom:8px">Send via HTTP header</div><div style="display:flex;gap:8px;align-items:center"><pre class="code" id="ac-curl" style="flex:1;margin:0;padding:10px 12px;overflow-x:auto">curl -s '{base}/api/v1/pools?chain=base' -H 'x-api-key: YOUR_KEY'</pre><button type="button" data-copy="ac-curl" style="height:36px;flex:none">Copy</button></div></div>
</div>
</div>

<div class="ac-card"><div class="ac-chead"><h2>Recent API calls</h2><div style="display:flex;gap:10px;align-items:center"><button type="button" id="expcsv" style="height:28px;font-size:var(--t-foot)">Export CSV</button><a href="/try" style="font-size:var(--t-foot)">Playground &rarr;</a></div></div><div class="scroll"><table><thead><tr><th>Tool</th><th class="n">Cost</th><th class="n">Time</th></tr></thead><tbody id="use"></tbody></table></div></div>

<div class="ac-card"><div class="ac-chead"><h2>Live Alerts (Price, APR &amp; LP Range)</h2><span class="muted" style="font-size:var(--t-foot)">Checked every 5 min</span></div>
<div class="ac-cbody">
<form class="ac-formrow" onsubmit="return false">
<select id="al-kind" aria-label="Alert type" style="flex:1 1 160px"><option value="lp_range_change">LP leaves or returns to its range</option><option value="lp_out_of_range">LP out of range</option><option value="lp_back_in_range">LP back in range</option><option value="price_above">Token price above ($)</option><option value="price_below">Token price below ($)</option><option value="pool_apr_below">Pool APR below (%)</option><option value="pool_apr_above">Pool APR above (%)</option></select>
<input id="al-target" aria-label="Alert token or pool key" placeholder="Token, pool key, or LP number" style="flex:1 1 160px">
<input id="al-thresh" type="number" step="any" aria-label="Alert threshold" placeholder="Target ($ or %)" style="flex:1 1 130px;min-width:120px">
<input id="al-hook" aria-label="Webhook URL (optional)" placeholder="Webhook URL (optional)" style="flex:1 1 200px">
<button type="button" id="al-add" class="btn go">Add alert</button>
</form>
<div class="scroll"><table><thead><tr><th>Type</th><th>Target</th><th>Status</th><th class="n"></th></tr></thead><tbody id="alerts-list"></tbody></table></div>
</div></div>
</div>

<div class="ac-col">
<div class="ac-card">
<div class="ac-chead"><h2>Top up with USDC</h2><a href="/pricing" style="font-size:var(--t-foot)">Per-tool rates &rarr;</a></div>
<div class="ac-cbody">
<div id="topform" style="display:flex;flex-direction:column;gap:16px">
<div class="ac-amts"><span class="muted" style="font-size:var(--t-foot);align-self:center;margin-right:4px">Quick amount:</span><button type="button" class="ac-amtbtn" data-amt="5">$5</button><button type="button" class="ac-amtbtn" data-amt="10">$10</button><button type="button" class="ac-amtbtn" data-amt="25">$25</button><button type="button" class="ac-amtbtn" data-amt="50">$50</button><button type="button" class="ac-amtbtn" data-amt="100">$100</button></div>
<form class="ac-formrow" onsubmit="return false"><label>Amount (USDC)<input id="amt" type="number" step="any" min="1" value="10" style="width:120px"></label><label style="flex:1 1 180px">Network<select id="chain"></select></label><button id="top" class="btn go">Send USDC</button></form>
<div class="muted" style="font-size:var(--t-foot);line-height:1.5">Transfers USDC directly from your wallet to BTB (<span class="mono" id="payto"></span>). Balance credits automatically on confirmation (<b style="color:var(--text)">1 USDC = $1.00</b>).</div>
<div style="border-top:1px solid var(--line);padding-top:14px"><div class="k" style="margin-bottom:8px">Already sent? Credit by transaction hash</div><form class="ac-formrow" onsubmit="return false"><input id="txh" aria-label="Transaction hash" placeholder="0x… transaction hash" style="flex:1 1 260px"><button id="claim">Credit tx</button></form></div>
</div>
<div id="topclosed" hidden class="muted" style="line-height:1.6">Prepaid top-ups open once the account database is active. Meanwhile, you can use your free 120 req/min key or pay per call via <a href="/pricing#start">x402 USDC</a> on Base, Polygon, Arbitrum, or Solana.</div>
</div>
</div>

<div class="ac-card"><div class="ac-chead"><h2>Usage by endpoint</h2><a href="/developers" style="font-size:var(--t-foot)">All endpoints &rarr;</a></div><div class="scroll"><table><thead><tr><th>Endpoint / Tool</th><th class="n">Calls</th><th class="n">Spend</th></tr></thead><tbody id="bytool"></tbody></table></div></div>

<div class="ac-card"><div class="ac-chead"><h2>Top-ups</h2></div>
<div class="ac-cbody">
<div class="scroll"><table><thead><tr><th class="n">Amount</th><th>Network</th><th>Transaction</th><th class="n">Time</th></tr></thead><tbody id="tops"></tbody></table></div>
</div></div>
</div>
</section>
</div>
</div>"#
    );
    ok(pg.render(&body), "no-store")
}

/// A call's arguments in one short line: up to four named values, long hex shortened, addresses always whole (they are
/// what a person checks).
fn brief_args(v: &Value) -> String {
    let one = |x: &Value| -> String {
        match x {
            Value::String(t) if t.starts_with("0x") && t.len() == 42 => t.clone(),
            Value::String(t) if t.starts_with("0x") && t.len() > 20 => format!("{}…", t.chars().take(10).collect::<String>()),
            Value::String(t) if t.chars().count() > 24 => format!("{}…", t.chars().take(20).collect::<String>()),
            Value::String(t) => t.clone(),
            Value::Array(a) => format!("[{} items]", a.len()),
            Value::Object(_) => "{…}".into(),
            other => other.to_string(),
        }
    };
    match v {
        Value::Object(m) => m.iter().take(4).map(|(k, x)| format!("{k}: {}", one(x))).collect::<Vec<_>>().join(", ") + if m.len() > 4 { ", …" } else { "" },
        Value::Array(a) => a.iter().take(4).map(one).collect::<Vec<_>>().join(", "),
        other => one(other),
    }
}

// ---- app pages: pools, DEXes, RWA. Every filter, sort, page and number comes from an API tool. ----

/// Rows on a page of pools, asked from the tool in two halves (it answers 50 at most).
const PER_PAGE: usize = 100;

/// A short percent for chart labels: 1004%, 98.5%, 0.42%.
fn pct_short(x: f64) -> String {
    if x >= 100.0 { format!("{x:.0}%") } else if x >= 10.0 { format!("{x:.1}%") } else { format!("{x:.2}%") }
}

/// A small labelled pill with an isometric cube icon in the given color.
fn chip(label: &str, color: &str) -> String {
    format!(r#"<span class="chip"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="1.8" stroke-linejoin="round"><path d="M12 2.8 20 7.4v9.2L12 21.2 4 16.6V7.4z"/><path d="M4 7.4 12 12l8-4.6M12 12v9.2"/></svg>{}</span>"#, esc(label))
}

/// The DEX fee APR chart: the biggest DEXes by TVL with a fee APR, the best paying first.
fn dex_bars(v: &Value, n: usize) -> Vec<(String, f64, String)> {
    let mut l: Vec<_> = v["dexes"].as_array().into_iter().flatten()
        .filter_map(|d| d["feeAprPct"].as_f64().filter(|x| *x > 0.0).map(|x| (shown_dex(s(d, "dex")), x, pct_short(x))))
        .take(n).collect();
    l.sort_by(|a, b| b.1.total_cmp(&a.1));
    l
}

fn pct(v: &Value) -> String {
    match v.as_f64() {
        Some(x) if x.is_finite() => pct_short(x),
        _ => "n/a".into(),
    }
}
/// The better of what a range left alone really earned: in fees, or staked in the pool's gauge. Null: neither is known.
fn shown_real(p: &Value) -> &Value {
    let (fees, staked) = (&p["realApr"], &p["realStakedApr"]);
    if staked["aprPct"].as_f64().is_some_and(|s| fees["aprPct"].as_f64().is_none_or(|f| s > f)) { staked } else { fees }
}
/// The APR a person sees first for a pool, and what kind it is: what a range left alone really earned when that is
/// measured, else aprPct, which either counts moving the range every day or comes from trading volume.
fn shown_apr(p: &Value) -> (String, String) {
    let r = shown_real(p);
    if let Some(d) = r["days"].as_f64() {
        return (pct(&r["aprPct"]), format!("last {d:.0} days"));
    }
    (pct(&p["aprPct"]), "estimate".into())
}
/// Both ways to hold a pool that can be staked: staked, then not staked. None: this pool has no staking.
fn both_aprs(p: &Value) -> Option<[(&'static str, String); 2]> {
    let (fees, staked) = (&p["realApr"]["aprPct"], &p["realStakedApr"]["aprPct"]);
    if staked.is_null() && !p["stakedMeasured"].is_object() {
        return None;
    }
    let show = |v: &Value| if v.is_null() { "not certain".to_string() } else { pct(v) };
    // Not measured in fees yet: the estimate, and said so.
    let plain = if fees.is_null() { format!("{} estimate", pct(&p["aprPct"])) } else { pct(fees) };
    Some([("Staked", show(staked)), ("Not staked", plain)])
}
/// The APR column of a list: what the pool's trading fees earn. A pool with staking has its other rate in `staked_cell`.
fn apr_cell(p: &Value) -> String {
    let (v, measured) = match both_aprs(p) {
        Some(_) if p["realApr"]["aprPct"].is_null() => (pct(&p["aprPct"]), false),
        Some(_) => (pct(&p["realApr"]["aprPct"]), true),
        None => (shown_apr(p).0, shown_real(p).is_object()),
    };
    format!("{v}{}", if measured { "" } else { r#"<div class="muted" style="font-size:var(--t-foot);font-weight:400">estimate</div>"# })
}
/// The Staked column: empty for a pool without staking, such as one on Uniswap.
fn staked_cell(p: &Value) -> String {
    match both_aprs(p) {
        Some([(_, v), _]) if v == "not certain" => format!(r#"<span class="muted" style="font-size:var(--t-foot);font-weight:400">{v}</span>"#),
        Some([(_, v), _]) => v,
        None => String::new(),
    }
}
fn usd_v(v: &Value) -> String {
    v.as_f64().map(usd).unwrap_or_else(|| "n/a".into())
}
fn risk_badge(r: &str) -> String {
    let c = match r { "A" => "ok", "B" => "ok", "C" => "mid", _ => "warn" };
    format!(r#"<span class="grade {c}">{}</span>"#, esc(r))
}
/// /pools/{chain}/{id} from a pool key "chain:id".
fn pool_href(key: &str) -> String {
    match key.split_once(':') {
        Some((c, id)) => format!("/pools/{}/{}", urlenc(c), urlenc(id)),
        None => format!("/pools/x/{}", urlenc(key)),
    }
}
fn qs(m: &[(&str, String)]) -> String {
    m.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", urlenc(v))).collect::<Vec<_>>().join("&")
}
/// Two overlapping round token logos for a pool row (a grey circle with the first letter where a logo is unknown).
fn pair_logos(p: &Value) -> String {
    let names: Vec<&str> = s(p, "pair").split(['-', '/']).collect();
    let logos = p["tokenLogos"].as_array();
    let one = |i: usize| -> String {
        let letter = names.get(i).and_then(|n| n.chars().next()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        let img = logos.and_then(|l| l.get(i)).and_then(|u| u.as_str()).filter(|u| u.starts_with("https://") || u.starts_with("/logo/")).map(|u| format!(r#"<img src="{}" alt="" width="24" height="24" loading="lazy" decoding="async" onerror="this.style.visibility='hidden'">"#, esc(u))).unwrap_or_default();
        format!(r#"<span class="tli"><em>{}</em>{img}</span>"#, esc(&letter))
    };
    format!(r#"<span class="pl">{}{}</span>"#, one(0), one(1))
}

/// A 14px logo for the chain or DEX line (nothing when unknown or it fails to load).
fn mini(url: Option<&str>) -> String {
    match url.filter(|u| u.starts_with("https://") || u.starts_with("/logo/")) {
        Some(u) => {
            let sized = if u.starts_with("https://icons.llamao.fi/icons/") && !u.contains('?') {
                format!("{u}?w=32&h=32")
            } else {
                u.to_string()
            };
            format!(r#"<img class="mi" src="{}" alt="" width="14" height="14" loading="lazy" decoding="async" onerror="this.style.visibility='hidden'">"#, esc(&sized))
        }
        None => String::new(),
    }
}

/// The line under a pool's one APR.
fn apr_words(d: &Value, kind: &str) -> String {
    let r = shown_real(d);
    if r.is_object() { format!("{} range, {kind}", s(r, "range")) } else { kind.to_string() }
}

/// What fixed ranges of this pool really earned, plain and staked, from `measured` and `stakedMeasured`.
fn real_ranges(d: &Value) -> String {
    let table = |list: &Value, title: &str, apr: &str, words: &str| -> String {
        let Some(l) = list.as_array().filter(|l| !l.is_empty()) else { return String::new() };
        let rows: String = l.iter().map(|r| {
            let net = r["netPct"].as_f64();
            format!(
                r#"<tr><td><b>{}</b></td><td class="n up">{}</td><td class="n">{}</td><td class="n {}">{}</td></tr>"#,
                esc(s(r, "range")), if r["aprPct"].is_null() { "not certain".into() } else { pct(&r["aprPct"]) }, pct(&r["inRangePct"]), if net.unwrap_or(0.0) >= 0.0 { "ok" } else { "warn" },
                net.map(|x| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x))).unwrap_or_else(|| "n/a".into())
            )
        }).collect();
        let days = l.iter().filter_map(|r| r["days"].as_f64()).fold(0.0, f64::max);
        format!(r#"<section class="panel"><div class="ph"><h2>{title}</h2><span class="muted" style="font-size:var(--t-foot)">last {days:.0} days</span></div><div class="scroll"><table><thead><tr><th>Range</th><th class="n">{apr}</th><th class="n">In range</th><th class="n">vs hold</th></tr></thead><tbody>{rows}</tbody></table></div><div class="pad muted" style="font-size:var(--t-foot)">{words}</div></section>"#)
    };
    table(&d["measured"], "What each range really earned", "Fee APR", "Opened once and never moved. Read from the pool's own fee counters, as a yearly rate. vs hold is the result of the whole time against just holding both tokens. The past does not promise the future.")
        + &table(&d["stakedMeasured"]["ranges"], "What each range earned staked", "Reward APR", "The same ranges staked in the pool's gauge: AERO rewards in place of trading fees, at the price of each hour. Not certain: the rewards came in a jump, so the figure could be far off.")
}

#[cfg(test)]
mod apr_tests {
    use super::*;
    #[test]
    fn a_pool_with_staking_shows_both() {
        let mut p = json!({ "aprPct": 90.0, "aprSource": "measured", "realApr": { "aprPct": 47.0, "range": "±5%", "days": 30.0 } });
        assert_eq!((staked_cell(&p).as_str(), apr_cell(&p).as_str()), ("", "47.0%"), "no staking, like Uniswap: the column stays empty");
        p["realStakedApr"] = json!({ "aprPct": 55.3, "range": "±5%", "days": 30.0 });
        assert_eq!((staked_cell(&p).as_str(), apr_cell(&p).as_str()), ("55.3%", "47.0%"));
        // A gauge whose rate is not certain, and fees not measured yet.
        let p = json!({ "aprPct": 90.0, "realApr": null, "stakedMeasured": { "ranges": [] } });
        assert!(staked_cell(&p).contains("not certain") && apr_cell(&p).starts_with("90.0%") && apr_cell(&p).contains("estimate"));
        assert!(apr_cell(&json!({ "aprPct": 90.0 })).contains("estimate"));
    }
}

fn pool_rows(pools: &[Value], show_rwa: bool) -> String {
    pools.iter().map(|p| {
        let rwa = if show_rwa {
            let r = &p["rwa"];
            format!(r#"<td>{} <span class="muted">{}</span></td>"#, esc(s(r, "symbol")), esc(&[s(r, "type"), r["issuer"].as_str().unwrap_or("")].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ")))
        } else { String::new() };
        let href = pool_href(s(p, "key"));
        let acts = if p["canAddOnBtb"] == true { format!(r#"<a class="btn go" href="{href}/add">Add LP</a><a class="btn" href="{href}#sim">Simulate</a>"#) } else { String::new() };
        let (staked, apr) = (staked_cell(p), apr_cell(p));
        let hold = if shown_real(p).is_object() { &shown_real(p)["vsHoldPct"] } else { &p["vsHoldPct"] };
        format!(
            r#"<tr><td><div class="pc">{}<div><a href="{}"><b>{}</b></a><div class="muted sub2" style="font-size:var(--t-foot)">{} {} <span class="sep">·</span> {} {}{}</div></div></div></td>{rwa}<td class="n up stk">{staked}</td><td class="n up">{apr}</td><td class="n">{}</td><td class="n">{}</td><td class="n vol">{}</td><td class="n hide">{}</td><td class="n">{}</td><td class="acts">{}</td></tr>"#,
            pair_logos(p), pool_href(s(p, "key")), esc(s(p, "pair")), mini(p["chainLogo"].as_str()), esc(s(p, "chain")), mini(p["dexLogo"].as_str()), esc(&shown_dex(s(p, "dex"))),
            p["feePct"].as_f64().map(|f| format!(" · {}% fee", pct_plain(f))).unwrap_or_default(),
            usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"]), usd_v(&p["volume24hUsd"]),
            hold.as_f64().map(|x| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x))).unwrap_or_else(|| "n/a".into()),
            risk_badge(s(p, "risk")), acts
        )
    }).collect()
}

/// `/search/live?q=`: the best pools matching what is typed so far, for the header search box. Answers from the warm pool
/// snapshot, so every keystroke is a few milliseconds.
async fn search_live(State(app): State<App>, Query(qm): Q) -> Response {
    let q = q(&qm, "q").to_string();
    let reply = |v: Value| (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    if q.is_empty() || q.len() > 60 {
        return reply(json!({ "pools": [], "total": 0 }));
    }
    let r = api_uncounted(&app, "search_pools", args(&[("query", json!(q)), ("limit", json!(50))])).await;
    match r {
        Ok(v) => {
            // Names that start with what was typed come first, then names that contain it, then the rest; biggest pools first within each.
            let ql = q.to_lowercase();
            let mut all: Vec<Value> = v["pools"].as_array().cloned().unwrap_or_default();
            let rank = |p: &Value| -> u8 {
                let pair = s(p, "pair").to_lowercase();
                if pair.split(['-', '/']).any(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).starts_with(&ql)) { 0 } else if pair.contains(&ql) { 1 } else { 2 }
            };
            all.sort_by_key(|p| rank(p));
            let pools: Vec<Value> = all.iter().take(8).map(|p| json!({
                "pair": p["pair"], "chain": p["chain"], "dex": p["dex"], "tvl": usd_v(&p["tvlUsd"]), "apr": shown_apr(p).0, "href": pool_href(s(p, "key")), "key": p["key"], "fee": p["feePct"].as_f64().map(|f| format!("{}%", pct_plain(f))), "logos": p["tokenLogos"], "risk": p["risk"],
            })).collect();
            reply(json!({ "pools": pools, "total": v["matches"] }))
        }
        Err(e) => reply(json!({ "pools": [], "total": 0, "error": e })),
    }
}

async fn pools_page(State(app): State<App>, Query(qm): Q) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<(usize, HashMap<String, String>)>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new((0, HashMap::new())));
    let mut pg = Page::new("Pools", "pools", None);
    let g = |k: &str| qm.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let (chain, dex, query, sort, risk, stable, rwa, min) = (g("chain"), g("dex"), g("q"), g("sort"), g("risk"), g("stable") == "1", g("rwa") == "1", g("min"));
    let sort = if sort.is_empty() { "fees".to_string() } else { sort };
    let page: usize = g("page").parse().unwrap_or(1).max(1);
    let snap_id = crate::snapshot_now(&app).await.map(|s| std::sync::Arc::as_ptr(&s) as usize ^ s.pools.len()).unwrap_or(0);
    let cache_key = format!("{chain}|{dex}|{query}|{sort}|{risk}|{stable}|{rwa}|{min}|{page}");
    if snap_id != 0 {
        if let Some(hit) = CACHE.read().ok().filter(|g| g.0 == snap_id).and_then(|g| g.1.get(&cache_key).cloned()) {
            return ok(hit, "public, max-age=60");
        }
    }
    let min_tvl: f64 = min.parse().unwrap_or(100_000.0);
    // "APR" on this page is the one it shows first.
    let by = if sort == "apr" { "realApr" } else { &sort };
    let mut a = args(&[("sortBy", json!(by)), ("limit", json!(PER_PAGE / 2)), ("offset", json!((page - 1) * PER_PAGE)), ("minTvlUsd", json!(min_tvl))]);
    for (k, v) in [("chain", &chain), ("dex", &dex), ("query", &query), ("maxRisk", &risk)] {
        if !v.is_empty() { a.insert(k.into(), json!(v)); }
    }
    if stable { a.insert("stableOnly".into(), json!(true)); }
    if rwa { a.insert("rwaOnly".into(), json!(true)); }
    let mut rest = a.clone();
    rest.insert("offset".into(), json!((page - 1) * PER_PAGE + PER_PAGE / 2));
    let (list, rest, chains, dexes) = futures::join!(
        api(&app, "top_pools", a),
        api_uncounted(&app, "top_pools", rest),
        api_uncounted(&app, "chain_summary", Map::new()),
        api_uncounted(&app, "dex_summary", args(&[("minTvlUsd", json!(100_000))])),
    );
    pg.tools.extend(["top_pools", "chain_summary", "dex_summary"]);
    let chain_rows = chains.as_ref().ok().and_then(|c| c["chains"].as_array().cloned()).unwrap_or_default();
    let mut chain_opts = vec![(String::new(), "All chains".to_string())];
    chain_opts.extend(chain_rows.iter().map(|c| (s(c, "chain").to_string(), format!("{} ({})", s(c, "chain"), c["all"]["pools"]))));
    let chain_logos: Vec<String> = std::iter::once(String::new()).chain(chain_rows.iter().map(|c| s(c, "logo").to_string())).collect();
    let dex_rows: Vec<Value> = dexes.as_ref().ok().and_then(|d| d["dexes"].as_array().cloned()).unwrap_or_default().into_iter().take(60).collect();
    let mut dex_opts = vec![(String::new(), "All DEXes".to_string())];
    dex_opts.extend(dex_rows.iter().map(|d| (s(d, "dex").to_string(), format!("{} ({})", shown_dex(s(d, "dex")), d["pools"]))));
    let dex_logos: Vec<String> = std::iter::once(String::new()).chain(dex_rows.iter().map(|d| s(d, "logo").to_string())).collect();
    let sorts: Vec<(String, String)> = [("fees", "Fees, 24h"), ("apr", "APR"), ("tvl", "TVL"), ("volume", "Volume, 24h")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let risks: Vec<(String, String)> = [("", "Any risk"), ("A", "A only"), ("B", "B or better"), ("C", "C or better"), ("D", "D or better")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let mins: Vec<(String, String)> = [("100000", "$100K+"), ("1000000", "$1M+"), ("10000000", "$10M+"), ("10000", "$10K+"), ("0", "Any")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let min_cur = if min.is_empty() { "100000".to_string() } else { min.clone() };
    let pick = |name, title, cur, none, opts, logos| ui::Pick { name, title, cur, none, opts, logos };
    let bar = ui::Bar {
        action: "/pools",
        search: Some((&query, "Search a token, pair or address")),
        filters: vec![pick("chain", "Chain", &chain, "", &chain_opts, &chain_logos), pick("dex", "DEX", &dex, "", &dex_opts, &dex_logos), pick("risk", "Risk", &risk, "", &risks, &[]), pick("min", "TVL", &min_cur, "100000", &mins, &[])],
        toggles: vec![("stable", "Stable", stable), ("rwa", "RWA", rwa)],
        settings: vec![pick("sort", "Sort", &sort, "fees", &sorts, &[])],
        extra: String::new(),
    }
    .html();
    let mut body = format!(r#"<section class="bar"><h1 class="sr">{}</h1>{bar}</section>"#, if rwa { "Real world asset pools" } else { "Pools" });
    match list {
        Err(e) => body.push_str(&note(&e, true)),
        Ok(v) => {
            let total = v["total"].as_u64().unwrap_or(0) as usize;
            let mut pools = v["pools"].as_array().cloned().unwrap_or_default();
            if let Ok(r) = &rest {
                pools.extend(r["pools"].as_array().cloned().unwrap_or_default());
            }
            let from = (page - 1) * PER_PAGE;
            body.push_str(&format!(
                r#"<section class="panel"><div class="ph"><h2>{} pools</h2><span class="muted" style="font-size:var(--t-foot)">{} to {} · updated {}</span></div><div class="scroll"><table class="pools"><thead><tr><th>Pool</th>{}<th class="n">Staked</th><th class="n">APR</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n vol">Volume 24h</th><th class="n hide">vs hold</th><th class="n">Risk</th><th></th></tr></thead><tbody>{}</tbody></table></div></section>"#,
                thousands(total as u64), if total == 0 { 0 } else { from + 1 }, from + pools.len(), esc(&nice_time(s(&v, "updatedAt"))),
                if rwa { "<th>Asset</th>" } else { "" },
                if pools.is_empty() { r#"<tr><td colspan="10" class="muted">No pools match. Try fewer filters.</td></tr>"#.to_string() } else { pool_rows(&pools, rwa) }
            ));
            let base = [("q", query.clone()), ("chain", chain.clone()), ("dex", dex.clone()), ("sort", sort.clone()), ("risk", risk.clone()), ("min", min.clone()), ("stable", if stable { "1".into() } else { String::new() }), ("rwa", if rwa { "1".into() } else { String::new() })];
            let link = |p: usize, label: &str| { let mut m = base.to_vec(); m.push(("page", p.to_string())); format!(r#"<a class="btn" href="/pools?{}">{label}</a>"#, qs(&m)) };
            let pages = total.div_ceil(PER_PAGE);
            if pages > 1 {
                body.push_str(&format!(r#"<div class="pager">{}<span class="muted">Page {page} of {pages}</span>{}</div>"#, if page > 1 { link(page - 1, "Previous") } else { String::new() }, if page < pages { link(page + 1, "Next") } else { String::new() }));
            }
            if let Some(n) = v["note"].as_str() { body.push_str(&note(n, false)); }
            body.push_str(r#"<p class="muted" style="font-size:var(--t-foot)">Both rates are what a ±5% range really earned over the last 30 days (±1% for two stablecoins), opened once and never moved, as a yearly rate. <b>APR</b> is from trading fees. <b>Staked</b> is from AERO rewards, for pools that can be staked. You get one or the other, never both. <b>Estimate</b>: not measured this way yet, so it can be far off. "vs hold" is what the range made against just holding both tokens.</p>"#);
        }
    }
    let pg_title: String = match (dex.is_empty(), chain.is_empty(), rwa, stable) {
        (false, false, _, _) => format!("Top {} Liquidity Pools on {} (Live APR & TVL)", shown_dex(&dex), chain),
        (false, true, _, _) => format!("Top {} Liquidity Pools (Live APR & TVL)", shown_dex(&dex)),
        (true, false, _, _) => format!("Top DeFi Liquidity Pools on {} (Live APR & TVL)", chain),
        (true, true, true, _) => "Tokenized Real World Asset (RWA) Liquidity Pools".into(),
        (true, true, false, true) => "Top Stablecoin Liquidity Pools (Live APR & TVL)".into(),
        _ => "Top DeFi Liquidity Pools (Live APR, TVL & Risk Grades)".into(),
    };
    let pg_desc: String = {
        let scope = match (dex.is_empty(), chain.is_empty()) {
            (false, false) => format!("{} liquidity pools on {}", shown_dex(&dex), chain),
            (false, true) => format!("{} liquidity pools across all chains", shown_dex(&dex)),
            (true, false) => format!("DeFi liquidity pools on {}", chain),
            (true, true) => "multi-chain DeFi liquidity pools".into(),
        };
        format!("Compare live {scope} ranked by 24h fees, real 30 day APR, TVL, and risk grade. Simulate LP ranges and add liquidity in one click on BTB.")
    };
    pg.title = &pg_title;
    pg.desc = Some(&pg_desc);
    let rendered = pg.render(&body);
    if snap_id != 0 {
        if let Ok(mut g) = CACHE.write() {
            if g.0 != snap_id || g.1.len() > 256 {
                *g = (snap_id, HashMap::new());
            }
            g.1.insert(cache_key, rendered.clone());
        }
    }
    ok(rendered, "public, max-age=60")
}

/// Where a token leads next, so its name is never a dead end: swap to it, its pools, its safety check.
/// `here` is the page these links are on ("swap" leaves out the swap link).
pub(crate) fn token_links(chain: &str, token: &str, symbol: &str, here: &str) -> String {
    let address = token.starts_with("0x") || crate::solana::is_address(token);
    let name = if symbol.is_empty() { token } else { symbol };
    let mut links = Vec::new();
    if here != "swap" { links.push(format!(r#"<a href="/swap?chain={}&amp;to={}">Swap</a>"#, urlenc(chain), urlenc(token))); }
    links.push(format!(r#"<a href="/pools?q={}">{} pools</a>"#, urlenc(name), esc(name)));
    if address { links.push(format!(r#"<a href="/scan?chain={}&amp;token={}">Check {}</a>"#, urlenc(chain), urlenc(token), esc(name))); }
    format!(r#"<div class="tkn">{}</div>"#, links.concat())
}

#[cfg(test)]
#[test]
fn a_token_always_leads_somewhere() {
    let h = token_links("base", "0x940181a94a35a4569e4529a3cdfb74e38fd98631", "AERO", "");
    for want in ["/swap?chain=base&amp;to=0x9401", "/pools?q=AERO", "/scan?chain=base&amp;token=0x9401"] { assert!(h.contains(want), "missing {want}: {h}"); }
    let h = token_links("base", "ETH", "ETH", "swap");
    assert!(!h.contains("/swap") && !h.contains("/scan") && h.contains("ETH pools"));
    assert!(!token_links("base", "x", "<b>", "").contains("<b>"));
}

async fn pool_page(State(app): State<App>, Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    let title: String;
    let desc: String;
    let canon = format!("/pools/{}/{}", urlenc(&chain), urlenc(&id));
    let mut pg = Page::new("Pool", "pools", None);
    pg.canonical = Some(&canon);
    let key = format!("{chain}:{id}");
    let amt: f64 = qm.get("amount").and_then(|a| a.parse().ok()).filter(|a: &f64| *a > 0.0).unwrap_or(1000.0);
    let (d, sim, link) = futures::join!(
        api(&app, "pool_details", args(&[("pool", json!(key))])),
        api_uncounted(&app, "lp_range_sim", args(&[("pool", json!(key)), ("amountUsd", json!(amt))])),
        api_uncounted(&app, "add_liquidity_link", args(&[("pool", json!(key)), ("amountUsd", json!(amt))])),
    );
    pg.tools.extend(["pool_details", "lp_range_sim", "add_liquidity_link"]);
    let d = match d {
        Ok(d) => d,
        Err(e) => {
            pg.noindex = true;
            return (StatusCode::NOT_FOUND, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], pg.render(&format!(r#"<section class="bar"><h1>Pool not found</h1></section>{}<a class="btn" href="/pools">All pools</a>"#, note(&e, true)))).into_response();
        }
    };
    let pair = s(&d, "pair");
    let chain_s = s(&d, "chain");
    let dex_s = shown_dex(s(&d, "dex"));
    let (apr_s, apr_kind) = shown_apr(&d);
    let apr_box: String = match both_aprs(&d) {
        Some(l) => l.iter().map(|(k, v)| format!(r#"<div><div class="k">APR, {}</div><div class="v up">{v}</div><div class="muted" style="font-size:var(--t-foot)">{}</div></div>"#, k.to_lowercase(), if *k == "Staked" { "AERO rewards" } else { "trading fees" })).collect(),
        None => format!(r#"<div><div class="k">APR</div><div class="v up">{apr_s}</div><div class="muted" style="font-size:var(--t-foot)">{}</div></div>"#, esc(&apr_words(&d, &apr_kind))),
    };
    let apr_s = apr_s.as_str();
    let tvl_s = usd_v(&d["tvlUsd"]);
    let fees_s = usd_v(&d["fees24hUsd"]);
    let risk_s = s(&d, "risk");
    let fee_s = d["feePct"].as_f64().map(|f| format!("{}% fee", pct_plain(f))).unwrap_or_else(|| "n/a fee".into());
    title = format!("{pair} ({dex_s} on {chain_s}) {apr_s} APR, {tvl_s} TVL");
    desc = format!("Live {pair} liquidity pool on {dex_s} ({chain_s}, {fee_s}): {apr_s} APR, {tvl_s} TVL, {fees_s} 24h fees, Risk Grade {risk_s}. Simulate LP range earnings and add liquidity in one click.");
    let heading = format!("{pair} on {chain_s}");
    let ask_q = format!("Is {pair} on {dex_s} ({chain_s}) a good pool for $1,000?");
    let add = if link.as_ref().ok().map(|l| l["canAddOnBtb"] == true).unwrap_or(false) { format!("/pools/{}/{}/add", urlenc(&chain), urlenc(&id)) } else { link.as_ref().ok().and_then(|l| l["link"].as_str().map(String::from)).unwrap_or_else(|| s(&d, "link").to_string()) };
    let mut body = format!(
        r#"<section class="bar"><a class="muted noembed" href="/pools">&larr; All pools</a><h1>{} {}</h1><span class="muted">{} · {} · pool <span class="mono">{}</span></span><div class="ais left" style="margin-top:8px"><a class="btn go" href="{}">Add liquidity</a><a class="btn noembed" href="/ask?q={}">Ask AI about this pool</a><a class="btn noembed" href="/try?tool=pool_details&amp;args={}">API JSON</a></div></section>
<div class="strip noembed">{}<div><div class="k">TVL</div><div class="v">{}</div></div><div><div class="k">Fees, 24h</div><div class="v">{}</div><div class="muted" style="font-size:var(--t-foot)">on {} volume</div></div><div><div class="k">Risk grade</div><div class="v">{}</div><div class="muted" style="font-size:var(--t-foot)">score {}</div></div></div>"#,
        esc(&heading), risk_badge(risk_s), esc(&dex_s), esc(&fee_s), esc(&short(s(&d, "poolAddressOrId"))),
        esc(&add), esc(&urlenc(&ask_q)), esc(&urlenc(&json!({ "pool": key }).to_string())),
        apr_box, tvl_s, fees_s, usd_v(&d["volume24hUsd"]), esc(risk_s), d["riskScore"]
    );
    pg.title = &title;
    pg.desc = Some(&desc);
    let mut facts = vec![
        ("APR if moved daily", if d["aprSource"] == "measured" { pct(&d["aprPct"]) } else { "n/a".into() }), ("Base APR (volume)", pct(&d["baseAprPct"])), ("Reward APR", pct(&d["rewardAprPct"])),
        ("Days measured", d["measuredDays"].as_f64().map(|x| format!("{x}")).unwrap_or_else(|| "n/a".into())),
        ("Time in a ±5% range", pct(&d["inRangePct"])), ("Result against holding", pct(&d["vsHoldPct"])),
        ("APR confidence", s(&d, "aprConfidence").to_string()), ("Stable pair", if d["stablePair"] == true { "yes".into() } else { "no".into() }),
    ];
    if let Some(c) = d["apyChange1dPct"].as_f64() { facts.push(("APR change, 1 day", format!("{}%", pct_plain(c)))); }
    let facts: String = facts.iter().map(|(k, v)| format!(r#"<tr><td class="muted">{k}</td><td class="n">{}</td></tr>"#, esc(v))).collect();
    let reasons: String = d["riskReasons"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).map(|r| format!("<li>{}</li>", esc(r))).collect();
    let tokens: String = d["tokens"].as_array().into_iter().flatten().map(|t| {
        let addr = s(t, "address");
        let href = format!("/scan?token={}&chain={}", urlenc(addr), urlenc(&chain));
        format!(r#"<tr><td><a href="{href}"><b>{}</b><div class="mono muted" style="font-size:var(--t-cap);white-space:normal;overflow-wrap:anywhere">{}</div></a>{}</td><td class="wrap muted">{}</td></tr>"#, esc(s(t, "symbol")), esc(addr), token_links(&chain, addr, s(t, "symbol"), ""), esc(&t["safety"]["score"].as_f64().map(|x| format!("Safety score {x}")).unwrap_or_else(|| "Not checked today".to_string())))
    }).collect();
    body.push_str(&format!(r#"<div class="cols2 noembed"><div><div class="ph"><h2>Numbers</h2></div><div class="scroll"><table><tbody>{facts}</tbody></table></div>{}</div><div><div class="ph"><h2>Why this risk grade</h2></div><div class="pad"><ul style="margin:0;padding-left:16px;color:var(--soft)">{}</ul></div><div class="ph"><h2>Tokens</h2></div><div class="scroll"><table><tbody>{tokens}</tbody></table></div></div></div>"#,
        d["aprNote"].as_str().map(|n| format!(r#"<div class="pad">{}</div>"#, note(n, true))).unwrap_or_default(),
        if reasons.is_empty() { "<li>No deductions.</li>".into() } else { reasons }));
    body.push_str(&real_ranges(&d));
    // Range simulation from lp_range_sim.
    if let Ok(sv) = &sim {
        let rows: String = sv["ranges"].as_array().into_iter().flatten().map(|r| format!(
            r#"<tr><td><b>{}</b></td><td class="n up">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n {}">{}</td></tr>"#,
            esc(s(r, "range")), pct(&r["feeAprPct"]), pct(&r["timeInRangePct"]), usd_v(&r["feesUsd"]), r["expectedRebalances"].as_f64().map(|x| format!("{x}")).unwrap_or_default(), pct(&r["impermanentLossAtTypicalMovePct"]),
            if r["netVsHoldUsd"].as_f64().unwrap_or(0.0) >= 0.0 { "ok" } else { "warn" }, usd_v(&r["netVsHoldUsd"])
        )).collect();
        let items: Vec<(String, f64, String)> = sv["ranges"].as_array().into_iter().flatten().filter_map(|r| r["feeAprPct"].as_f64().map(|x| (s(r, "range").to_string(), x, pct_short(x)))).collect();
        let t = ui::bars("Fee APR by range width", &items);
        let keep = if q(&qm, "embed") == "1" { r#"<input type="hidden" name="embed" value="1">"# } else { "" };
        body.push_str(&format!(
            r#"<section class="panel" id="sim" style="scroll-margin-top:72px"><div class="ph"><h2>Which range? {} for {} days</h2><form action="" method="get" class="row">{keep}<input name="amount" aria-label="Simulation amount in USD" value="{amt}" style="width:110px" inputmode="decimal"><button>Simulate</button></form></div><div class="scroll"><table><thead><tr><th>Range</th><th class="n">Fee APR</th><th class="n">Time in range</th><th class="n">Fees</th><th class="n">Rebalances</th><th class="n">Loss at a typical move</th><th class="n">Net vs hold</th></tr></thead><tbody>{rows}</tbody></table></div><div class="pad muted" style="font-size:var(--t-foot)">Volatility {}% a day ({}). APR anchored on {}.</div></section>"#,
            usd(amt), sv["days"], sv["dailyVolatilityPct"], esc(s(sv, "volatilitySource")), esc(s(sv, "aprAnchor"))
        ));
        body.push_str(&t);
    }
    body.push_str(&format!(r#"<div class="note noembed">Ask your AI: <span class="mono">"Is {} on {} a good place for $1,000?"</span> It reads the same data.</div>"#, esc(s(&d, "pair")), esc(s(&d, "chain"))));
    ok(pg.render(&body), "public, max-age=60")
}

async fn dexes_page(State(app): State<App>, Query(qm): Q) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<(usize, HashMap<String, String>)>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new((0, HashMap::new())));
    let chain = qm.get("chain").cloned().unwrap_or_default();
    let snap_id = crate::snapshot_now(&app).await.map(|s| std::sync::Arc::as_ptr(&s) as usize ^ s.pools.len()).unwrap_or(0);
    if snap_id != 0 {
        if let Some(hit) = CACHE.read().ok().filter(|g| g.0 == snap_id).and_then(|g| g.1.get(&chain).cloned()) {
            return ok(hit, "public, max-age=120");
        }
    }
    let dex_title = if chain.is_empty() { "Top DeFi DEXes by Fee APR & TVL".to_string() } else { format!("Top DEXes on {chain} by Fee APR & TVL") };
    let dex_desc = if chain.is_empty() {
        "Compare decentralized exchanges across 50+ chains by TVL, 24h fees, and measured LP fee APR on BTB.".to_string()
    } else {
        format!("Compare live DEX liquidity, 24h fees, and measured LP fee APR across decentralized exchanges on {chain}.")
    };
    let mut pg = Page::new(&dex_title, "dexes", None);
    pg.desc = Some(&dex_desc);
    let mut a = args(&[("minTvlUsd", json!(10_000))]);
    if !chain.is_empty() { a.insert("chain".into(), json!(chain)); }
    let (v, chains) = futures::join!(api(&app, "dex_summary", a), api_uncounted(&app, "chain_summary", Map::new()));
    pg.tools.extend(["dex_summary", "chain_summary"]);
    let mut chain_opts = vec![(String::new(), "All chains".to_string())];
    let chain_rows = chains.as_ref().ok().and_then(|c| c["chains"].as_array().cloned()).unwrap_or_default();
    chain_opts.extend(chain_rows.iter().map(|c| (s(c, "chain").to_string(), s(c, "chain").to_string())));
    let chain_logos: Vec<String> = std::iter::once(String::new()).chain(chain_rows.iter().map(|c| s(c, "logo").to_string())).collect();
    let mut body = format!(r#"<section class="bar"><h1 class="sr">APR per DEX</h1>{}</section>"#, ui::Bar { action: "/dexes", filters: vec![ui::Pick { name: "chain", title: "Chain", cur: &chain, none: "", opts: &chain_opts, logos: &chain_logos }], ..Default::default() }.html());
    match v {
        Err(e) => body.push_str(&note(&e, true)),
        Ok(v) => {
            let t = ui::bars("Fee APR of the biggest DEXes", &dex_bars(&v, 12));
            if !t.is_empty() {
                body.push_str(&t);
            }
            let rows: String = v["dexes"].as_array().into_iter().flatten().map(|d| {
                let top = &d["topPool"];
                let dexq = format!("/pools?{}", qs(&[("dex", s(d, "dex").to_string()), ("chain", chain.clone())]));
                format!(r#"<tr><td><a href="{}"><b>{}</b></a><div class="muted" style="font-size:var(--t-foot)">{}</div></td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n up">{}</td><td class="n">{}</td><td class="hide">{}</td></tr>"#,
                    esc(&dexq), esc(&shown_dex(s(d, "dex"))), esc(&d["chains"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect::<Vec<_>>().join(", ")),
                    d["pools"], usd_v(&d["tvlUsd"]), usd_v(&d["fees24hUsd"]), pct(&d["feeAprPct"]), pct(&d["medianAprPct"]),
                    if top.is_object() { format!(r#"<a href="{}">{}</a> <span class="muted">{}</span>"#, pool_href(s(top, "key")), esc(s(top, "pair")), usd_v(&top["fees24hUsd"])) } else { String::new() })
            }).collect();
            body.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>{} DEXes</h2><span class="muted" style="font-size:var(--t-foot)">updated {}</span></div><div class="scroll"><table><thead><tr><th>DEX</th><th class="n">Pools</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n">Fee APR</th><th class="n">Median APR</th><th class="hide">Top pool by fees</th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, v["count"], esc(&nice_time(s(&v, "updatedAt")))));
            body.push_str(r#"<p class="muted" style="font-size:var(--t-foot)">Fee APR is the last day of fees against all the money in the DEX's pools, over a year and before rewards. Pools with likely fake volume and very small pools are left out.</p>"#);
        }
    }
    let html = pg.render(&body);
    if snap_id != 0 {
        if let Ok(mut g) = CACHE.write() {
            if g.0 != snap_id {
                g.0 = snap_id;
                g.1.clear();
            }
            if g.1.len() < 128 {
                g.1.insert(chain, html.clone());
            }
        }
    }
    ok(html, "public, max-age=120")
}

async fn rwa_page(State(app): State<App>, Query(qm): Q) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<(usize, HashMap<String, (std::time::Instant, String)>)>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new((0, HashMap::new())));
    let g = |k: &str| qm.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let (kind, chain, query) = (g("type"), g("chain"), g("q"));
    let snap_id = crate::snapshot_now(&app).await.map(|s| std::sync::Arc::as_ptr(&s) as usize ^ s.pools.len()).unwrap_or(0);
    let cache_key = format!("{kind}|{chain}|{query}");
    if snap_id != 0 {
        if let Some(hit) = CACHE.read().ok().filter(|c| c.0 == snap_id).and_then(|c| c.1.get(&cache_key).filter(|(t, _)| t.elapsed().as_secs() < 300).map(|(_, s)| s.clone())) {
            return ok(hit, "public, max-age=300");
        }
    }
    let mut pg = Page::new("Real world assets", "rwa", None);
    let mut a = args(&[("limit", json!(100))]);
    for (k, v) in [("type", &kind), ("chain", &chain), ("query", &query)] {
        if !v.is_empty() { a.insert(k.into(), json!(v)); }
    }
    let (v, chains, pools) = futures::join!(
        api(&app, "rwa_tokens", a),
        api_uncounted(&app, "chain_summary", Map::new()),
        api_uncounted(&app, "top_pools", args(&[("rwaOnly", json!(true)), ("sortBy", json!("tvl")), ("minTvlUsd", json!(50_000)), ("limit", json!(10))])),
    );
    pg.tools.extend(["rwa_tokens", "top_pools"]);
    let types: Vec<(String, String)> = std::iter::once((String::new(), "All types".to_string())).chain(v.as_ref().ok().and_then(|v| v["byType"].as_array().cloned()).unwrap_or_default().iter().map(|t| (s(t, "type").to_string(), format!("{} ({})", s(t, "type"), t["tokens"])))).collect();
    let chain_rows = chains.as_ref().ok().and_then(|c| c["chains"].as_array().cloned()).unwrap_or_default();
    let chain_opts: Vec<(String, String)> = std::iter::once((String::new(), "All chains".to_string())).chain(chain_rows.iter().map(|c| (s(c, "chain").to_lowercase(), s(c, "chain").to_string()))).collect();
    let chain_logos: Vec<String> = std::iter::once(String::new()).chain(chain_rows.iter().map(|c| s(c, "logo").to_string())).collect();
    let bar = ui::Bar {
        action: "/rwa",
        search: Some((&query, "Search NVDA, BUIDL, PAXG")),
        filters: vec![ui::Pick { name: "type", title: "Type", cur: &kind, none: "", opts: &types, logos: &[] }, ui::Pick { name: "chain", title: "Chain", cur: &chain.to_lowercase(), none: "", opts: &chain_opts, logos: &chain_logos }],
        extra: r#"<a class="tbp" href="/pools?rwa=1">RWA pools</a>"#.into(),
        ..Default::default()
    }
    .html();
    let mut body = format!(r#"<section class="bar"><h1 class="sr">Real world assets</h1>{bar}</section>"#);
    match v {
        Err(e) => body.push_str(&note(&e, true)),
        Ok(v) => {
            let by: String = v["byType"].as_array().into_iter().flatten().take(8).map(|t| format!(r#"<div><div class="k">{}</div><div class="v" style="font-size:var(--t-title3)">{}</div><div class="muted" style="font-size:var(--t-foot)">{} tokens</div></div>"#, esc(s(t, "type")), usd_v(&t["marketCapUsd"]), t["tokens"])).collect();
            let items: Vec<(String, f64, String)> = v["byType"].as_array().into_iter().flatten().filter_map(|t| t["marketCapUsd"].as_f64().filter(|x| *x > 0.0).map(|x| (s(t, "type").replace('-', " "), x, usd(x)))).collect();
            let t = ui::bars("Market cap by type", &items);
            if !t.is_empty() {
                body.push_str(&t);
            }
            body.push_str(&format!(r#"<div class="strip">{by}</div>"#));
            let rows: String = v["tokens"].as_array().into_iter().flatten().map(|t| format!(
                r#"<tr><td><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{}</div></td><td>{}</td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="wrap muted hide" style="max-width:260px;font-size:var(--t-foot)">{}</td></tr>"#,
                esc(s(t, "symbol")), esc(s(t, "name")), esc(&t["types"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")), esc(t["issuer"].as_str().unwrap_or("unknown")),
                usd_v(&t["priceUsd"]), usd_v(&t["marketCapUsdAllChains"]), pct(&t["yieldFromPrice30dPct"]), esc(s(&t["access"], "usPersons"))
            )).collect();
            body.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>{} tokens</h2><span class="muted" style="font-size:var(--t-foot)">showing the largest {} · {} total market cap</span></div><div class="scroll"><table><thead><tr><th>Token</th><th>Type</th><th>Issuer</th><th class="n">Price</th><th class="n">Market cap</th><th class="n">Yield, 30d</th><th class="hide">US persons</th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, v["matched"], v["returned"], usd_v(&v["totalMarketCapUsd"])));
        }
    }
    if let Ok(p) = pools {
        let list = p["pools"].as_array().cloned().unwrap_or_default();
        if !list.is_empty() {
            body.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>Biggest RWA pools</h2><a href="/pools?rwa=1" style="font-size:var(--t-foot)">All {} RWA pools</a></div><div class="scroll"><table class="pools"><thead><tr><th>Pool</th><th>Asset</th><th class="n">Staked</th><th class="n">APR</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n vol">Volume 24h</th><th class="n hide">vs hold</th><th class="n">Risk</th><th></th></tr></thead><tbody>{}</tbody></table></div></section>"#, p["total"], pool_rows(&list, true)));
        }
    }
    let html = pg.render(&body);
    if snap_id != 0 {
        if let Ok(mut c) = CACHE.write() {
            if c.0 != snap_id {
                c.0 = snap_id;
                c.1.clear();
            }
            if c.1.len() < 128 {
                c.1.insert(cache_key, (std::time::Instant::now(), html.clone()));
            }
        }
    }
    ok(html, "public, max-age=300")
}

#[cfg(test)]
mod scenario_tests {
    #[test]
    fn market_cap_scenario_math() {
        let t = super::cap_scenario(30_000.0, 100.0, &[(1e6, "$1 million"), (1e9, "$1 billion")]);
        assert!(t.contains("$1 million: 33x, so $100 becomes $3,333"), "{t}");
        assert!(t.contains("$1 billion: 33,333x, so $100 becomes $3,333,333"), "{t}");
        assert!(t.contains("$3,333,233 of profit"), "{t}");
    }
}
