//! Pool rows and the logic agents see: chain names, headline APR, fee tier, the risk grade, search and the brief
//! form of a pool. A line-for-line port of src/lib/mcp/data.ts (and mintTarget from src/lib/pools.ts), so both
//! servers give the same answer for the same snapshot.

use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::sync::LazyLock;

pub const SITE: &str = "https://btb.finance";

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RangeYield {
    pub days: Option<f64>,
    pub net_pct: Option<f64>,
    pub in_range_pct: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Merkl {
    pub apr: Option<f64>,
    pub reward_symbols: Vec<String>,
    pub daily_rewards_usd: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Pool {
    pub id: String,
    pub project: String,
    pub dex: Option<String>,
    pub version: Option<String>,
    pub chain: String,
    pub chain_id: Option<f64>,
    pub pair: String,
    pub fee_tier: Option<f64>,
    pub hooks: Option<String>,
    pub tvl_usd: Option<f64>,
    pub apy: Option<f64>,
    pub apy_base: Option<f64>,
    pub apy_reward: Option<f64>,
    /// Set (possibly to a non-finite value) when the snapshot has a ±5 % range APR.
    pub apr_range: Option<f64>,
    pub range_yield: Option<RangeYield>,
    /// What fixed ranges really earned over up to 30 days (src/realapr.rs): a list of {range, lowPct, highPct, aprPct,
    /// netPct, inRangePct, days, measured}. `staked_measured`: the same for positions staked in the
    /// pool's gauge (src/aerostaked.rs), the list under `ranges`; a figure that is not certain is null there.
    pub measured: Option<Value>,
    pub staked_measured: Option<Value>,
    pub volume_24h_usd: Option<f64>,
    pub fees_24h_usd: Option<f64>,
    pub stablecoin: Option<bool>,
    pub underlying_tokens: Option<Vec<String>>,
    pub merkl: Option<Merkl>,
    pub apy_change_1d: Option<f64>,
    pub liquidity_model: Option<String>,
    /// Where the row came from: dexscreener (per-chain discovery), metric, ...
    pub source: Option<String>,
    /// Logos of the two tokens (None where unknown) and of the DEX, when the sync found them.
    pub token_logos: Option<Vec<Option<String>>>,
    pub dex_logo: Option<String>,
    pub chain_logo: Option<String>,
    /// When a live source last confirmed this pool's TVL, volume and APR (unix seconds); None when unknown.
    pub stats_at: Option<f64>,
    /// When the pool was created (unix seconds), where a source says it; None when unknown.
    pub created_at: Option<f64>,
    /// The risk grade, computed once per pool on first use (a snapshot's pools never change). Not data: a copy of
    /// the pool starts empty, so an edited copy is graded again.
    #[serde(skip)]
    pub risk_cache: RiskCell,
}

#[derive(Default)]
pub struct RiskCell(std::sync::OnceLock<Risk>);
impl Clone for RiskCell {
    fn clone(&self) -> Self {
        RiskCell::default()
    }
}
impl std::fmt::Debug for RiskCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RiskCell")
    }
}

impl Pool {
    pub fn tvl(&self) -> f64 {
        self.tvl_usd.unwrap_or(0.0)
    }
    /// Both sides are US dollar stablecoins (USDG, syrupUSDG and sUSDe included). From the symbols when both are
    /// known, so a EUR-USD pair is not "stable"; otherwise the source's flag.
    pub fn stable(&self) -> bool {
        let syms: Vec<&str> = self.pair.split('-').filter(|s| !s.is_empty()).collect();
        if syms.len() == 2 {
            return is_usd_stable(syms[0]) && is_usd_stable(syms[1]);
        }
        self.stablecoin.unwrap_or(false)
    }
    pub fn tokens(&self) -> &[String] {
        self.underlying_tokens.as_deref().unwrap_or(&[])
    }
}

// ---- numbers: JSON exactly as JavaScript writes it ----

/// JavaScript's Math.round: halves go up.
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}
pub fn round2(x: f64) -> f64 {
    js_round(x * 100.0) / 100.0
}
/// A number as JSON.stringify would print it: whole numbers without ".0".
pub fn num(x: f64) -> Value {
    if !x.is_finite() {
        Value::Null
    } else if x.fract() == 0.0 && x.abs() < 9.0e15 {
        json!(x as i64)
    } else {
        json!(x)
    }
}
/// A number as JavaScript prints it inside a string.
pub fn num_text(x: f64) -> String {
    match num(x) {
        Value::Number(n) => n.to_string(),
        _ => "NaN".into(),
    }
}
pub fn opt_num(x: Option<f64>) -> Value {
    x.map(num).unwrap_or(Value::Null)
}


// ---- chains ----

/// src/lib/routes.ts chainSlug: lower case, letters and digits only.
pub fn chain_slug(chain: &str) -> String {
    chain.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect()
}

