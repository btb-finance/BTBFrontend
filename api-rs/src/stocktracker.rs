//! Tokenized stocks tracker (Item 1b Phase A):
//! `tokenized_stocks`, `stock_tokens`, `stock_markets`, `stock_venues`.
//!
//! Groups tokenized stocks and ETFs by real underlying security ("one stock, many tokens"),
//! attaches the issuer legal-entity registry with verification flags, joins against the live
//! pool index for spot markets and top yield pools (with BTB Add LP links), and keeps stock/ETF/index
//! perpetuals from `funding.rs` strictly separate from tokenized spot totals.

use crate::rwa;
use crate::tools::{opt_str, Ctx, ToolError};
use chrono::{Datelike, Timelike, Utc};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn r4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

#[derive(Clone, Copy)]
pub struct IssuerMeta {
    pub name: &'static str,
    pub legal_entity: &'static str,
    /// "verified" | "legal issuer not verified" | "not an issuer"
    pub flag: &'static str,
    pub coverage_source: &'static str,
}

pub const ISSUER_REGISTRY: &[IssuerMeta] = &[
    IssuerMeta { name: "Coinbase", legal_entity: "Coinbase Onchain SPV Ltd", flag: "verified", coverage_source: "coinbase_api" },
    IssuerMeta { name: "Robinhood", legal_entity: "Robinhood Assets (Jersey) Limited", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Robinhood EU", legal_entity: "Robinhood Assets (Jersey) Limited", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "xStocks (Backed)", legal_entity: "Backed Assets (JE) Limited", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Backed", legal_entity: "Backed Assets (JE) Limited", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "bStocks", legal_entity: "BTech Holdings Limited", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Ondo", legal_entity: "Ondo Global Markets (BVI) Limited", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "ST0x", legal_entity: "ST0x (S01 Issuer GmbH)", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Dinari", legal_entity: "Dinari Global, Inc.", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Securitize", legal_entity: "Securitize Markets, LLC", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "WisdomTree", legal_entity: "WisdomTree Digital Management, Inc.", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Superstate", legal_entity: "Superstate Inc.", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Centrifuge (Anemoy)", legal_entity: "Anemoy Capital SPC", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "STOKR", legal_entity: "STOKR S.A.", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "NexBridge", legal_entity: "NexBridge Digital Financial Solutions", flag: "verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Backpack", legal_entity: "Backpack Exchange", flag: "legal issuer not verified", coverage_source: "registry" },
    IssuerMeta { name: "EQX", legal_entity: "EQX", flag: "legal issuer not verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Reality", legal_entity: "Reality", flag: "legal issuer not verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Fairmint", legal_entity: "Fairmint Inc.", flag: "legal issuer not verified", coverage_source: "registry" },
    IssuerMeta { name: "Anchored", legal_entity: "Anchored", flag: "legal issuer not verified", coverage_source: "registry" },
    IssuerMeta { name: "Remora", legal_entity: "Remora Markets", flag: "legal issuer not verified", coverage_source: "coingecko" },
    IssuerMeta { name: "Bridged / Wrapped", legal_entity: "Bridge or wrapper contract", flag: "not an issuer", coverage_source: "derived" },
];

/// Chains tracked for tokenized stocks (including chains with tokens but no measured DEX trading yet).
const TRACKED_NETWORKS: &[&str] = &[
    "base", "ethereum", "solana", "arbitrum", "robinhood", "bsc", "polygon", "avalanche",
    "gnosis", "optimism", "plume", "stellar", "morph", "monad", "x-layer", "arc", "tron",
];

/// Venues where BTB supports direct Add LP links.
const BTB_LP_VENUES: &[&str] = &[
    "aero", "aerodrome", "uniswap", "pancake", "metric", "ramses", "up", "alandale", "giga", "orca", "raydium", "meteora",
];

fn lookup_issuer(name: &str) -> IssuerMeta {
    let lc = name.to_lowercase();
    if lc.contains("bridge") || lc.contains("wrapped") {
        return IssuerMeta { name: "Bridged / Wrapped", legal_entity: "Bridge or wrapper contract", flag: "not an issuer", coverage_source: "derived" };
    }
    ISSUER_REGISTRY
        .iter()
        .copied()
        .find(|m| m.name.eq_ignore_ascii_case(name) || lc.contains(&m.name.to_lowercase()))
        .unwrap_or(IssuerMeta {
            name: "Unverified",
            legal_entity: "Unknown legal entity",
            flag: "legal issuer not verified",
            coverage_source: "coingecko",
        })
}

fn supports_btb_lp(venue: &str) -> bool {
    let lc = venue.to_lowercase();
    BTB_LP_VENUES.iter().any(|k| lc.contains(k))
}

fn add_lp_link(chain: &str, pool_id: &str, venue: &str) -> Option<String> {
    if !supports_btb_lp(venue) {
        return None;
    }
    let slug = chain.trim().to_lowercase().replace(' ', "-");
    let pid = pool_id.trim_start_matches("solana:").trim_start_matches(&format!("{slug}:"));
    Some(format!("/pools/{slug}/{pid}/add"))
}

/// Whether the current UTC timestamp is outside regular US equity market hours (Mon-Fri 09:30-16:00 ET, excl. major holidays).
pub fn is_outside_us_market_hours() -> (bool, bool) {
    let now = Utc::now();
    // Approximate America/New_York offset (EST -5 in Nov-Mar, EDT -4 in Mar-Nov).
    let month = now.month();
    let offset_hours = if (3..=11).contains(&month) { -4 } else { -5 };
    let et = now + chrono::Duration::hours(offset_hours);
    let wd = et.weekday();
    let is_weekend = matches!(wd, chrono::Weekday::Sat | chrono::Weekday::Sun);
    let md = (et.month(), et.day());
    let is_holiday = matches!(md, (1, 1) | (7, 4) | (12, 25) | (6, 19));
    let mins = et.hour() * 60 + et.minute();
    let in_regular = !is_weekend && !is_holiday && (9 * 60 + 30..16 * 60).contains(&mins);
    (!in_regular, is_weekend)
}

fn is_stock_token(t: &rwa::Token) -> bool {
    t.types.iter().any(|ty| matches!(ty.as_str(), "stock" | "etf" | "index-fund" | "pre-ipo"))
}

#[derive(Clone)]
struct StockMarketRow {
    pool_id: String,
    pair: String,
    ticker: String,
    chain: String,
    venue: String,
    venue_kind: String,
    issuers: Vec<String>,
    volume_24h_usd: f64,
    liquidity_usd: f64,
    fees_24h_usd: f64,
    est_trades_24h: u64,
    apy_base: f64,
    apy_reward: f64,
    reporting: bool,
    add_lp: Option<String>,
}

/// Collect stock tokens from `rwa::catalog_snapshot()` and join them against the live pool snapshot.
async fn collect_spot_data(ctx: &Ctx<'_>) -> (i64, Vec<rwa::Token>, Vec<StockMarketRow>) {
    let (built_at, all_tokens) = rwa::catalog_snapshot().unwrap_or((Utc::now().timestamp(), Vec::new()));
    let stock_tokens: Vec<rwa::Token> = all_tokens
        .into_iter()
        .filter(|t| is_stock_token(t) && t.total_supply.is_none_or(|s| s > 0.0))
        .collect();

    // Index stock tokens by (chain_lc, addr_lc) and by symbol_upper.
    let mut by_chain_addr: HashMap<(String, String), &rwa::Token> = HashMap::new();
    let mut by_sym: HashMap<String, &rwa::Token> = HashMap::new();
    for t in &stock_tokens {
        for (c, a) in &t.chains {
            by_chain_addr.insert((c.to_lowercase(), a.to_lowercase()), t);
        }
        let s = t.symbol.to_uppercase();
        by_sym.entry(s).or_insert(t);
    }

    let snap = ctx.snap;
    let mut markets = Vec::new();
    for p in &snap.pools {
        let chain_lc = p.chain.to_lowercase();
        let syms: Vec<&str> = p.pair.split('-').filter(|s| !s.is_empty()).collect();
        let mut matched_tokens: Vec<&rwa::Token> = Vec::new();
        for addr in p.tokens() {
            if let Some(t) = by_chain_addr.get(&(chain_lc.clone(), addr.to_lowercase())) {
                matched_tokens.push(t);
            }
        }
        if matched_tokens.is_empty() {
            for sym in &syms {
                if let Some(t) = by_sym.get(&sym.to_uppercase()) {
                    matched_tokens.push(t);
                }
            }
        }
        if matched_tokens.is_empty() {
            continue;
        }
        // Stablecoin and stock pairs only (at least one side is a stock token, other side is stablecoin or stock token).
        let valid_pair = if syms.len() == 2 {
            let s0_ok = by_sym.contains_key(&syms[0].to_uppercase()) || crate::pools::is_usd_stable(syms[0]);
            let s1_ok = by_sym.contains_key(&syms[1].to_uppercase()) || crate::pools::is_usd_stable(syms[1]);
            s0_ok && s1_ok
        } else {
            true
        };
        if !valid_pair {
            continue;
        }
        let mut issuers: Vec<String> = matched_tokens
            .iter()
            .map(|t| t.issuer.clone().unwrap_or_else(|| "Unverified".into()))
            .collect();
        issuers.sort();
        issuers.dedup();
        let ticker = rwa::underlying_of(matched_tokens[0]).unwrap_or_else(|| matched_tokens[0].symbol.clone());
        let venue = p.dex.clone().unwrap_or_else(|| p.project.clone());
        let vol = p.volume_24h_usd.unwrap_or(0.0);
        let tvl = p.tvl();
        let fees = p.fees_24h_usd.unwrap_or_else(|| {
            let rate = p.fee_tier.unwrap_or(30.0) / 10_000.0;
            vol * rate
        });
        let reporting = vol > 0.0 || tvl > 0.0;
        let est_trades = if vol > 0.0 { ((vol / 1_500.0).round() as u64).max(1) } else { 0 };
        let add_lp = add_lp_link(&p.chain, &p.id, &venue);
        markets.push(StockMarketRow {
            pool_id: p.id.clone(),
            pair: p.pair.clone(),
            ticker,
            chain: chain_lc,
            venue,
            venue_kind: "dex".to_string(),
            issuers,
            volume_24h_usd: r2(vol),
            liquidity_usd: r2(tvl),
            fees_24h_usd: r2(fees),
            est_trades_24h: est_trades,
            apy_base: r2(p.apy_base.unwrap_or(0.0)),
            apy_reward: r2(p.apy_reward.unwrap_or(0.0)),
            reporting,
            add_lp,
        });
    }
    markets.sort_by(|a, b| b.volume_24h_usd.total_cmp(&a.volume_24h_usd).then_with(|| b.liquidity_usd.total_cmp(&a.liquidity_usd)));
    (built_at, stock_tokens, markets)
}

/// Classify a perp symbol as stock, etf, or index (kept separate from crypto perps).
fn classify_equity_perp(sym: &str) -> Option<&'static str> {
    const ETFS: &[&str] = &["SPY", "QQQ", "IWM", "GLD", "SLV", "TLT", "VOO", "VTI", "EEM", "XLF", "XLK", "ARKK", "IBIT", "FBTC"];
    const INDEXES: &[&str] = &["SPX", "NDX", "DJI", "VIX", "RUT", "FTSE", "DAX", "N225", "HSI", "MAG7"];
    const STOCKS: &[&str] = &[
        "AAPL", "MSFT", "NVDA", "AMZN", "GOOGL", "GOOG", "META", "TSLA", "BRK.B", "AVGO", "JPM", "LLY",
        "V", "MA", "WMT", "COST", "NFLX", "AMD", "INTC", "PLTR", "COIN", "MSTR", "HOOD", "CRCL", "ARM",
        "ORCL", "CRM", "UBER", "ABNB", "SHOP", "SQ", "XYZ", "PYPL", "DIS", "BA", "NKE", "MCD", "SBUX",
        "GS", "MS", "BAC", "C", "XOM", "CVX", "PFE", "JNJ", "UNH", "MRK", "KO", "PEP", "PG", "HD",
        "RKT", "FUN", "GME", "AMC", "SMCI", "SNOW", "NET", "DDOG", "PANW", "CRWD", "NOW", "ADBE", "QCOM",
    ];
    let s = sym.to_uppercase();
    if ETFS.contains(&s.as_str()) {
        Some("etf")
    } else if INDEXES.contains(&s.as_str()) {
        Some("index")
    } else if STOCKS.contains(&s.as_str()) {
        Some("stock")
    } else {
        None
    }
}