/// A chain name, slug or id as a user might type it → the slug the snapshot's chain names reduce to.
pub fn chain_key(input: &str) -> String {
    let s = chain_slug(input);
    let alias = match s.as_str() {
        "eth" | "mainnet" | "1" => "ethereum",
        "8453" => "base",
        "bsc" | "bnb" | "binance" | "56" => "bnbchain",
        "robinhood" | "4663" => "robinhoodchain",
        "5042" => "arc",
        "arb" | "42161" => "arbitrum",
        "op" | "10" => "optimism",
        "matic" | "137" => "polygon",
        "130" => "unichain",
        _ => return s,
    };
    alias.to_string()
}

/// The one address of a pool's page on the site. "BNB Chain" and "bnb chain" are bnbchain, and an 0x address is in
/// small letters: another spelling is another page to a search engine.
pub fn page_path(chain: &str, id: &str) -> String {
    let id = if id.starts_with("0x") || id.starts_with("0X") { id.to_lowercase() } else { id.to_string() };
    format!("/pools/{}/{}", chain_key(chain), encode_uri_component(&id))
}

pub fn chain_id_of(p: &Pool) -> Option<i64> {
    if let Some(id) = p.chain_id {
        return Some(id as i64);
    }
    chain_name_id(&p.chain)
}

/// A chain id from a name, slug or number ("base", "BNB Chain", "8453").
pub fn chain_name_id(name: &str) -> Option<i64> {
    if let Ok(n) = name.trim().parse::<i64>() {
        return Some(n);
    }
    match chain_key(name).as_str() {
        "ethereum" => Some(1),
        "base" => Some(8453),
        "bnbchain" => Some(56),
        "robinhoodchain" => Some(4663),
        "arc" => Some(5042),
        "arbitrum" => Some(42161),
        "optimism" => Some(10),
        "polygon" => Some(137),
        "unichain" => Some(130),
        "sui" => Some(crate::sui::CHAIN_ID),
        _ => None,
    }
}

/// `chain:id`, lowercased, except Solana addresses (base58 is case sensitive: a lowercased one is another address).
/// Lookups (find_pool) ignore case either way.
pub fn pool_key(p: &Pool) -> String {
    let slug = chain_slug(&p.chain);
    if slug == "solana" { format!("{slug}:{}", p.id) } else { format!("{slug}:{}", p.id.to_lowercase()) }
}

// ---- numbers ----

/// aprPct: the measured ±5 % range APR, its range opened anew every day, when there is one, else base plus rewards. What
/// a range nobody touches earned is `real_apr`, a field of its own, so that aprPct keeps its meaning for apps using it.
pub fn headline_apr(p: &Pool) -> f64 {
    if let Some(r) = p.apr_range.filter(|r| r.is_finite()) {
        return r;
    }
    if let Some(a) = p.apy.filter(|a| a.is_finite()) {
        return a;
    }
    p.apy_base.unwrap_or(0.0) + p.apy_reward.unwrap_or(0.0)
}

/// How far to trust the headline APR: a range measured for less than two weeks is "low".
pub fn apr_confidence(p: &Pool) -> &'static str {
    if p.apr_range.is_none() {
        return "medium";
    }
    match p.range_yield.as_ref().and_then(|r| r.days) {
        Some(d) if d >= 30.0 => "high",
        Some(d) if d >= 14.0 => "medium",
        _ => "low",
    }
}

/// What the fixed range that stands for the pool really earned, opened once and left alone (src/realapr.rs).
fn real_apr(p: &Pool) -> Option<Value> {
    crate::realapr::headline(p.measured.as_ref()?, p.stable())
}
/// The same range staked in the pool's gauge (src/aerostaked.rs): rewards in place of fees.
fn real_staked_apr(p: &Pool) -> Option<Value> {
    crate::realapr::headline(&p.staked_measured.as_ref()?["ranges"], p.stable())
}
/// The same two over the last 7 days, where they were read.
fn real_apr_7d(p: &Pool) -> Option<Value> {
    crate::realapr::headline_7d(p.measured.as_ref()?, p.stable())
}
fn real_staked_apr_7d(p: &Pool) -> Option<Value> {
    crate::realapr::headline_7d(&p.staked_measured.as_ref()?["ranges"], p.stable())
}
pub fn real_apr_7d_pct(p: &Pool) -> f64 {
    [real_apr_7d(p), real_staked_apr_7d(p)].into_iter().flatten().filter_map(|r| r["aprPct"].as_f64()).fold(f64::NEG_INFINITY, f64::max)
}
/// The better of the two as a yearly rate, for ranking: a pool without one comes after all that have one.
pub fn real_apr_pct(p: &Pool) -> f64 {
    [real_apr(p), real_staked_apr(p)].into_iter().flatten().filter_map(|r| r["aprPct"].as_f64()).fold(f64::NEG_INFINITY, f64::max)
}