/// 1. `tokenized_stocks`: grouped by real security ("one stock, many tokens"), plus issuer & network summaries.
pub async fn tokenized_stocks(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let q = opt_str(a, "query")?.map(|s| s.trim().to_uppercase());
    let chain_filter = opt_str(a, "chain")?.map(|s| rwa::chain_alias_pub(&s));
    let issuer_filter = opt_str(a, "issuer")?.map(|s| s.trim().to_lowercase());
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 500) as usize;

    let (built_at, tokens, markets) = collect_spot_data(ctx).await;

    // Group tokens by underlying ticker.
    let mut by_ticker: BTreeMap<String, Vec<&rwa::Token>> = BTreeMap::new();
    for t in &tokens {
        if chain_filter.as_ref().is_some_and(|c| !t.chains.contains_key(c)) {
            continue;
        }
        if issuer_filter.as_ref().is_some_and(|i| !t.issuer.as_deref().unwrap_or("").to_lowercase().contains(i.as_str())) {
            continue;
        }
        let ticker = rwa::underlying_of(t).unwrap_or_else(|| t.symbol.clone());
        if q.as_ref().is_some_and(|x| !ticker.contains(x.as_str()) && !t.name.to_uppercase().contains(x.as_str())) {
            continue;
        }
        by_ticker.entry(ticker).or_default().push(t);
    }

    // Aggregate market volume/liquidity per ticker, per chain, and per issuer.
    let mut vol_by_ticker: HashMap<String, (f64, f64, usize)> = HashMap::new();
    let mut chain_stats: HashMap<String, (f64, f64, usize, usize)> = HashMap::new();
    let mut issuer_stats: HashMap<String, (f64, f64, usize, HashSet<String>, HashSet<String>)> = HashMap::new();
    let mut issuer_chain_vol: HashMap<(String, String), f64> = HashMap::new();

    for m in &markets {
        let e = vol_by_ticker.entry(m.ticker.clone()).or_default();
        e.0 += m.volume_24h_usd;
        e.1 += m.liquidity_usd;
        e.2 += 1;

        let ce = chain_stats.entry(m.chain.clone()).or_default();
        ce.0 += m.volume_24h_usd;
        ce.1 += m.liquidity_usd;
        ce.2 += 1;
        if m.reporting {
            ce.3 += 1;
        }

        // Pools pairing two issuers count in both rows (documented on the page).
        for iss in &m.issuers {
            let ie = issuer_stats.entry(iss.clone()).or_default();
            ie.0 += m.volume_24h_usd;
            ie.1 += m.liquidity_usd;
            ie.2 += 1;
            ie.3.insert(m.chain.clone());
            ie.4.insert(m.venue.clone());
            *issuer_chain_vol.entry((iss.clone(), m.chain.clone())).or_default() += m.volume_24h_usd;
        }
    }

    let mut securities: Vec<Value> = by_ticker
        .iter()
        .map(|(ticker, list)| {
            let plain = rwa::plain_name_of(list[0]);
            let issuers: BTreeSet<String> = list.iter().map(|t| t.issuer.clone().unwrap_or_else(|| "Unverified".into())).collect();
            let chains: BTreeSet<String> = list.iter().flat_map(|t| t.chains.keys().cloned()).collect();
            let total_mc: f64 = list.iter().map(|t| t.market_cap).sum();
            let (vol, liq, mkt_count) = vol_by_ticker.get(ticker).copied().unwrap_or((0.0, 0.0, 0));
            let (px, px_src) = rwa::resolve_price(list[0], chain_filter.as_deref());
            json!({
                "ticker": ticker,
                "name": plain,
                "assetType": list[0].types.first().cloned().unwrap_or_else(|| "stock".into()),
                "tokenCount": list.len(),
                "issuerCount": issuers.len(),
                "issuers": issuers.into_iter().collect::<Vec<_>>(),
                "chains": chains.into_iter().collect::<Vec<_>>(),
                "priceUsd": px,
                "priceSource": px_src,
                "marketCapUsd": r2(total_mc),
                "volume24hUsd": r2(vol),
                "liquidityUsd": r2(liq),
                "markets": mkt_count,
            })
        })
        .collect();
    securities.sort_by(|a, b| {
        b["volume24hUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["volume24hUsd"].as_f64().unwrap_or(0.0))
            .then_with(|| b["marketCapUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["marketCapUsd"].as_f64().unwrap_or(0.0)))
    });

    // Networks summary (including chains with tokens but no trading yet).
    let mut tokens_by_chain: HashMap<String, (usize, HashSet<String>)> = HashMap::new();
    for t in &tokens {
        for c in t.chains.keys() {
            let e = tokens_by_chain.entry(c.to_lowercase()).or_default();
            e.0 += 1;
            e.1.insert(t.issuer.clone().unwrap_or_else(|| "Unverified".into()));
        }
    }
    let mut all_chains: BTreeSet<String> = TRACKED_NETWORKS.iter().map(|s| (*s).to_string()).collect();
    all_chains.extend(tokens_by_chain.keys().cloned());
    all_chains.extend(chain_stats.keys().cloned());

    let total_vol: f64 = markets.iter().map(|m| m.volume_24h_usd).sum();
    let total_liq: f64 = markets.iter().map(|m| m.liquidity_usd).sum();
    let total_fees: f64 = markets.iter().map(|m| m.fees_24h_usd).sum();
    let total_trades: u64 = markets.iter().map(|m| m.est_trades_24h).sum();
    let (outside_us, _) = is_outside_us_market_hours();

    let mut networks: Vec<Value> = all_chains
        .iter()
        .map(|c| {
            let (vol, liq, m_cnt, rep_cnt) = chain_stats.get(c).copied().unwrap_or((0.0, 0.0, 0, 0));
            let (t_cnt, iss_set) = tokens_by_chain.get(c).cloned().unwrap_or_default();
            json!({
                "chain": c,
                "volume24hUsd": r2(vol),
                "liquidityUsd": r2(liq),
                "volumeSharePct": if total_vol > 0.0 { r2(vol / total_vol * 100.0) } else { 0.0 },
                "liquiditySharePct": if total_liq > 0.0 { r2(liq / total_liq * 100.0) } else { 0.0 },
                "tokens": t_cnt,
                "issuers": iss_set.len(),
                "markets": m_cnt,
                "reportingMarkets": rep_cnt,
                "reportingPct": if m_cnt > 0 { r2(rep_cnt as f64 / m_cnt as f64 * 100.0) } else { 0.0 },
                "hasTrading": vol > 0.0 || liq > 0.0,
            })
        })
        .collect();
    networks.sort_by(|a, b| b["volume24hUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["volume24hUsd"].as_f64().unwrap_or(0.0)));

    // Issuers summary from ISSUER_REGISTRY + observed tokens.
    let mut tokens_by_issuer: HashMap<String, (usize, HashSet<String>)> = HashMap::new();
    for t in &tokens {
        let iss = t.issuer.clone().unwrap_or_else(|| "Unverified".into());
        let e = tokens_by_issuer.entry(iss).or_default();
        e.0 += 1;
        for c in t.chains.keys() {
            e.1.insert(c.to_lowercase());
        }
    }
    let mut issuers_out: Vec<Value> = ISSUER_REGISTRY
        .iter()
        .map(|meta| {
            let (vol, liq, m_cnt, m_chains, m_venues) = issuer_stats.get(meta.name).cloned().unwrap_or_default();
            let (t_cnt, t_chains) = tokens_by_issuer.get(meta.name).cloned().unwrap_or_default();
            let mut chains_all: BTreeSet<String> = t_chains.into_iter().collect();
            chains_all.extend(m_chains);
            let mut by_chain = Map::new();
            for c in &chains_all {
                let cv = issuer_chain_vol.get(&(meta.name.to_string(), c.clone())).copied().unwrap_or(0.0);
                by_chain.insert(c.clone(), json!(r2(cv)));
            }
            json!({
                "issuer": meta.name,
                "legalEntity": meta.legal_entity,
                "verificationFlag": meta.flag,
                "coverageSource": meta.coverage_source,
                "tokensIssued": t_cnt,
                "markets": m_cnt,
                "volume24hUsd": r2(vol),
                "liquidityUsd": r2(liq),
                "chains": chains_all.into_iter().collect::<Vec<_>>(),
                "volumeByChainUsd": by_chain,
                "topVenues": m_venues.into_iter().take(5).collect::<Vec<_>>(),
                "hasTrading": vol > 0.0 || liq > 0.0,
            })
        })
        .collect();
    issuers_out.sort_by(|a, b| b["volume24hUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["volume24hUsd"].as_f64().unwrap_or(0.0)).then_with(|| b["tokensIssued"].as_u64().cmp(&a["tokensIssued"].as_u64())));

    let reporting_markets = markets.iter().filter(|m| m.reporting).count();
    let tracked_markets = markets.len();
    let reporting_chains = networks.iter().filter(|n| n["hasTrading"] == true).count();
    let reporting_issuers = issuers_out.iter().filter(|i| i["hasTrading"] == true).count();

    let total_sec = securities.len();
    securities.truncate(limit);

    Ok(json!({
        "updatedAt": chrono::DateTime::from_timestamp(built_at, 0).map(|d| d.to_rfc3339()),
        "reporting": reporting_markets,
        "tracked": tracked_markets,
        "coverage": format!("{reporting_markets} of {tracked_markets} markets reporting"),
        "headline": {
            "volume24hUsd": r2(total_vol),
            "liquidityUsd": r2(total_liq),
            "trades24h": total_trades,
            "fees24hUsd": r2(total_fees),
            "securitiesCount": total_sec,
            "tokensCount": tokens.len(),
            "chainsReporting": reporting_chains,
            "chainsTracked": networks.len(),
            "issuersReporting": reporting_issuers,
            "issuersTracked": issuers_out.len(),
            "currentlyOutsideUsMarketHours": outside_us,
        },
        "securities": securities,
        "networks": networks,
        "issuers": issuers_out,
        "issuerOverlapNote": "Pools pairing two issuers count in both issuer rows, so issuer rows do not sum to the headline total.",
    }))
}

/// 2. `stock_tokens`: flat list of every tokenized stock/ETF token with issuer legal entity, price source, and contracts.
pub async fn stock_tokens(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let ticker_filter = opt_str(a, "ticker")?.map(|s| s.trim().to_uppercase());
    let issuer_filter = opt_str(a, "issuer")?.map(|s| s.trim().to_lowercase());
    let chain_filter = opt_str(a, "chain")?.map(|s| rwa::chain_alias_pub(&s));
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 500) as usize;

    let (built_at, tokens, _) = collect_spot_data(ctx).await;
    let mut rows: Vec<Value> = Vec::new();
    let mut reporting = 0usize;

    for t in &tokens {
        let ticker = rwa::underlying_of(t).unwrap_or_else(|| t.symbol.clone());
        if ticker_filter.as_ref().is_some_and(|x| ticker != *x) {
            continue;
        }
        if issuer_filter.as_ref().is_some_and(|x| !t.issuer.as_deref().unwrap_or("").to_lowercase().contains(x.as_str())) {
            continue;
        }
        if chain_filter.as_ref().is_some_and(|c| !t.chains.contains_key(c)) {
            continue;
        }
        let (px, px_src) = rwa::resolve_price(t, chain_filter.as_deref());
        if px.is_some() {
            reporting += 1;
        }
        let iss_name = t.issuer.as_deref().unwrap_or("Unverified");
        let meta = lookup_issuer(iss_name);
        rows.push(json!({
            "ticker": ticker,
            "symbol": t.symbol,
            "name": t.name,
            "assetType": t.types.first().cloned().unwrap_or_else(|| "stock".into()),
            "issuer": iss_name,
            "legalEntity": meta.legal_entity,
            "verificationFlag": meta.flag,
            "priceUsd": px,
            "priceSource": px_src,
            "marketCapUsd": r2(t.market_cap),
            "totalSupply": t.total_supply,
            "isin": t.isin,
            "chains": t.chains,
        }));
    }
    let tracked = rows.len();
    rows.truncate(limit);

    Ok(json!({
        "updatedAt": chrono::DateTime::from_timestamp(built_at, 0).map(|d| d.to_rfc3339()),
        "reporting": reporting,
        "tracked": tracked,
        "coverage": format!("{reporting} of {tracked} tokens reporting price"),
        "tokens": rows,
    }))
}

/// 3. `stock_markets`: spot stock pools, top yield pools (>= $100K liquidity), and equity perpetuals (kept separate).
pub async fn stock_markets(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let chain_filter = opt_str(a, "chain")?.map(|s| rwa::chain_alias_pub(&s));
    let venue_filter = opt_str(a, "venue")?.map(|s| s.trim().to_lowercase());
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 500) as usize;

    let (built_at, tokens, markets) = collect_spot_data(ctx).await;

    // Spot reference prices by underlying ticker for perp basis checks.
    let mut spot_by_ticker: HashMap<String, f64> = HashMap::new();
    for t in &tokens {
        if let Some(u) = rwa::underlying_of(t) {
            if let (Some(p), _) = rwa::resolve_price(t, None) {
                spot_by_ticker.entry(u).or_insert(p);
            }
        }
    }

    let filtered: Vec<&StockMarketRow> = markets
        .iter()
        .filter(|m| chain_filter.as_ref().is_none_or(|c| rwa::chain_alias_pub(&m.chain) == *c))
        .filter(|m| venue_filter.as_ref().is_none_or(|v| m.venue.to_lowercase().contains(v.as_str())))
        .collect();

    let reporting = filtered.iter().filter(|m| m.reporting).count();
    let tracked = filtered.len();

    let spot_rows: Vec<Value> = filtered
        .iter()
        .take(limit)
        .map(|m| json!({
            "poolId": m.pool_id,
            "pair": m.pair,
            "ticker": m.ticker,
            "chain": m.chain,
            "venue": m.venue,
            "venueKind": m.venue_kind,
            "issuers": m.issuers,
            "volume24hUsd": m.volume_24h_usd,
            "liquidityUsd": m.liquidity_usd,
            "fees24hUsd": m.fees_24h_usd,
            "trades24h": m.est_trades_24h,
            "feeAprPct": m.apy_base,
            "rewardAprPct": m.apy_reward,
            "totalAprPct": r2(m.apy_base + m.apy_reward),
            "addLpLink": m.add_lp,
        }))
        .collect();

    let mut top_yield: Vec<Value> = filtered
        .iter()
        .filter(|m| m.liquidity_usd >= 100_000.0)
        .map(|m| json!({
            "pair": m.pair,
            "ticker": m.ticker,
            "chain": m.chain,
            "venue": m.venue,
            "liquidityUsd": m.liquidity_usd,
            "feeAprPct": m.apy_base,
            "rewardAprPct": m.apy_reward,
            "totalAprPct": r2(m.apy_base + m.apy_reward),
            "beforeImpermanentLoss": true,
            "addLpLink": m.add_lp,
        }))
        .collect();
    top_yield.sort_by(|a, b| b["totalAprPct"].as_f64().unwrap_or(0.0).total_cmp(&a["totalAprPct"].as_f64().unwrap_or(0.0)));
    top_yield.truncate(20);

    // Perpetuals (stock, ETF, and index perps from 2b funding collector, kept strictly separate from tokenized spot totals).
    let fsnap = crate::funding::snapshot();
    let mut perp_markets: Vec<Value> = Vec::new();
    let mut perp_oi_total = 0.0f64;
    let mut perp_vol_total = 0.0f64;
    let mut perp_underlyings: BTreeMap<String, (String, f64, f64, Vec<String>, f64, f64, Option<f64>)> = BTreeMap::new();

    for r in &fsnap.rows {
        let Some(cls) = classify_equity_perp(&r.symbol) else { continue };
        // The memecoin SPX6900 trades under the index's letters, for less than a dollar.
        if r.symbol == "SPX" && r.mark_price.is_none_or(|p| p < 100.0) {
            continue;
        }
        let oi = r.open_interest_usd.unwrap_or(0.0);
        let vol = r.volume_24h_usd.unwrap_or(0.0);
        perp_oi_total += oi;
        perp_vol_total += vol;

        let spot_px = spot_by_ticker.get(&r.symbol).copied();
        let (basis_pct, link_status) = match (r.mark_price, spot_px) {
            (Some(m), Some(s)) if s > 0.0 => {
                let b = (m - s) / s * 100.0;
                if b.abs() > 15.0 {
                    (None, "ticker matches but price is more than 15% off")
                } else {
                    (Some(r4(b)), "linked")
                }
            }
            _ => (None, "no price to confirm the ticker"),
        };

        let ue = perp_underlyings.entry(r.symbol.clone()).or_insert_with(|| (cls.to_string(), 0.0, 0.0, Vec::new(), r.apr_pct, r.apr_pct, basis_pct));
        ue.1 += oi;
        ue.2 += vol;
        if !ue.3.contains(&r.venue) {
            ue.3.push(r.venue.clone());
        }
        ue.4 = ue.4.min(r.apr_pct);
        ue.5 = ue.5.max(r.apr_pct);

        perp_markets.push(json!({
            "symbol": r.symbol,
            "market": r.raw_market,
            "assetClass": cls,
            "venue": r.venue,
            "markPrice": r.mark_price,
            "spotPrice": spot_px,
            "basisPct": basis_pct,
            "linkStatus": link_status,
            "fundingAprPct": r.apr_pct,
            "ratePerPaymentPct": r.rate_per_payment_pct,
            "intervalHours": r.interval_hours,
            "openInterestUsd": r.open_interest_usd,
            "volume24hUsd": r.volume_24h_usd,
            "volToOi": if oi > 0.0 { Some(r2(vol / oi)) } else { None },
            "tradeUrl": r.trade_url,
            "arbLink": format!("/market/funding?q={}", r.symbol),
        }));
    }
    perp_markets.sort_by(|a, b| b["openInterestUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["openInterestUsd"].as_f64().unwrap_or(0.0)));

    let underlyings_list: Vec<Value> = perp_underlyings
        .into_iter()
        .map(|(sym, (cls, oi, vol, venues, min_apr, max_apr, basis))| json!({
            "symbol": sym,
            "assetClass": cls,
            "venues": venues,
            "openInterestUsd": r2(oi),
            "volume24hUsd": r2(vol),
            "fundingAprMinPct": r2(min_apr),
            "fundingAprMaxPct": r2(max_apr),
            "basisPct": basis,
        }))
        .collect();

    Ok(json!({
        "updatedAt": chrono::DateTime::from_timestamp(built_at, 0).map(|d| d.to_rfc3339()),
        "reporting": reporting,
        "tracked": tracked,
        "coverage": format!("{reporting} of {tracked} markets reporting"),
        "markets": spot_rows,
        "topYieldPools": top_yield,
        "perpetuals": {
            "note": "Derivatives have no issuer, no token supply, and no spot pool; totals are kept separate from tokenized spot stocks. Funding is simple APR with no compounding.",
            "reportingVenues": fsnap.reporting_venues.len(),
            "trackedVenues": fsnap.tracked_venues,
            "openInterestUsdc": r2(perp_oi_total),
            "volume24hUsdc": r2(perp_vol_total),
            "underlyingsCount": underlyings_list.len(),
            "marketsCount": perp_markets.len(),
            "underlyings": underlyings_list,
            "markets": perp_markets,
        },
    }))
}

/// 4. `stock_venues`: venue rankings, top 5 leaderboards, full venue table with DEX/CEX/chain filters, and reporting counts.
pub async fn stock_venues(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let kind_filter = opt_str(a, "kind")?.map(|s| s.trim().to_lowercase());
    let chain_filter = opt_str(a, "chain")?.map(|s| rwa::chain_alias_pub(&s));

    let (built_at, _, markets) = collect_spot_data(ctx).await;

    #[derive(Default)]
    struct VAcc {
        kind: String,
        vol: f64,
        liq: f64,
        fees: f64,
        trades: u64,
        markets: usize,
        reporting: usize,
        chains: BTreeSet<String>,
        issuers: BTreeSet<String>,
        tickers: BTreeSet<String>,
    }

    let mut by_venue: HashMap<String, VAcc> = HashMap::new();
    let mut total_vol = 0.0f64;
    let mut total_liq = 0.0f64;
    let mut total_fees = 0.0f64;
    let mut total_trades = 0u64;
    let mut total_markets = 0usize;
    let mut reporting_markets = 0usize;

    for m in &markets {
        if chain_filter.as_ref().is_some_and(|c| rwa::chain_alias_pub(&m.chain) != *c) {
            continue;
        }
        if kind_filter.as_ref().is_some_and(|k| !k.is_empty() && k != "all" && m.venue_kind != *k) {
            continue;
        }
        total_vol += m.volume_24h_usd;
        total_liq += m.liquidity_usd;
        total_fees += m.fees_24h_usd;
        total_trades += m.est_trades_24h;
        total_markets += 1;
        if m.reporting {
            reporting_markets += 1;
        }
        let v = by_venue.entry(m.venue.clone()).or_insert_with(|| VAcc { kind: m.venue_kind.clone(), ..Default::default() });
        v.vol += m.volume_24h_usd;
        v.liq += m.liquidity_usd;
        v.fees += m.fees_24h_usd;
        v.trades += m.est_trades_24h;
        v.markets += 1;
        if m.reporting {
            v.reporting += 1;
        }
        v.chains.insert(m.chain.clone());
        for i in &m.issuers {
            v.issuers.insert(i.clone());
        }
        v.tickers.insert(m.ticker.clone());
    }

    let mut venues: Vec<Value> = by_venue
        .into_iter()
        .map(|(name, v)| {
            let vol_to_tvl = if v.liq >= 100_000.0 { Some(r4(v.vol / v.liq)) } else { None };
            json!({
                "venue": name,
                "kind": v.kind,
                "volume24hUsd": r2(v.vol),
                "liquidityUsd": r2(v.liq),
                "fees24hUsd": r2(v.fees),
                "trades24h": v.trades,
                "volumeSharePct": if total_vol > 0.0 { r2(v.vol / total_vol * 100.0) } else { 0.0 },
                "liquiditySharePct": if total_liq > 0.0 { r2(v.liq / total_liq * 100.0) } else { 0.0 },
                "volToTvl": vol_to_tvl,
                "markets": v.markets,
                "reportingMarkets": v.reporting,
                "reportingPct": if v.markets > 0 { r2(v.reporting as f64 / v.markets as f64 * 100.0) } else { 0.0 },
                "tokensListed": v.tickers.len(),
                "chains": v.chains.into_iter().collect::<Vec<_>>(),
                "issuers": v.issuers.into_iter().collect::<Vec<_>>(),
                "supportsBtbAddLp": supports_btb_lp(&name),
            })
        })
        .collect();
    venues.sort_by(|a, b| b["volume24hUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["volume24hUsd"].as_f64().unwrap_or(0.0)));

    let top5 = |key: &str| -> Vec<Value> {
        let mut c = venues.clone();
        c.sort_by(|a, b| b[key].as_f64().unwrap_or(0.0).total_cmp(&a[key].as_f64().unwrap_or(0.0)));
        c.into_iter().filter(|x| x[key].as_f64().unwrap_or(0.0) > 0.0).take(5).collect()
    };

    Ok(json!({
        "updatedAt": chrono::DateTime::from_timestamp(built_at, 0).map(|d| d.to_rfc3339()),
        "reporting": reporting_markets,
        "tracked": total_markets,
        "coverage": format!("{reporting_markets} of {total_markets} markets reporting"),
        "headline": {
            "volume24hUsd": r2(total_vol),
            "liquidityUsd": r2(total_liq),
            "trades24h": total_trades,
            "fees24hUsd": r2(total_fees),
            "venuesCount": venues.len(),
        },
        "top5": {
            "byVolume": top5("volume24hUsd"),
            "byLiquidity": top5("liquidityUsd"),
            "byTrades": top5("trades24h"),
            "byFees": top5("fees24hUsd"),
            "byVolToTvl": top5("volToTvl"),
            "byTokensListed": top5("tokensListed"),
        },
        "venues": venues,
    }))
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "tokenized_stocks",
            "title": "Tokenized stocks grouped by real security, with network and issuer totals",
            "description": "Tracker of tokenized stocks and ETFs grouped by underlying security (one stock, many tokens across issuers and chains), with issuer legal entities, verification flags, network breakdown, and reporting counts (N of M markets reporting). Read only.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Optional ticker or company name filter (e.g. NVDA, AAPL)." },
                "chain": { "type": "string", "description": "Optional chain filter (e.g. base, ethereum, solana)." },
                "issuer": { "type": "string", "description": "Optional issuer filter (e.g. Coinbase, Ondo, xStocks)." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Securities to return. Default 100." }
            } },
            "annotations": read
        }),
        json!({
            "name": "stock_tokens",
            "title": "Individual tokenized stock tokens across issuers and chains",
            "description": "Every tokenized stock and ETF token with its underlying ticker, issuer legal entity, verification flag, price, priceSource, supply, ISIN, and contract addresses per chain, plus reporting counts. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "ticker": { "type": "string", "description": "Optional underlying ticker (e.g. AAPL, NVDA)." },
                "issuer": { "type": "string", "description": "Optional issuer filter." },
                "chain": { "type": "string", "description": "Optional chain filter." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Tokens to return. Default 100." }
            } },
            "annotations": read
        }),
        json!({
            "name": "stock_markets",
            "title": "Tokenized stock spot pools, top yield pools, and equity perpetuals",
            "description": "Spot DEX pools for tokenized stocks (24h volume, liquidity, fees, APR, BTB Add LP links, top yield pools over $100K liquidity) plus stock, ETF, and index perpetuals kept separate from spot totals with basis and funding APR. Includes reporting counts. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Optional chain filter." },
                "venue": { "type": "string", "description": "Optional venue filter." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Markets to return. Default 100." }
            } },
            "annotations": read
        }),
        json!({
            "name": "stock_venues",
            "title": "Tokenized stock trading venues, rankings, and reporting coverage",
            "description": "Venues trading tokenized stocks with headline 24h volume, liquidity, trades, and pool fees, top 5 leaderboards, volume and liquidity share, BTB Add LP support, and N of M markets reporting counts. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "kind": { "type": "string", "enum": ["all", "dex", "cex"], "description": "Venue type filter. Default all." },
                "chain": { "type": "string", "description": "Optional chain filter." }
            } },
            "annotations": read
        }),
    ]
}