pub fn fee_pct(p: &Pool) -> Option<f64> {
    let f = p.fee_tier?;
    if (f as i64) & 0x800000 != 0 || f > 1_000_000.0 {
        return None;
    }
    Some(f / 10_000.0)
}

// ---- risk (same formula as BTB Chain's defi-yields contract, pool_risk) ----

#[derive(Debug, Clone)]
pub struct Risk {
    pub score: i64,
    pub grade: char,
    pub reasons: Vec<String>,
}

pub fn letter(score: i64) -> char {
    match score {
        s if s >= 85 => 'A',
        s if s >= 70 => 'B',
        s if s >= 55 => 'C',
        s if s >= 40 => 'D',
        _ => 'E',
    }
}
/// US dollar stablecoins and their yield-bearing wrappers, by symbol.
pub fn is_usd_stable(sym: &str) -> bool {
    const USD: &[&str] = &[
        "USDC", "USDT", "USDT0", "DAI", "USDS", "USDE", "FRAX", "FRXUSD", "GHO", "LUSD", "BOLD", "PYUSD", "TUSD", "USDP", "FDUSD", "USDG", "USD1",
        "RLUSD", "CRVUSD", "USDBC", "USDC.E", "USDT.E", "DOLA", "USDA", "SUSD", "USDZ", "AUSD", "USDTB", "USDF", "USDX", "USDH", "USR", "BUSD",
        "SYRUPUSDC", "SYRUPUSDT", "SYRUPUSDG", "SUSDE", "SUSDS", "SDAI", "SFRXUSD", "SUSDA", "STUSD", "SCRVUSD", "SGHO", "USD0", "USDO", "USD₮0",
    ];
    let u = sym.trim().to_uppercase();
    USD.contains(&u.as_str())
}

/// A token whose contract is an official one recorded in the BTB registry (Circle's USDC, Tether's USDT, Paxos'
/// USDG, the chain's wrapped gas coin...): a missing safety scan says nothing bad about it.
pub fn official_token(chain_id: Option<i64>, addr: &str) -> bool {
    let Some(c) = chain_id else { return false };
    crate::tokens::wrapped_native(c).is_some_and(|w| w.eq_ignore_ascii_case(addr)) || crate::registry::by_address(c, addr).is_some()
}

/// Daily volume below this share of TVL ($1 for every $10,000) counts as no trading.
const QUIET_SHARE: f64 = 0.0001;

pub const LETTERS: [char; 5] = ['A', 'B', 'C', 'D', 'E'];

/// The newest open safety scan of a token (data.ts TokenGrade).
#[derive(Clone)]
pub struct TokenGrade {
    pub token: String,
    pub symbol: String,
    pub score: Option<f64>,
    pub flags: Vec<String>,
    pub honeypot: bool,
    pub scanned_at: f64,
    pub proxy: bool,
    pub lp_locked_pct: Option<f64>,
}

/// The risk grade with no token scans (the list tools never read scans).
pub fn pool_risk(p: &Pool) -> Risk {
    pool_risk_ref(p).clone()
}

/// The pool's risk grade without token scans, computed once per pool.
pub fn pool_risk_ref(p: &Pool) -> &Risk {
    p.risk_cache.0.get_or_init(|| pool_risk_with(p, &[]))
}

/// The risk grade, with the tokens' safety scans when known (pool_details, compare_pools).
pub fn pool_risk_with(p: &Pool, grades: &[Option<TokenGrade>]) -> Risk {
    let mut score: i64 = 100;
    let mut reasons = Vec::new();
    let mut take = |n: i64, why: String| {
        score -= n;
        reasons.push(format!("\u{2212}{n}: {why}"));
    };
    let tvl = p.tvl();
    if tvl < 100_000.0 {
        take(30, "TVL under $100k, easy to move and to drain".into());
    } else if tvl < 1_000_000.0 {
        take(15, "TVL under $1M".into());
    } else if tvl < 10_000_000.0 {
        take(5, "TVL under $10M".into());
    }
    if !p.stable() {
        take(10, "not a stable pair, so impermanent loss applies".into());
    }
    if let Some(in_range) = p.range_yield.as_ref().and_then(|r| r.in_range_pct) {
        if in_range < 50.0 {
            take(15, format!("a ±5 % range was in range only {} % of the time", js_round(in_range)));
        } else if in_range < 80.0 {
            take(5, format!("a ±5 % range was in range {} % of the time", js_round(in_range)));
        }
    }
    // Volume many times TVL at a near-zero fee is bots or wash trading, not demand: it makes the pool look busy and
    // earns LPs almost nothing.
    let vol = p.volume_24h_usd.unwrap_or(0.0);
    if tvl > 0.0 && vol > 5.0 * tvl {
        let x = js_round(vol / tvl);
        if fee_pct(p).is_some_and(|f| f <= 0.002) {
            take(25, format!("volume {x}x TVL a day at a near-zero fee: likely wash or bot trading"));
        } else if vol > 30.0 * tvl {
            take(15, format!("volume {x}x TVL a day is far above normal and may be wash trading"));
        }
    }
    // The other end: a pool that holds money but has no trades earns its LPs nothing, and its TVL may rest on a
    // token price nobody trades at. Only when the volume is known: a missing number says nothing.
    if tvl > 0.0 && p.volume_24h_usd.is_some_and(|v| v < tvl * QUIET_SHARE) {
        take(25, "almost no trades in 24 hours: it earns next to nothing and its TVL may not be real".into());
    }
    let apr = headline_apr(p);
    if apr > 1_000.0 {
        take(20, format!("APR of {} % is very unlikely to last", js_round(apr)));
    } else if apr > 200.0 {
        take(10, format!("APR of {} % is unlikely to last", js_round(apr)));
    }
    let symbols: Vec<&str> = p.pair.split('-').collect();
    static BAD_FLAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)mint|blacklist|tax can be changed|change balances").unwrap());
    for (i, t) in p.tokens().iter().take(2).enumerate() {
        let g = grades.get(i).and_then(|g| g.as_ref());
        let sym = g.map(|g| g.symbol.clone()).filter(|s| !s.is_empty())
            .or_else(|| symbols.get(i).filter(|s| !s.is_empty()).map(|s| s.to_string()))
            .unwrap_or_else(|| t.clone());
        let Some(g) = g.filter(|g| g.score.is_some()) else {
            if !official_token(p.chain_id.map(|c| c as i64), t) {
                take(5, format!("{sym} has no safety scan"));
            }
            continue;
        };
        let score = g.score.unwrap_or(0.0);
        if score < 50.0 {
            take(25, format!("{sym} safety score {}/100", num_text(score)));
        } else if score < 70.0 {
            take(10, format!("{sym} safety score {}/100", num_text(score)));
        }
        if g.honeypot {
            take(40, format!("{sym} cannot be sold (honeypot)"));
        }
        for f in &g.flags {
            if BAD_FLAG.is_match(f) {
                take(10, format!("{sym}: {}", f.to_lowercase()));
            }
        }
        if g.proxy {
            take(5, format!("{sym} is an upgradeable proxy"));
        }
        if g.lp_locked_pct.is_some_and(|l| l < 50.0) {
            take(5, format!("{sym}: most of its liquidity is not locked"));
        }
    }
    let score = score.clamp(0, 100);
    Risk { score, grade: letter(score), reasons }
}

// ---- links ----

fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        let c = b as char;
        if c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The pool's own page. Up to 2026-12 this was `/discover/<chain>/<pair>?id=<id>`, which still leads there.
pub fn pool_link(p: &Pool) -> String {
    format!("{SITE}/pools/{}/{}", chain_slug(&p.chain), encode_uri_component(&p.id))
}

/// Whether build_add_liquidity can build a deposit for this pool (a position manager BTB knows on its chain).
pub fn addable(p: &Pool) -> bool {
    if p.chain == crate::sui::CHAIN {
        return p.project == crate::sui::cetus::PROJECT;
    }
    if p.project == "metric" {
        return chain_id_of(p).is_some_and(|c| crate::metric::BUILDS.contains(&c));
    }
    // Pancake Infinity pools have a 32 byte id like Uniswap V4 but another manager, which is not built here.
    if p.id.len() == 66 && !p.project.to_lowercase().contains("uniswap") {
        return false;
    }
    (p.chain == "Solana" && matches!(p.project.as_str(), "orca-whirlpools" | "raydium-clmm" | "meteora-dlmm")) || mint_dex(p).is_some() || !crate::builders::lp_candidates(p).is_empty()
}

/// The DEX btb.finance would add liquidity with (src/lib/pools.ts mintTarget), or None.
pub fn mint_dex(p: &Pool) -> Option<&'static str> {
    static V3_CL_SLIP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)v3|slipstream|cl").unwrap());
    static V3_CL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)v3|cl").unwrap());
    static V3: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)v3").unwrap());
    static V4_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^0x[0-9a-f]{64}$").unwrap());
    static ZERO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^0x0+$").unwrap());
    let chain = p.chain.to_lowercase();
    let tokens = p.tokens().len();
    let chain_id = match chain.as_str() {
        "ethereum" => 1,
        "base" => 8453,
        "bnb chain" | "bsc" | "binance" => 56,
        "robinhood chain" => 4663,
        "arc" => 5042,
        _ => return None,
    };
    let project = p.project.as_str();
    let lower = project.to_lowercase();
    let version = p.version.clone().unwrap_or_default();
    let clmm = p.liquidity_model.as_deref() == Some("CLMM");
    if project == "aero" && clmm && matches!(chain_id, 1 | 8453 | 4663) && tokens >= 2 {
        return Some("aero");
    }
    if chain_id == 8453 || chain_id == 5042 {
        let slip = project == "aerodrome-slipstream"
            || (lower.starts_with("aerodrome") && (clmm || V3_CL_SLIP.is_match(&version)));
        if slip && tokens >= 2 {
            return Some("aerodrome");
        }
    }
    if chain_id == 4663 && tokens >= 2 {
        let cl = clmm || V3_CL.is_match(&version);
        let up = lower == "up" || lower.starts_with("up-") || lower.starts_with("up_");
        if cl {
            if lower.starts_with("giga") { return Some("giga"); }
            if lower.starts_with("ramses") { return Some("ramses"); }
            if up { return Some("up"); }
            if lower.starts_with("sushi") { return Some("sushiswap"); }
            if lower.starts_with("alandale-cl") || lower.starts_with("alandale_cl") { return Some("alandale"); }
        }
    }
    let v3 = &*V3;
    if chain_id == 1 && tokens >= 2 && lower.starts_with("sushi") && (v3.is_match(project) || v3.is_match(&version)) {
        return Some("sushiswap");
    }
    if lower.starts_with("uniswap") && !p.dex.as_deref().unwrap_or("").to_lowercase().contains("uniswap") {
        return None;
    }
    let uni_v3 = project == "uniswap-v3" || (lower.starts_with("uniswap") && version == "V3");
    let cake_v3 = project == "pancakeswap-v3" || (lower.starts_with("pancake") && version == "V3");
    if uni_v3 && tokens >= 2 {
        return Some("uniswap");
    }
    if cake_v3 && tokens >= 2 {
        return Some("pancakeswap");
    }
    let uni_v4 = (project == "uniswap-v4" || (lower.starts_with("uniswap") && version == "V4"))
        && V4_ID.is_match(&p.id);
    (uni_v4 && p.hooks.as_deref().is_none_or(|h| h.is_empty() || ZERO.is_match(h))).then_some("uniswap")
}

// ---- finding pools ----

fn norm_word(s: &str) -> String {
    let s = s.to_lowercase();
    match s.as_str() {
        "weth" => "eth".into(),
        "wbnb" => "bnb".into(),
        _ => s,
    }
}

fn words(q: &str) -> Vec<&str> {
    q.split(|c: char| c.is_whitespace() || c == '/' || c == ',' || c == '-').filter(|w| !w.is_empty()).collect()
}

/// Pools whose pair, DEX or token addresses match every word of the query. A list of three or more coins ("ETH, USDC,
/// cbBTC") gives the pools whose coins are all from the list: always with commas, else when nothing matches every word.
pub fn search<'a>(pools: &'a [Pool], query: &str) -> Vec<&'a Pool> {
    let every = every_word(pools, query);
    if every.is_empty() || query.contains(',') { all_from(pools, query).unwrap_or(every) } else { every }
}

/// Pools whose coins are all from a list of coins. None when the words are not three or more coins of these pools, by
/// symbol or address; one more word may name the DEX.
fn all_from<'a>(pools: &'a [Pool], query: &str) -> Option<Vec<&'a Pool>> {
    let q = query.to_lowercase();
    let syms = |p: &Pool| p.pair.split('-').map(norm_word).collect::<Vec<_>>();
    let (mut coins, mut rest) = (Vec::new(), Vec::new());
    for w in words(&q) {
        let n = norm_word(w);
        if coins.contains(&n) {
            continue;
        }
        if pools.iter().any(|p| p.tokens().iter().any(|t| t.eq_ignore_ascii_case(w)) || syms(p).contains(&n)) { coins.push(n) } else { rest.push(w) }
    }
    if coins.len() < 3 {
        return None;
    }
    let hit = |p: &&Pool| {
        let (s, t) = (syms(p), p.tokens());
        let from = s.len() > 1 && s.iter().enumerate().all(|(i, x)| coins.contains(x) || t.get(i).is_some_and(|a| s.len() == t.len() && coins.iter().any(|c| a.eq_ignore_ascii_case(c))));
        let dex = format!("{} {} {}", p.project, p.dex.as_deref().unwrap_or(""), p.version.as_deref().unwrap_or("")).to_lowercase();
        from && rest.iter().all(|w| dex.contains(w))
    };
    Some(pools.iter().filter(hit).collect())
}

fn every_word<'a>(pools: &'a [Pool], query: &str) -> Vec<&'a Pool> {
    let q = query.to_lowercase();
    let words = words(&q);
    pools
        .iter()
        .filter(|p| {
            let syms: Vec<String> = p.pair.split('-').map(norm_word).collect();
            let hay = format!("{} {} {}", p.project, p.dex.as_deref().unwrap_or(""), p.version.as_deref().unwrap_or("")).to_lowercase();
            let toks: Vec<String> = p.tokens().iter().map(|t| t.to_lowercase()).collect();
            words.iter().all(|w| {
                let nw = norm_word(w);
                syms.contains(&nw) || toks.iter().any(|t| t == w) || syms.iter().any(|s| s.starts_with(&nw) && w.len() >= 3) || hay.contains(w)
            })
        })
        .collect()
}

/// A pool by `chain` + pool address / V4 id, or by its key `chain:id`.
pub fn find_pool<'a>(pools: &'a [Pool], chain: Option<&str>, id: &str) -> Option<&'a Pool> {
    let mut c = chain.map(chain_key);
    let mut want = id.trim().to_lowercase();
    if let Some((a, b)) = want.clone().split_once(':') {
        c = Some(chain_key(a));
        want = b.split(':').next().unwrap_or(b).to_string();
    }
    let mut hits: Vec<&Pool> = pools.iter().filter(|p| p.id.to_lowercase() == want && c.as_ref().is_none_or(|c| &chain_key(&p.chain) == c)).collect();
    hits.sort_by(|a, b| b.tvl().partial_cmp(&a.tvl()).unwrap_or(std::cmp::Ordering::Equal));
    hits.first().copied()
}

pub fn scan_link(chain_slug_name: &str, token: &str) -> String {
    format!("{SITE}/scan?chain={chain_slug_name}&token={token}")
}

/// The fields an agent needs to compare pools, as plain JSON (data.ts brief).
/// When this pool's numbers were last read from a live source, as an ISO time; null when unknown.
pub fn stats_time(p: &Pool) -> Value {
    iso(p.stats_at)
}

fn iso(at: Option<f64>) -> Value {
    at.and_then(|s| chrono::DateTime::from_timestamp(s as i64, 0))
        .map(|d| json!(d.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
        .unwrap_or(Value::Null)
}

/// The logos of a pool's tokens, served by us where the token address is known.
pub fn token_logos(p: &Pool) -> Option<Value> {
    if p.chain == crate::sui::CHAIN {
        return p.underlying_tokens.as_ref().filter(|_| p.project == crate::sui::cetus::PROJECT).map(|l| json!(l.iter().map(|a| crate::sui::logo(a)).collect::<Vec<_>>()));
    }
    let l = p.token_logos.as_ref().filter(|l| l.iter().any(|x| x.is_some()))?;
    let cid = p.chain_id.map(|x| x as i64).or_else(|| crate::lite::token_chain_id(&p.chain));
    let one = |(i, u): (usize, &Option<String>)| {
        let u = u.as_ref()?;
        if let Some(a) = p.underlying_tokens.as_ref().and_then(|ts| ts.get(i)) {
            if let Some(c) = cid
                && a.len() == 42
                && a.starts_with("0x")
            {
                return Some(crate::logos::token_logo_path(c, a));
            }
            if p.chain.eq_ignore_ascii_case("solana") && crate::solana::is_address(a) {
                return Some(format!("/logo/token/solana/{a}"));
            }
        }
        Some(u.clone())
    };
    Some(json!(l.iter().enumerate().map(one).collect::<Vec<Option<String>>>()))
}

pub fn brief(p: &Pool, risk: &Risk) -> Value {
    let dex = [p.dex.clone().unwrap_or_else(|| p.project.clone()), p.version.clone().unwrap_or_default()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let apr_kind = if p.apr_range.is_some() {
        if p.range_yield.is_some() { "measured ±5% range APR" } else { "estimated ±5% range APR" }
    } else {
        "base + reward APR"
    };
    // Whether the headline was measured on the pool or worked out from volume; baseAprPct is always the volume one.
    let measured = p.apr_range.is_some() && p.range_yield.is_some();
    let ry = p.range_yield.as_ref();
    let mut m = Map::new();
    m.insert("key".into(), json!(pool_key(p)));
    m.insert("pair".into(), json!(p.pair));
    if let Some(l) = token_logos(p) {
        m.insert("tokenLogos".into(), l);
    }
    if let Some(l) = &p.dex_logo {
        m.insert("dexLogo".into(), json!(l));
    }
    if p.chain_logo.is_some() {
        m.insert("chainLogo".into(), json!(crate::logos::chain_logo_path(&p.chain)));
    }
    m.insert("chain".into(), json!(p.chain));
    m.insert("dex".into(), json!(dex));
    m.insert("feePct".into(), opt_num(fee_pct(p)));
    m.insert("tvlUsd".into(), num(js_round(p.tvl())));
    m.insert("realApr".into(), json!(real_apr(p)));
    if let Some(s) = real_staked_apr(p) {
        m.insert("realStakedApr".into(), s);
    }
    m.insert("realApr7d".into(), json!(real_apr_7d(p)));
    if let Some(s) = real_staked_apr_7d(p) {
        m.insert("realStakedApr7d".into(), s);
    }
    m.insert("aprPct".into(), num(round2(headline_apr(p))));
    m.insert("aprKind".into(), json!(apr_kind));
    m.insert("aprSource".into(), json!(if measured { "measured" } else { "estimated from volume" }));
    m.insert("baseAprPct".into(), opt_num(p.apy_base.map(round2)));
    m.insert("rewardAprPct".into(), opt_num(p.apy_reward.map(round2)));
    m.insert("volume24hUsd".into(), opt_num(p.volume_24h_usd.map(js_round)));
    m.insert("fees24hUsd".into(), opt_num(p.fees_24h_usd.map(js_round)));
    m.insert("statsUpdatedAt".into(), stats_time(p));
    m.insert("createdAt".into(), iso(p.created_at));
    m.insert("stablePair".into(), json!(p.stable()));
    m.insert("inRangePct".into(), opt_num(ry.and_then(|r| r.in_range_pct)));
    m.insert("vsHoldPct".into(), opt_num(ry.and_then(|r| r.net_pct).map(round2)));
    m.insert("measuredDays".into(), opt_num(ry.and_then(|r| r.days)));
    for (k, v) in [("measured", &p.measured), ("stakedMeasured", &p.staked_measured)] {
        if let Some(v) = v {
            m.insert(k.into(), v.clone());
        }
    }
    m.insert("risk".into(), json!(risk.grade.to_string()));
    m.insert("riskScore".into(), json!(risk.score));
    m.insert("canAddOnBtb".into(), json!(addable(p)));
    m.insert("link".into(), json!(pool_link(p)));
    // data.ts aprContext: how much to trust the APR.
    let apr = headline_apr(p);
    let days = ry.and_then(|r| r.days);
    m.insert("aprConfidence".into(), json!(apr_confidence(p)));
    m.insert(
        "aprNote".into(),
        if apr > 200.0 {
            let from = days.map(|d| format!(" from {} days of data", js_round(d))).unwrap_or_default();
            // Point at vsHoldPct only when there is one: pools BTB has not measured over time have none.
            if ry.and_then(|r| r.net_pct).is_some() {
                json!(format!("Very high APR{from}: it rarely lasts. Check vsHoldPct (the result against just holding) before trusting it."))
            } else {
                json!("Very high APR: it rarely lasts. It comes from the last day of fees, not from measuring this pool over time, so treat it as a one day snapshot.")
            }
        } else {
            Value::Null
        },
    );
    Value::Object(m)
}

pub fn median(xs: &mut [f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let m = xs.len() / 2;
    Some(if xs.len() % 2 == 1 { xs[m] } else { (xs[m - 1] + xs[m]) / 2.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(tvl: f64, volume: Option<f64>) -> Pool {
        Pool { pair: "ATC-USDB".into(), chain: "Base".into(), tvl_usd: Some(tvl), volume_24h_usd: volume, ..Pool::default() }
    }

    /// ATC-USDB on Base (2026-12-24): $201M of TVL, no trades, and it led the list of A and B pools.
    #[test]
    fn a_pool_without_trades_is_not_graded_safe() {
        let quiet = |p: &Pool| pool_risk(p).reasons.iter().any(|r| r.contains("almost no trades"));
        let dead = pool(201_412_383.0, Some(0.0));
        assert!(quiet(&dead));
        assert!(pool_risk(&dead).score < 70, "{:?}", pool_risk(&dead).reasons);
        assert!(quiet(&pool(38_047_327.0, Some(579.0))));
        // Normal trading, a slow but real pool, and a pool whose volume is unknown lose nothing.
        for volume in [Some(36_000_000.0), Some(9_000.0), None] {
            assert!(!quiet(&pool(73_000_000.0, volume)));
        }
    }

    #[test]
    fn the_headline_says_where_it_comes_from() {
        let mut p = pool(1e6, Some(1e6));
        p.apy_base = Some(40.0);
        let row = |p: &Pool| {
            let b = brief(p, &pool_risk(p));
            (b["aprPct"].as_f64(), b["aprSource"].as_str().unwrap().to_string(), b["aprConfidence"].as_str().unwrap().to_string(), b["baseAprPct"].as_f64())
        };
        assert_eq!(row(&p), (Some(40.0), "estimated from volume".into(), "medium".into(), Some(40.0)));
        assert!(brief(&p, &pool_risk(&p))["realApr"].is_null() && real_apr_pct(&p) < 0.0);
        // What a range left alone earned is told beside aprPct, which stays as it was.
        p.measured = Some(json!([{ "range": "±5%", "highPct": 5.0, "aprPct": 21.5, "netPct": -1.5, "inRangePct": 30.0, "days": 30.0 }]));
        assert_eq!(row(&p), (Some(40.0), "estimated from volume".into(), "medium".into(), Some(40.0)));
        assert_eq!(brief(&p, &pool_risk(&p))["realApr"], json!({ "aprPct": 21.5, "range": "±5%", "inRangePct": 30.0, "vsHoldPct": -1.5, "days": 30.0 }));
        assert_eq!(real_apr_pct(&p), 21.5);
        // Staked: ranked by the better one, and a figure that is not certain counts for nothing.
        p.staked_measured = Some(json!({ "ranges": [{ "range": "±5%", "highPct": 5.0, "aprPct": 48.0, "netPct": 1.0, "inRangePct": 30.0, "days": 30.0 }] }));
        assert_eq!((real_apr_pct(&p), brief(&p, &pool_risk(&p))["realStakedApr"]["aprPct"].as_f64()), (48.0, Some(48.0)));
        p.staked_measured = Some(json!({ "ranges": [{ "range": "±5%", "highPct": 5.0, "aprPct": null, "days": 30.0, "why": "x" }] }));
        assert_eq!((real_apr_pct(&p), &brief(&p, &pool_risk(&p))["realStakedApr"]), (21.5, &Value::Null));
        p.staked_measured = None;
        assert!(brief(&p, &pool_risk(&p))["measured"].is_array() && brief(&p, &pool_risk(&p))["stakedMeasured"].is_null());
        // The daily measured range stays first where there is one.
        (p.apr_range, p.range_yield) = (Some(70.0), Some(RangeYield { days: Some(7.0), ..Default::default() }));
        assert_eq!(row(&p), (Some(70.0), "measured".into(), "low".into(), Some(40.0)));
    }

    #[test]
    fn a_list_of_coins_finds_pools_between_them() {
        let p = |pair: &str, dex: &str| Pool { pair: pair.into(), project: dex.into(), underlying_tokens: Some(pair.split('-').map(|x| format!("0x{x}")).collect()), ..Pool::default() };
        let l = [p("WETH-USDC", "uniswap-v3"), p("cbBTC-WETH", "aero"), p("USDC-cbBTC", "aero"), p("WETH-PEPE", "aero"), p("UNI-USDC", "aero"), p("USDC", "aero")];
        let f = |q: &str| search(&l, q).iter().map(|p| p.pair.clone()).collect::<Vec<_>>();
        let three = ["WETH-USDC", "cbBTC-WETH", "USDC-cbBTC"];
        for q in ["ETH, USDC, cbBTC", "ETH USDC cbBTC", "eth,usdc,cbbtc", "ETH/USDC/cbBTC", "0xWETH, USDC, cbBTC", "ETH, USDC, cbBTC, ETH"] {
            assert_eq!(f(q), three, "{q}");
        }
        assert_eq!(f("ETH, USDC, cbBTC aero"), ["cbBTC-WETH", "USDC-cbBTC"]);
        // As before: one coin, two coins in any writing, a DEX, a word nobody knows.
        assert_eq!((f("ETH,USDC"), f("ETH USDC"), f("WETH-USDC")), (vec!["WETH-USDC".to_string()], vec!["WETH-USDC".to_string()], vec!["WETH-USDC".to_string()]));
        assert_eq!((f("cbBTC").len(), f("aero").len(), f("").len()), (2, 5, 6));
        assert!(f("ETH, USDC, NOPE").is_empty() && f("ETH USDC PEPE NOPE").is_empty() && f("ETH, PEPE, NOPE").is_empty());
        // Without commas a third word that names the DEX still does; in a list with commas it is the coin.
        assert_eq!((f("ETH USDC UNI"), f("ETH, USDC, UNI")), (vec!["WETH-USDC".to_string()], vec!["WETH-USDC".to_string(), "UNI-USDC".to_string()]));
    }

    #[test]
    fn the_last_week_stands_beside_the_month() {
        let mut p = pool(1e6, Some(1e6));
        p.measured = Some(json!([{ "range": "±5%", "aprPct": 21.5, "days": 30.0 }]));
        assert!(brief(&p, &pool_risk(&p))["realApr7d"].is_null() && real_apr_7d_pct(&p) < 0.0 && brief(&p, &pool_risk(&p))["createdAt"].is_null());
        p.measured = Some(json!([{ "range": "±5%", "aprPct": 21.5, "days": 30.0, "last7d": { "aprPct": 9.0, "netPct": -0.5, "inRangePct": 80.0, "days": 7.0 } }]));
        p.staked_measured = Some(json!({ "ranges": [{ "range": "±5%", "aprPct": 48.0, "days": 30.0, "last7d": { "aprPct": 11.0, "netPct": 0.1, "inRangePct": 80.0, "days": 7 } }] }));
        p.created_at = Some(1_798_000_000.0);
        let b = brief(&p, &pool_risk(&p));
        assert_eq!(b["realApr7d"], json!({ "aprPct": 9.0, "range": "±5%", "inRangePct": 80.0, "vsHoldPct": -0.5, "days": 7.0 }));
        assert_eq!((b["realApr"]["aprPct"].as_f64(), b["realStakedApr7d"]["aprPct"].as_f64(), real_apr_7d_pct(&p)), (Some(21.5), Some(11.0), 11.0));
        assert_eq!(b["createdAt"], "2026-12-23T04:26:40Z");
    }
}
