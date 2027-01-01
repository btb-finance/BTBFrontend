//! Greek options (greek.fi), the same contracts Bebop Options trades: covered calls and cash secured puts, settled in
//! tokens. The market list, a wallet's positions, and on Base selling an option or taking the money out after it ends.
//!
//! Prices in the public lists are indications, never offers. A firm price exists for one wallet and one minute; the
//! signer's own browser asks for it, because the venue decides by region who may trade, and our server would hide that.
//! Whatever comes back is read word by word against our own addresses and dry run before anyone can sign it.

use crate::builders::Call;
use crate::launchpads::{calldata, unhex, word, word_addr, T};
use crate::outside::Found;
use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const GREEK: &str = "https://api00.greek.fi";
const BEBOP: &str = "https://api.bebop.xyz";
const HEMI: i64 = 43111;
/// Selling waits for the owner's word: the contract that holds the money is not verified and its owner can pause paying
/// back. Redeeming always works. When this turns true, the words in `definitions`, registry_tools.rs and
/// web/ask/skills/options.md must offer selling again.
const SELLING: bool = false;
/// Hemi's list is Bebop's own; it waits for their consent.
const HEMI_LISTED: bool = false;
/// BTB's node pool does not know Hemi; these two public nodes are enough for a few balance reads.
const HEMI_NODES: [&str; 2] = ["https://rpc.hemi.network/rpc", "https://hemi.drpc.org"];
const BASE: i64 = 8453;
/// The contracts a sale on Base touches (greekfi/sdk deployments/v1.4.json and Bebop's options docs). Fixed here: an
/// answer that names any other address is refused.
const FACTORY: &str = "0x999999999999c45b20e740009ae8aa33ddc50d55";
/// The factory before it (v1.3): its receipts can still be redeemed.
const FACTORY_OLD: &str = "0x9999999999906a9a5b3cfb1151ac6812b3042191";
const SETTLEMENT: &str = "0xbbbbbbb520d69a9775e85b458c58c648259fad5f";
const USDC_BASE: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
/// Permission to move and to mint option tokens for the wallet, which the settlement contract needs.
const PERMS: u128 = 3;
/// Options kept per chain: about 500 bytes each, so 4 MB a chain at the very most (all chains hold 6,000 today).
const MAX_ROWS: usize = 8000;
const LIST_EVERY: Duration = Duration::from_mins(10);
const SUPPLY_EVERY: Duration = Duration::from_mins(3);
const PRICE_EVERY: Duration = Duration::from_secs(60);

const REGIONS: &str = "The venue gives no firm price to people in the United States and its territories, Canada, Singapore, China, Cuba, Iran, North Korea and parts of Ukraine, nor to wallets on government block lists.";
const INDICATIVE: &str = "Prices here are indications from the venue's public list, not offers. A firm price is given to one wallet, for one size, for 60 seconds.";
const TRUST: &str = "The option contracts are not verified on the block explorers and their source is not public; the project publishes audits (Quantstamp, June 2026). The owner of the factory can pause minting, exercise and redemption.";

fn r(x: f64, d: i32) -> Value {
    let k = 10f64.powi(d);
    crate::pools::num((x * k).round() / k)
}
fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|x: &f64| x.is_finite())
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn day(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string()).unwrap_or_default()
}
fn units(raw: u128, dec: u32) -> f64 {
    raw as f64 / 10f64.powi(dec as i32)
}
fn label(chain: i64) -> String {
    if chain == HEMI { "Hemi".into() } else { crate::portfolio::chain_label(chain) }
}
fn text(x: f64) -> String {
    crate::pools::num_text((x * 1e8).round() / 1e8)
}

// ---- the lists ----

#[derive(Clone, Debug, PartialEq)]
struct Opt {
    option: String,
    receipt: String,
    symbol: String,
    underlying: String,
    under_symbol: String,
    under_dec: u32,
    /// What the seller locks: the coin itself for a call, dollars for a put. Option tokens count in it.
    locked: String,
    locked_symbol: String,
    dec: u32,
    dollar_symbol: String,
    dollar_dec: u32,
    put: bool,
    strike: f64,
    expiry: i64,
    deadline: i64,
    can_sell: bool,
    /// The most a maker takes, in whole underlying coins.
    max: Option<f64>,
}

fn parse(v: &Value) -> Option<Opt> {
    let a = |k: &str| v[k].as_str().filter(|s| crate::launchpads::is_addr(s)).map(str::to_lowercase);
    let s = |k: &str| v[k].as_str().map(|s| s.chars().filter(|c| c.is_ascii_graphic() && !matches!(c, '<' | '>' | '&' | '"' | '\'')).take(60).collect::<String>());
    let d = |k: &str| v[k].as_u64().filter(|d| *d <= 36).map(|d| d as u32);
    let put = match v["optionType"].as_str()? { "put" => true, "call" => false, _ => return None };
    let (lock_sym, other_sym) = (s("collateralSymbol")?, s("settlementSymbol")?);
    let (lock_dec, other_dec) = (d("collateralDecimals")?, d("settlementDecimals")?);
    let under_dec = if put { other_dec } else { lock_dec };
    Some(Opt {
        option: a("instrument")?, receipt: a("receipt")?, symbol: s("symbol")?, underlying: a("underlying")?,
        under_symbol: if put { other_sym.clone() } else { lock_sym.clone() }, under_dec,
        dollar_symbol: if put { lock_sym.clone() } else { other_sym }, dollar_dec: if put { lock_dec } else { other_dec },
        locked: a("collateral")?, locked_symbol: lock_sym, dec: d("decimals")?, put,
        strike: num(&v["strike"]).filter(|x| *x > 0.0)?, expiry: v["expiration"].as_i64().filter(|t| *t > 0)?, deadline: v["exerciseDeadline"].as_i64()?,
        can_sell: v["canSell"] == true,
        max: num(&v["maxUnderlyingAmount"]).map(|x| x / 10f64.powi(under_dec as i32)),
    })
}

/// Coinbase's tokenized stocks all start with these ten bytes on Base.
fn is_stock(token: &str) -> bool {
    token.starts_with("0xb2000000000000000000")
}

/// One chain with a public list: where to ask, and whether a firm price is public there.
#[derive(Clone, Debug, PartialEq)]
struct Venue {
    chain: i64,
    slug: String,
    base: &'static str,
    firm: bool,
}

/// The project's own chain list, and Hemi, which only Bebop's list covers.
fn read_venues(v: &Value) -> Vec<Venue> {
    let mut l: Vec<Venue> = v["chains"].as_array().into_iter().flatten().filter_map(|c| {
        let slug = c["segment"].as_str().filter(|s| !s.is_empty() && s.len() < 30 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))?;
        Some(Venue { chain: c["chainId"].as_i64()?, slug: slug.into(), base: GREEK, firm: c["source"] == "maker" && c["canSign"] == true })
    }).take(20).collect();
    if HEMI_LISTED && !l.iter().any(|x| x.chain == HEMI) {
        l.push(Venue { chain: HEMI, slug: "hemi".into(), base: BEBOP, firm: false });
    }
    l
}

async fn get(http: &reqwest::Client, url: &str) -> Option<Value> {
    for wait in [600, 0] {
        if let Ok(a) = http.get(url).timeout(Duration::from_secs(15)).send().await && a.status().is_success() && let Ok(v) = a.json::<Value>().await {
            return Some(v);
        }
        tokio::time::sleep(Duration::from_millis(wait)).await;
    }
    None
}

async fn venues(http: &reqwest::Client) -> Vec<Venue> {
    static KEPT: Mutex<Option<(Instant, Vec<Venue>)>> = Mutex::new(None);
    let kept = KEPT.lock().unwrap().clone();
    if let Some((at, l)) = &kept && at.elapsed() < Duration::from_hours(1) {
        return l.clone();
    }
    match get(http, &format!("{GREEK}/greek/v1/chains")).await.filter(|v| v["chains"].is_array()) {
        Some(v) => {
            let l = read_venues(&v);
            *KEPT.lock().unwrap() = Some((Instant::now(), l.clone()));
            l
        }
        // Their list did not answer: the last one, else the two chains it had when this was written.
        None => kept.map(|k| k.1).unwrap_or_else(|| read_venues(&json!({ "chains": [{ "chainId": 1, "segment": "ethereum", "source": "bebop" }, { "chainId": BASE, "segment": "base", "source": "maker", "canSign": true }] }))),
    }
}

/// A chain's options, all pages. None when a page is missing: half a list would hide options.
async fn list(http: &reqwest::Client, v: &Venue, past: bool) -> Option<Vec<Opt>> {
    let (mut out, mut cursor) = (Vec::new(), String::new());
    for _ in 0..MAX_ROWS / 200 {
        let page = get(http, &format!("{}/options/{}/v1/instruments?limit=200{}{}", v.base, v.slug, if past { "&includeExpired=true&includeRetiredFactories=true" } else { "" }, if cursor.is_empty() { String::new() } else { format!("&cursor={cursor}") })).await?;
        out.extend(page["instruments"].as_array()?.iter().filter_map(parse));
        match page["nextCursor"].as_str().filter(|c| !c.is_empty()) {
            Some(c) => cursor = c.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect(),
            None => return Some(out),
        }
    }
    Some(out)
}

type Kept<T> = LazyLock<Mutex<HashMap<String, (Instant, Arc<T>)>>>;
static LISTS: Kept<Vec<Opt>> = LazyLock::new(Default::default);
static PRICES: Kept<Prices> = LazyLock::new(Default::default);
/// Only options somebody holds, so a few hundred at most.
static OPEN: Kept<Vec<Opt>> = LazyLock::new(Default::default);
static ONE_AT_A_TIME: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(Default::default);

fn kept<T>(m: &Kept<T>, key: &str, age: Duration) -> Option<Arc<T>> {
    m.lock().unwrap().get(key).filter(|(at, _)| at.elapsed() < age).map(|x| x.1.clone())
}
fn keep<T>(m: &Kept<T>, key: &str, v: T) -> Arc<T> {
    let v = Arc::new(v);
    let mut m = m.lock().unwrap();
    m.retain(|_, (at, _)| at.elapsed() < Duration::from_hours(25));
    if m.len() < 100 {
        m.insert(key.into(), (Instant::now(), v.clone()));
    }
    v
}

pub fn mem_stats() -> Value {
    json!({ "options": LISTS.lock().unwrap().values().map(|x| x.1.len()).sum::<usize>(), "open": OPEN.lock().unwrap().values().map(|x| x.1.len()).sum::<usize>(), "priceLists": PRICES.lock().unwrap().len() })
}

async fn live(http: &reqwest::Client, v: &Venue) -> Option<Arc<Vec<Opt>>> {
    if let Some(l) = kept(&LISTS, &v.slug, LIST_EVERY) {
        return Some(l);
    }
    list(http, v, false).await.map(|l| keep(&LISTS, &v.slug, l))
}

/// What the public price list says about one option, per whole underlying coin.
#[derive(Clone, Debug, PartialEq)]
struct Price {
    net: Option<f64>,
    mark: Option<f64>,
    yearly: Option<f64>,
    chance: Option<f64>,
    iv: Option<f64>,
    status: String,
}
#[derive(Debug, Default)]
struct Prices {
    spot: Option<f64>,
    at: i64,
    by: HashMap<String, Price>,
}

fn read_prices(v: &Value) -> Option<Prices> {
    let mut p = Prices { spot: num(&v["spot"]).filter(|x| *x > 0.0), at: v["computedAt"].as_i64().unwrap_or(0), by: HashMap::new() };
    for i in v["expiries"].as_array()?.iter().flat_map(|e| e["instruments"].as_array().into_iter().flatten()).take(MAX_ROWS) {
        let Some(a) = i["instrument"].as_str() else { continue };
        let q = &i["pricing"];
        p.by.insert(a.to_lowercase(), Price {
            net: num(&q["netPremiumUsd"]).filter(|x| *x > 0.0), mark: num(&q["markPremiumUsd"]).filter(|x| *x >= 0.0), yearly: num(&q["sellToOpenApr"]).map(|x| x * 100.0),
            chance: num(&q["impliedItmProbability"]).map(|x| x * 100.0), iv: num(&q["markIv"]).map(|x| x * 100.0), status: i["pricingStatus"].as_str().unwrap_or("not known").chars().take(40).collect(),
        });
    }
    Some(p)
}

async fn prices(http: &reqwest::Client, v: &Venue, underlying: &str) -> Option<Arc<Prices>> {
    let key = format!("{}:{underlying}", v.slug);
    if let Some(p) = kept(&PRICES, &key, PRICE_EVERY) {
        return Some(p);
    }
    let p = read_prices(&get(http, &format!("{}/options/{}/v1/assets/{underlying}/summary", v.base, v.slug)).await?)?;
    Some(keep(&PRICES, &key, p))
}

// ---- the market list ----

/// What the seller gives up, in one sentence.
fn give_up(put: bool, strike: f64, coin: &str) -> String {
    let k = text(strike);
    if put {
        format!("If {coin} is under ${k} at the end, you are made to buy it at ${k}, however low it is. The dollars are locked until then.")
    } else {
        format!("If {coin} is over ${k} at the end, it is sold at ${k} and the rise above that is not yours. The {coin} is locked until then, and you carry its falls.")
    }
}

fn row(v: &Venue, o: &Opt, p: Option<&Prices>, t: i64) -> Value {
    let q = p.and_then(|p| p.by.get(&o.option));
    let spot = p.and_then(|p| p.spot);
    let mut x = json!({
        "chain": label(v.chain), "chainId": v.chain, "underlying": o.under_symbol, "underlyingToken": o.underlying, "type": if o.put { "put" } else { "call" },
        "sale": if o.put { "cash secured put" } else { "covered call" }, "strikeUsd": crate::pools::num(o.strike), "spotUsd": spot.map(|s| r(s, 4)),
        "strikeFromSpotPct": spot.map(|s| r((o.strike / s - 1.0) * 100.0, 2)), "expires": day(o.expiry), "expiresAt": o.expiry, "daysLeft": r((o.expiry - t) as f64 / 86400.0, 2),
        "optionToken": o.option, "receiptToken": o.receipt, "name": o.symbol, "lock": o.locked_symbol, "lockForOneCoin": if o.put { crate::pools::num(o.strike) } else { json!(1) },
        "indicativePremiumUsd": q.and_then(|q| q.net).map(|x| r(x, 6)), "indicativeYearlyPct": q.and_then(|q| q.yearly).map(|x| r(x, 2)),
        "chanceOfExercisePct": q.and_then(|q| q.chance).map(|x| r(x, 1)), "impliedVolatilityPct": q.and_then(|q| q.iv).map(|x| r(x, 1)), "priceStatus": q.map(|q| q.status.clone()).unwrap_or_else(|| "not known".into()),
        "makersBuyIt": o.can_sell, "maxSize": o.max.map(|m| json!({ "amount": r(m, 6), "of": o.under_symbol })), "sellerGivesUp": give_up(o.put, o.strike, &o.under_symbol),
        "firmPrice": if !SELLING { "BTB shows prices only: options cannot be sold here" } else if v.firm { "build_option (Base) gets one for your wallet and size" } else { "needs a Bebop Options API key, so BTB shows this chain only" },
    });
    if is_stock(&o.underlying) {
        x["restricted"] = json!("The coin is a Coinbase tokenized stock: only for people in eligible places, not for US persons.");
    }
    x
}

fn chain_arg(a: &Map<String, Value>) -> Result<Option<i64>, ToolError> {
    let Some(c) = opt_str(a, "chain")?.filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("all")) else { return Ok(None) };
    if HEMI_LISTED && (c.eq_ignore_ascii_case("hemi") || c == HEMI.to_string()) {
        return Ok(Some(HEMI));
    }
    crate::lite::rpc_chain_id(&c).map(Some).ok_or_else(|| bad("chain is not one BTB knows"))
}
fn f(a: &Map<String, Value>, k: &str) -> Result<Option<f64>, ToolError> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => num(v).map(Some).ok_or_else(|| bad(format!("{k} must be a number"))),
    }
}

/// `options_markets`: every live option on every chain the venue lists.
pub async fn markets(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let chain = chain_arg(a)?;
    let want = opt_str(a, "underlying")?.map(|s| s.to_lowercase()).filter(|s| !s.is_empty());
    let put = match opt_str(a, "type")?.as_deref() { None | Some("" | "both") => None, Some("call") => Some(false), Some("put") => Some(true), _ => return Err(bad("type must be call or put")) };
    let sort = opt_str(a, "sort")?.unwrap_or_else(|| "yearly".into());
    if !["yearly", "expiry", "strike", "chance"].contains(&sort.as_str()) {
        return Err(bad("sort must be yearly, expiry, strike or chance"));
    }
    let (min_days, max_days, max_chance, min_yearly) = (f(a, "minDays")?, f(a, "maxDays")?, f(a, "maxChancePct")?, f(a, "minYearlyPct")?);
    let all = a.get("all").is_some_and(|x| x == true || x == "true");
    let itm = a.get("includeInTheMoney").is_some_and(|x| x == true || x == "true");
    let limit = f(a, "limit")?.unwrap_or(20.0).clamp(1.0, 100.0) as usize;
    let vs = venues(http).await;
    let known: Vec<String> = vs.iter().map(|v| label(v.chain)).collect();
    if let Some(c) = chain && !vs.iter().any(|v| v.chain == c) {
        return Err(ToolError(format!("No options are listed on {}. Chains with options: {}.", label(c), known.join(", "))));
    }
    let t = now();
    let mut not_read: Vec<Value> = vec![];
    let mut found: Vec<(Venue, Opt, Option<Arc<Prices>>)> = vec![];
    let mut coins: Vec<String> = vec![];
    let asked: Vec<&Venue> = vs.iter().filter(|v| chain.is_none_or(|c| c == v.chain)).collect();
    let lists = futures::future::join_all(asked.iter().map(|v| live(http, v))).await;
    for (v, l) in asked.into_iter().zip(lists) {
        let Some(l) = l else {
            not_read.push(json!({ "chain": label(v.chain), "what": "the option list did not answer" }));
            continue;
        };
        for o in l.iter().filter(|o| o.expiry > t) { if !coins.contains(&o.under_symbol) { coins.push(o.under_symbol.clone()); } }
        let mine: Vec<&Opt> = l.iter().filter(|o| o.expiry > t && (all || o.can_sell) && put.is_none_or(|p| p == o.put)
            && want.as_ref().is_none_or(|w| same_coin(w, &o.under_symbol) || *w == o.underlying)
            && min_days.is_none_or(|d| (o.expiry - t) as f64 >= d * 86400.0) && max_days.is_none_or(|d| (o.expiry - t) as f64 <= d * 86400.0)).collect();
        let mut unders: Vec<String> = mine.iter().map(|o| o.underlying.clone()).collect::<HashSet<_>>().into_iter().collect();
        unders.sort();
        let got: HashMap<String, Option<Arc<Prices>>> = futures::future::join_all(unders.iter().take(40).map(|u| async move { (u.clone(), prices(http, v, u).await) })).await.into_iter().collect();
        for u in unders.iter().filter(|u| got.get(*u).is_none_or(|p| p.is_none())) {
            let sym = mine.iter().find(|o| o.underlying == *u).map(|o| o.under_symbol.as_str()).unwrap_or("");
            not_read.push(json!({ "chain": label(v.chain), "what": format!("prices for {sym} did not answer") }));
        }
        found.extend(mine.into_iter().map(|o| (v.clone(), o.clone(), got.get(&o.underlying).cloned().flatten())));
    }
    if found.is_empty() && !not_read.is_empty() && chain.is_some() {
        return Err(ToolError("The option list did not answer. Try again in a minute.".into()));
    }
    let q = |x: &(Venue, Opt, Option<Arc<Prices>>)| x.2.as_ref().and_then(|p| p.by.get(&x.1.option).cloned());
    let in_money = |x: &(Venue, Opt, Option<Arc<Prices>>)| x.2.as_ref().and_then(|p| p.spot).is_some_and(|s| if x.1.put { x.1.strike > s } else { x.1.strike < s });
    let before = found.len();
    if !itm { found.retain(|x| !in_money(x)); }
    let hidden = before - found.len();
    if let Some(m) = max_chance { found.retain(|x| q(x).and_then(|q| q.chance).is_some_and(|c| c <= m)); }
    if let Some(m) = min_yearly { found.retain(|x| q(x).and_then(|q| q.yearly).is_some_and(|c| c >= m)); }
    let last = f64::INFINITY;
    found.sort_by(|x, y| match sort.as_str() {
        "expiry" => x.1.expiry.cmp(&y.1.expiry).then(x.1.strike.total_cmp(&y.1.strike)),
        "strike" => x.1.strike.total_cmp(&y.1.strike).then(x.1.expiry.cmp(&y.1.expiry)),
        "chance" => q(x).and_then(|q| q.chance).unwrap_or(last).total_cmp(&q(y).and_then(|q| q.chance).unwrap_or(last)),
        _ => q(y).and_then(|q| q.yearly).unwrap_or(-1.0).total_cmp(&q(x).and_then(|q| q.yearly).unwrap_or(-1.0)),
    });
    let priced_at = found.iter().filter_map(|x| x.2.as_ref().map(|p| p.at)).filter(|t| *t > 0).min();
    Ok(json!({
        "count": found.len(), "options": found.iter().take(limit).map(|(v, o, p)| row(v, o, p.as_deref(), t)).collect::<Vec<_>>(),
        "chains": known, "underlyings": coins, "pricesFrom": priced_at.map(day), "notRead": not_read,
        "hiddenInTheMoney": if itm { 0 } else { hidden },
        "how": "You sell the option: you lock the coin (call) or dollars (put) and get the premium at once, yours whatever happens. It can only be exercised in the hour after it ends. Then you take out what is left: your collateral, or what the buyer paid for it.",
        "yearly": "indicativeYearlyPct is the premium after the venue's fee over what you lock, simply scaled to a year. It does not repeat by itself and leaves out losses.",
        "notes": [INDICATIVE, "Which receipts get coins and which get dollars after exercise goes by who redeems first, so a seller may get a mix.", REGIONS, TRUST, "Not financial advice."],
        "source": "Greek (greek.fi) and Bebop public lists",
    }))
}

/// "ETH" also means WETH, and "BTC" any wrapped bitcoin.
fn same_coin(want: &str, sym: &str) -> bool {
    let s = sym.to_lowercase();
    want == s || want == "eth" && s == "weth" || want == "btc" && s.ends_with("btc")
}

// ---- a wallet's positions ----

async fn calls(http: &reqwest::Client, chain: i64, asks: &[(String, Vec<u8>)]) -> Vec<Option<Vec<u8>>> {
    if asks.is_empty() {
        return vec![];
    }
    if chain != HEMI || crate::rpcpool::chains().contains(&HEMI) {
        return crate::positions::mc(http, chain, asks).await;
    }
    let mut out = vec![];
    for part in asks.chunks(100) {
        let body: Vec<Value> = part.iter().enumerate().map(|(i, (to, d))| json!({ "jsonrpc": "2.0", "id": i, "method": "eth_call", "params": [{ "to": to, "data": format!("0x{}", d.iter().map(|b| format!("{b:02x}")).collect::<String>()) }, "latest"] })).collect();
        let mut got: Vec<Option<Vec<u8>>> = vec![None; part.len()];
        for node in HEMI_NODES {
            let Ok(a) = http.post(node).json(&body).timeout(Duration::from_secs(12)).send().await else { continue };
            let Ok(Value::Array(l)) = a.json::<Value>().await else { continue };
            for x in &l {
                if let (Some(i), Some(h)) = (x["id"].as_u64(), x["result"].as_str()) && let Some(g) = got.get_mut(i as usize) { *g = Some(unhex(h)); }
            }
            if got.iter().all(Option::is_some) { break; }
        }
        out.extend(got);
    }
    out
}
fn sel(sig: &str) -> Vec<u8> {
    unhex(&crate::launchpads::selector(sig))
}
fn ask1(sig: &str, a: T) -> Vec<u8> {
    unhex(&calldata(sig, &[a]))
}

/// Options of a chain somebody still has money in: receipts exist. Old ones that ended empty are never asked again.
async fn open(http: &reqwest::Client, v: &Venue) -> Option<Arc<Vec<Opt>>> {
    /// Every option ever listed, less the ended and empty ones, read whole once a day.
    static ALL: Kept<Vec<Opt>> = LazyLock::new(Default::default);
    if let Some(l) = kept(&OPEN, &v.slug, SUPPLY_EVERY) {
        return Some(l);
    }
    let past = match kept(&ALL, &v.slug, Duration::from_hours(24)) { Some(l) => l, None => Arc::new(list(http, v, true).await?) };
    let mut l: Vec<Opt> = past.to_vec();
    let have: HashSet<String> = l.iter().map(|o| o.option.clone()).collect();
    l.extend(live(http, v).await?.iter().filter(|o| !have.contains(&o.option)).cloned());
    l.truncate(MAX_ROWS);
    let asks: Vec<(String, Vec<u8>)> = l.iter().map(|o| (o.receipt.clone(), sel("totalSupply()"))).collect();
    let got = calls(http, v.chain, &asks).await;
    // An unanswered count is not an empty option.
    if got.iter().filter(|g| g.is_none()).count() * 50 > l.len() {
        return None;
    }
    let t = now();
    let held: Vec<bool> = got.iter().map(|g| g.as_ref().is_none_or(|b| b.len() < 32 || word(b, 0) > 0)).collect();
    let mut i = 0;
    let rest: Vec<Opt> = l.iter().filter(|o| { i += 1; held[i - 1] || o.deadline > t }).cloned().collect();
    // The day runs from the whole read, not from this pass.
    if kept(&ALL, &v.slug, Duration::from_hours(24)).is_none() {
        keep(&ALL, &v.slug, rest);
    }
    let live: Vec<Opt> = l.into_iter().zip(held).filter(|x| x.1).map(|x| x.0).collect();
    Some(keep(&OPEN, &v.slug, live))
}

/// The lists are long the first time: they are read once for everybody, in the background, and a caller waits `wait`.
async fn open_in(http: &reqwest::Client, v: &Venue, wait: Duration) -> Option<Arc<Vec<Opt>>> {
    if let Some(l) = kept(&OPEN, &v.slug, SUPPLY_EVERY) {
        return Some(l);
    }
    let (h, v) = (http.clone(), v.clone());
    let job = tokio::spawn(async move {
        let _one = ONE_AT_A_TIME.lock().await;
        open(&h, &v).await
    });
    tokio::time::timeout(wait, job).await.ok()?.ok()?
}

/// What a sold option is worth to its seller now, and how that is known. All per the whole position.
#[derive(Debug, PartialEq)]
struct Worth {
    usd: Option<f64>,
    how: &'static str,
    /// After exercise: dollars or coins the buyers paid, and collateral left.
    paid: f64,
    left: f64,
}

/// `size` in locked units; `paid_in` receipts whose collateral buyers already took; `mark` dollars per coin.
fn sold_worth(o: &Opt, size: f64, paid_in: f64, spot: Option<f64>, mark: Option<f64>, t: i64) -> Worth {
    let coins = if o.put { size / o.strike } else { size };
    if t > o.expiry {
        let took = paid_in.min(size);
        let (paid, left) = (if o.put { took / o.strike } else { took * o.strike }, size - took);
        let usd = if o.put { if paid > 0.0 { spot.map(|s| paid * s + left) } else { Some(left) } } else if left > 0.0 { spot.map(|s| paid + left * s) } else { Some(paid) };
        return Worth { usd, how: if t > o.deadline { "what redeeming gives now" } else { "the hour of exercise is still open, so this can change" }, paid, left };
    }
    let locked = if o.put { Some(size) } else { spot.map(|s| size * s) };
    let inner = spot.map(|s| if o.put { (o.strike - s).max(0.0) } else { (s - o.strike).max(0.0) } * coins);
    match (locked, mark.map(|m| m * coins), inner) {
        (Some(l), Some(m), _) => Worth { usd: Some((l - m).max(0.0)), how: "collateral less what the option is worth on the venue's list (an indication)", paid: 0.0, left: size },
        (Some(l), None, Some(i)) => Worth { usd: Some((l - i).max(0.0)), how: "collateral less what exercise would take at today's price; the time value of the option is not known", paid: 0.0, left: size },
        _ => Worth { usd: None, how: "no price", paid: 0.0, left: size },
    }
}

async fn read_chain(http: &reqwest::Client, v: &Venue, wallet: &str, wait: Duration) -> Result<Vec<Value>, String> {
    let l = open_in(http, v, wait).await.ok_or("the list of options could not be read yet")?;
    let asks: Vec<(String, Vec<u8>)> = l.iter().flat_map(|o| [&o.receipt, &o.option].map(|a| (a.clone(), ask1("balanceOf(address)", T::Addr(wallet.into()))))).collect();
    let got = calls(http, v.chain, &asks).await;
    let gaps = got.iter().filter(|g| g.as_ref().is_none_or(|b| b.len() < 32)).count();
    if gaps > 0 {
        return Err(format!("{gaps} balances could not be read"));
    }
    let bal = |i: usize| got[i].as_ref().map(|b| word(b, 0)).unwrap_or(0);
    let t = now();
    let mut out = vec![];
    for (i, o) in l.iter().enumerate() {
        let (sold, held) = (bal(i * 2), bal(i * 2 + 1));
        if sold == 0 && (held == 0 || t > o.deadline) { continue; }
        let p = prices(http, v, &o.underlying).await;
        let mut spot = p.as_ref().and_then(|p| p.spot);
        if spot.is_none() {
            let k = (v.chain, o.underlying.clone());
            spot = crate::portfolio::prices(http, std::slice::from_ref(&k)).await.get(&k).copied();
        }
        let mark = p.as_ref().and_then(|p| p.by.get(&o.option)).and_then(|q| q.mark);
        let base = json!({ "chainId": v.chain, "chain": label(v.chain), "kind": "option", "type": if o.put { "put" } else { "call" }, "underlying": { "symbol": o.under_symbol, "address": o.underlying },
            "strikeUsd": crate::pools::num(o.strike), "spotUsd": spot.map(|s| r(s, 4)), "expires": day(o.expiry), "expiresAt": o.expiry, "optionToken": o.option, "receiptToken": o.receipt, "symbol": o.symbol });
        if sold > 0 {
            let size = units(sold, o.dec);
            // Read only when it can matter: after the end.
            let paid_in = if t > o.expiry {
                match calls(http, v.chain, &[(o.receipt.clone(), sel("consBacked()"))]).await.pop().flatten().filter(|b| b.len() >= 32) { Some(b) => units(word(&b, 0), o.dec), None => return Err("what buyers paid could not be read".into()) }
            } else { 0.0 };
            let w = sold_worth(o, size, paid_in, spot, mark, t);
            let mut x = base.clone();
            let state = if t > o.deadline { "ended, ready to redeem" } else if t > o.expiry { "ended, buyers have one hour to exercise" } else { "open" };
            x["side"] = json!("sold");
            x["address"] = json!(o.receipt);
            x["name"] = json!(format!("Sold {} {} ${}, {}", o.under_symbol, if o.put { "put" } else { "call" }, text(o.strike), day(o.expiry)));
            x["amount"] = json!(text(size));
            x["locked"] = json!({ "amount": text(size), "symbol": o.locked_symbol });
            x["usd"] = w.usd.map(|u| r(u, 2)).unwrap_or(Value::Null);
            x["valuedBy"] = json!(w.how);
            x["state"] = json!(state);
            if t > o.expiry {
                let (got_sym, left_sym) = if o.put { (&o.under_symbol, &o.dollar_symbol) } else { (&o.dollar_symbol, &o.under_symbol) };
                x["redeem"] = json!({ "paidByBuyers": { "amount": text(w.paid), "symbol": got_sym }, "collateralBack": { "amount": text(w.left), "symbol": left_sym }, "with": if v.chain == BASE && t > o.deadline { json!("build_option with action redeem") } else { Value::Null } });
            } else {
                x["givesUp"] = json!(give_up(o.put, o.strike, &o.under_symbol));
            }
            out.push(x);
        }
        if held > 0 && t <= o.deadline {
            let size = units(held, o.dec);
            let coins = if o.put { size / o.strike } else { size };
            let inner = spot.map(|s| if o.put { (o.strike - s).max(0.0) } else { (s - o.strike).max(0.0) });
            let each = if t > o.expiry { inner } else { mark.or(inner) };
            let mut x = base;
            x["side"] = json!("held");
            x["address"] = json!(o.option);
            x["name"] = json!(format!("Holds {} {} ${}, {}", o.under_symbol, if o.put { "put" } else { "call" }, text(o.strike), day(o.expiry)));
            x["amount"] = json!(text(size));
            x["usd"] = each.map(|e| r(e * coins, 2)).unwrap_or(Value::Null);
            x["valuedBy"] = json!(if t > o.expiry { "what exercise gives at today's price" } else if mark.is_some() { "the venue's list price (an indication)" } else { "what exercise would give at today's price; time value not known" });
            x["deadline"] = json!(format!("Exercise only between {} and {}. After that it is worth nothing.", day(o.expiry), day(o.deadline)));
            out.push(x);
        }
    }
    Ok(out)
}

async fn read(http: &reqwest::Client, wallet: &str, only: Option<&HashSet<i64>>, wait: Duration) -> (Vec<Value>, Vec<(i64, String)>, Vec<String>) {
    let vs: Vec<Venue> = venues(http).await.into_iter().filter(|v| only.is_none_or(|o| o.contains(&v.chain))).collect();
    let all = futures::future::join_all(vs.iter().map(|v| read_chain(http, v, wallet, wait))).await;
    let (mut rows, mut gaps) = (vec![], vec![]);
    for (v, x) in vs.iter().zip(all) {
        match x { Ok(l) => rows.extend(l), Err(e) => gaps.push((v.chain, e)) }
    }
    (rows, gaps, vs.iter().map(|v| label(v.chain)).collect())
}

/// For wallet_portfolio: a short wait, and a chain whose list is not here yet is named as not read.
pub async fn held(http: &reqwest::Client, wallet: &str, only: Option<&HashSet<i64>>) -> Found {
    let (positions, gaps, _) = read(http, wallet, only, Duration::from_secs(8)).await;
    for (c, _) in gaps {
        crate::missed::note(c, "Greek options");
    }
    let (priced, bare): (Vec<Value>, Vec<Value>) = positions.into_iter().partition(|p| p["usd"].is_number());
    let mut out = Found { not_counted: bare.into_iter().map(|p| json!({ "chain": p["chain"], "what": p["name"] })).collect(), ..Default::default() };
    if !priced.is_empty() {
        out.groups.push(crate::extra::Group { protocol: "Greek".into(), slug: "greek".into(), category: "Options".into(), usd: priced.iter().filter_map(|p| p["usd"].as_f64()).sum(), positions: priced });
    }
    out
}

/// `option_positions`: options a wallet sold or holds.
pub async fn positions(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = crate::builders::wallet_arg(a)?.to_lowercase();
    let only = chain_arg(a)?.map(|c| HashSet::from([c]));
    let (rows, gaps, chains) = read(http, &wallet, only.as_ref(), Duration::from_secs(60)).await;
    if chains.is_empty() {
        return Err(ToolError("No options are listed on that chain.".into()));
    }
    if gaps.len() == chains.len() {
        return Err(ToolError(format!("Options could not be read: {}. Try again in a minute.", gaps[0].1)));
    }
    let known: f64 = rows.iter().filter_map(|x| x["usd"].as_f64()).sum();
    Ok(json!({ "wallet": wallet, "count": rows.len(), "usd": r(known, 2), "withoutPrice": rows.iter().filter(|x| x["usd"].is_null()).count(), "positions": rows, "chains": chains,
        "notRead": gaps.iter().map(|(c, e)| json!({ "chain": label(*c), "what": e })).collect::<Vec<_>>(),
        "notes": ["A sold option is held as a receipt token: whoever has it takes out the collateral, or what the buyer paid, after the end.", "The dollar is counted as $1.", "Not financial advice."] }))
}

// ---- selling and redeeming on Base ----

/// An option as its own contract states it, checked to come from the factory.
#[derive(Debug, Clone)]
struct Terms {
    option: String,
    receipt: String,
    locked: String,
    symbol: String,
    dec: u32,
    other: String,
    other_symbol: String,
    other_dec: u32,
    expiry: i64,
    deadline: i64,
    put: bool,
    strike: f64,
}

/// details(): one struct with two token structs inside.
fn read_details(b: &[u8]) -> Option<Terms> {
    if word(b, 0) != 32 { return None; }
    let b = b.get(32..)?;
    if b.len() < 9 * 32 { return None; }
    let token = |i: usize| -> Option<(String, String, u32)> {
        let t = b.get(word(b, i) as usize..)?;
        if t.len() < 4 * 32 { return None; }
        let s = t.get(word(t, 2) as usize..)?;
        if s.len() < 32 { return None; }
        let sym = s.get(32..32 + (word(s, 0) as usize).min(20))?;
        Some((word_addr(t, 0), String::from_utf8_lossy(sym).chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect(), u32::try_from(word(t, 3)).ok().filter(|d| *d <= 36)?))
    };
    let (locked, other) = (token(2)?, token(3)?);
    let raw = word(b, 5) as f64;
    let put = word(b, 6) == 1;
    if raw <= 0.0 { return None; }
    Some(Terms { option: word_addr(b, 0).to_lowercase(), receipt: word_addr(b, 1).to_lowercase(), locked: locked.0.to_lowercase(), symbol: locked.1, dec: locked.2, other: other.0.to_lowercase(), other_symbol: other.1, other_dec: other.2,
        expiry: word(b, 4) as i64, deadline: word(b, 8) as i64, put, strike: if put { 1e18 / raw } else { raw / 1e18 } })
}

async fn terms(http: &reqwest::Client, option: &str) -> Result<Terms, ToolError> {
    let no = || ToolError("That is not a Greek option on Base. Take optionToken from options_markets or option_positions.".into());
    // The factory answers along with it: when it does not, the node failed and nothing is known about the option.
    let silent = || ToolError("The option could not be read from Base right now. Try again.".into());
    let mut b = calls(http, BASE, &[(option.into(), sel("details()")), (FACTORY.into(), sel("feeBps()"))]).await;
    if b[1].is_none() { return Err(silent()); }
    // A receipt is what a seller holds, so its address is taken too.
    if b[0].as_ref().is_none_or(|x| x.len() < 320) && let Some(o) = calls(http, BASE, &[(option.into(), sel("option()"))]).await.pop().flatten().filter(|x| x.len() == 32) {
        b = calls(http, BASE, &[(word_addr(&o, 0), sel("details()"))]).await;
    }
    let t = b[0].as_ref().and_then(|b| read_details(b)).ok_or_else(no)?;
    let known = calls(http, BASE, &[
        (FACTORY.into(), ask1("receipts(address)", T::Addr(t.receipt.clone()))), (FACTORY_OLD.into(), ask1("receipts(address)", T::Addr(t.receipt.clone()))), (t.receipt.clone(), sel("option()")),
    ]).await;
    if known[0].is_none() || known[1].is_none() || known[2].is_none() { return Err(silent()); }
    let yes = |i: usize| known[i].as_ref().is_some_and(|b| b.len() >= 32 && word(b, 0) == 1);
    // A made up option can name a real receipt, so the receipt must name the option back.
    let pair = known[2].as_ref().is_some_and(|b| b.len() >= 32 && word_addr(b, 0).eq_ignore_ascii_case(&t.option));
    if !(yes(0) || yes(1)) || !pair { return Err(no()); }
    Ok(t)
}

/// A firm quote, read against what was asked. Every word of the call must be what we expect; none is taken on trust.
#[derive(Debug, PartialEq)]
struct Firm {
    premium: u128,
    expiry: i64,
    data: String,
}

fn check_quote(q: &Value, wallet: &str, option: &str, amount: u128, t: i64) -> Result<Firm, String> {
    let wrong = |w: &str| Err(format!("The venue's answer does not match what was asked ({w}), so it is not used."));
    let tx = &q["tx"];
    if !tx["to"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(SETTLEMENT)) { return wrong("contract"); }
    if !matches!(tx["value"].as_str(), None | Some("0" | "0x0" | "0x")) || tx["value"].is_number() && tx["value"].as_u64() != Some(0) { return wrong("coin sent"); }
    let data = tx["data"].as_str().unwrap_or("").to_lowercase();
    let Some(h) = data.strip_prefix("0x4dcebcba") else { return wrong("function") };
    if h.len() % 64 != 0 || h.len() < 17 * 64 || h.len() > 60 * 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) { return wrong("length"); }
    let w: Vec<&str> = (0..h.len() / 64).map(|i| &h[i * 64..i * 64 + 64]).collect();
    let is = |i: usize, a: &str| w[i] == format!("{:0>64}", a.trim_start_matches("0x").to_lowercase());
    let n = |i: usize| if w[i][..32].bytes().all(|b| b == b'0') { u128::from_str_radix(&w[i][32..], 16).ok() } else { None };
    if !is(1, wallet) { return wrong("wallet"); }
    if !is(8, wallet) { return wrong("who is paid"); }
    if !is(4, option) { return wrong("option"); }
    if !is(5, USDC_BASE) { return wrong("coin paid"); }
    if n(6) != Some(amount) || n(12) != Some(amount) { return wrong("size"); }
    if n(9) != Some(0) || n(10) != Some(0) { return wrong("commands"); }
    if n(11) != Some(13 * 32) || n(13) != Some(64) { return wrong("signature"); }
    let premium = match n(7) { Some(p) if p > 0 && p < u64::MAX as u128 => p, _ => return wrong("premium") };
    if q["premium"].as_str().and_then(|p| p.parse::<u128>().ok()) != Some(premium) { return wrong("premium"); }
    let expiry = match n(0) { Some(e) if e < i64::MAX as u128 => e as i64, _ => return wrong("time") };
    if expiry <= t { return Err("The price ran out before it could be checked. Try again.".into()); }
    Ok(Firm { premium, expiry, data })
}

fn quote_url(option: &str, amount: u128, wallet: &str) -> String {
    format!("{GREEK}/options/base/v1/quote?instrument={option}&amount={amount}&taker_address={wallet}")
}

/// The venue's refusal in our words.
fn refusal(code: u16, v: &Value) -> String {
    let said: String = v["error"]["message"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(160).collect();
    match (code, v["error"]["code"].as_str().unwrap_or("")) {
        (451, _) => format!("The venue gives no price to this place. {REGIONS}"),
        (403, _) => "The venue refuses this wallet.".into(),
        (429, _) => "The venue is asked too often right now. Wait a few seconds and try again.".into(),
        (_, "InactiveInstrument") => "The venue does not buy this option now. Pick one with makersBuyIt true.".into(),
        (_, "MaxSize") => "The size is more than the venue takes now. Try a smaller amount.".into(),
        _ => format!("The venue gave no price ({}).", if said.is_empty() { format!("answer {code}") } else { said }),
    }
}

/// Whether a dry run did what a sale does and nothing else: collateral out, premium in, receipts in.
fn sale_moved(net: &[(String, i128)], locked: &str, receipt: &str, amount: u128, premium: u128) -> bool {
    let mut want: HashMap<String, i128> = HashMap::new();
    *want.entry(locked.to_lowercase()).or_default() -= amount as i128;
    *want.entry(USDC_BASE.into()).or_default() += premium as i128;
    *want.entry(receipt.to_lowercase()).or_default() += amount as i128;
    let mut got: HashMap<String, i128> = HashMap::new();
    for (t, x) in net { *got.entry(t.to_lowercase()).or_default() += x; }
    want.retain(|_, x| *x != 0);
    got.retain(|_, x| *x != 0);
    want == got
}

async fn dry_sale(http: &reqwest::Client, wallet: &str, steps: &[(String, String)], locked: &str, receipt: &str, amount: u128, premium: u128) -> Result<Value, String> {
    let s: Vec<crate::sim::Step> = steps.iter().map(|(to, data)| crate::sim::Step { to, data, value: 0 }).collect();
    let (res, moved) = crate::sim::run(http, BASE, wallet, &s).await.ok_or("The dry run could not be done, so nothing is given to sign. Try again.")?;
    let sum = crate::sim::summary(&res);
    if sum["status"] != "passed" {
        return Err(format!("The dry run fails: {}.", sum["reason"].as_str().unwrap_or("no reason given")));
    }
    let net: Vec<(String, i128)> = moved.net.into_iter().collect();
    if !sale_moved(&net, locked, receipt, amount, premium) {
        return Err("The dry run moved something other than this sale should, so nothing is given to sign.".into());
    }
    Ok(sum)
}

const HOLD: &str = "0x4dcebcba";

/// `build_option`: sell a covered call or cash secured put, or redeem one that ended.
pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let wallet = crate::builders::wallet_arg(a)?.to_lowercase();
    if let Some(c) = chain_arg(a)? && c != BASE {
        return Err(ToolError(format!("Options can be signed on Base only. On {} a firm price needs a Bebop Options API key, which BTB does not have; options_markets still lists them.", label(c))));
    }
    let option = opt_str(a, "option")?.filter(|o| crate::launchpads::is_addr(o)).ok_or_else(|| bad("option is required: the optionToken address from options_markets"))?.to_lowercase();
    match opt_str(a, "action")?.as_deref() {
        None | Some("" | "sell") if SELLING => {}
        None | Some("" | "sell") => return Err(ToolError("BTB shows options but does not sell them. An option that ended can be redeemed with action redeem.".into())),
        Some("redeem") => return redeem(http, &wallet, &option).await,
        _ => return Err(bad("action must be sell or redeem")),
    }
    let t = terms(http, &option).await?;
    if t.expiry <= now() + 120 { return Err(ToolError(format!("This option ended on {}.", day(t.expiry)))); }
    // Only what we can price and pay for: dollars are native USDC, on one side.
    if (if t.put { &t.locked } else { &t.other }) != USDC_BASE { return Err(ToolError("This option does not settle in USDC, so BTB does not build it.".into())); }
    if crate::safe::is_safe(http, BASE, &wallet).await {
        return Err(ToolError("The firm price lives 60 seconds and a Safe takes longer to collect its signatures, so this cannot be sold from a Safe.".into()));
    }
    let coin = if t.put { &t.other_symbol } else { &t.symbol };
    let have = crate::builders::balance_of(http, BASE, &t.locked, &wallet).await?;
    let amt = opt_str(a, "amount")?.or_else(|| a.get("amount").filter(|x| x.is_number()).map(|x| x.to_string())).ok_or_else(|| bad(format!("amount is required: how much {} to lock, or max", t.symbol)))?;
    let raw = if amt == "max" { have } else { crate::builders::parse_units(&amt, t.dec)? };
    if have == 0 || raw > have {
        return Err(ToolError(format!("The wallet holds {} {} on Base and this locks {amt}. {}", text(units(have, t.dec)), t.symbol, if t.symbol == "WETH" { "ETH must be wrapped first (build_swap, ETH to WETH, no fee)." } else { "The venue gives a price only to a wallet that holds the collateral." })));
    }
    if raw == 0 { return Err(bad("amount must be above zero")); }
    let size = units(raw, t.dec);
    let coins = if t.put { size / t.strike } else { size };

    let url = quote_url(&t.option, raw, &wallet);
    let res = http.get(&url).timeout(Duration::from_secs(12)).send().await.map_err(|_| ToolError("The venue did not answer. Try again.".into()))?;
    let code = res.status().as_u16();
    let q: Value = res.json().await.unwrap_or(Value::Null);
    if code != 200 { return Err(ToolError(refusal(code, &q))); }
    let firm = check_quote(&q, &wallet, &t.option, raw, now()).map_err(ToolError)?;
    let prem = units(firm.premium, 6);
    if let Some(m) = f(a, "minPremium")? && prem < m {
        return Err(ToolError(format!("The premium is {} USDC now, under your minimum of {}.", text(prem), text(m))));
    }

    let perm = [(FACTORY.to_string(), unhex(&calldata("permissions(address,address)", &[T::Addr(wallet.clone()), T::Addr(SETTLEMENT.into())])))];
    let (allow, mask) = futures::join!(
        crate::builders::allowance(http, BASE, &t.locked, &wallet, FACTORY),
        calls(http, BASE, &perm)
    );
    let mut cs: Vec<Call> = vec![];
    let step = |to: &str, data: String, label: String| Call { to: to.into(), data, value: 0, gas: None, label };
    if allow? < raw {
        cs.push(step(&t.locked, crate::builders::approve_data(FACTORY, raw), format!("Approve exactly {} {} for the option factory", text(size), t.symbol)));
    }
    let permitted = mask[0].as_ref().is_some_and(|b| b.len() >= 32 && word(b, 0) & PERMS == PERMS);
    if !permitted {
        cs.push(step(FACTORY, calldata("addPermissions(address,uint256)", &[T::Addr(SETTLEMENT.into()), T::U(PERMS)]), "Let Bebop's settlement contract make and move your option tokens".into()));
    }
    let name = format!("{coin} {} ${}", if t.put { "put" } else { "call" }, text(t.strike));
    cs.push(step(SETTLEMENT, firm.data.clone(), format!("Sell the {name} option and get the premium")));
    let steps: Vec<(String, String)> = cs.iter().map(|c| (c.to.clone(), c.data.clone())).collect();
    let sim = dry_sale(http, &wallet, &steps, &t.locked, &t.receipt, raw, firm.premium).await.map_err(ToolError)?;
    // The link asks for its own price when it is signed: this one is for the dry run and is not handed out.
    if let Some(c) = cs.last_mut() { c.data = HOLD.into(); }

    let years = (t.expiry - now()) as f64 / 31_536_000.0;
    let spot = num(&q["spotPrice"]);
    let locked_usd = if t.put { Some(size) } else { spot.map(|s| s * size) };
    let title = format!("Sell {name}, ends {}", day(t.expiry));
    let mut warnings = vec![give_up(t.put, t.strike, coin), REGIONS.to_string(), TRUST.to_string()];
    if !permitted { warnings.push("The permission for Bebop's settlement contract stays until you take it back (setPermissions with 0 on the factory). It works only with trades you sign.".into()); }
    if is_stock(if t.put { &t.other } else { &t.locked }) { warnings.insert(0, "This is a Coinbase tokenized stock: only for people in eligible places, not for US persons.".into()); }
    let out = json!({
        "chainId": BASE, "wallet": wallet, "action": "sell", "title": title,
        "option": { "optionToken": t.option, "receiptToken": t.receipt, "type": if t.put { "put" } else { "call" }, "underlying": coin, "strikeUsd": r(t.strike, 6), "spotUsd": spot.map(|s| r(s, 4)), "expires": day(t.expiry), "exerciseUntil": day(t.deadline), "coins": text(coins) },
        "token": { "symbol": t.symbol, "address": t.locked }, "amount": text(size),
        "premium": { "amount": text(prem), "symbol": "USDC", "firmFor": "This wallet and size, about 60 seconds. The link asks again when it is signed and stops if the premium fell more than 1%.", "yearlyPct": locked_usd.filter(|_| years > 0.0).map(|l| r(prem / l / years * 100.0, 2)) },
        "sellerGivesUp": give_up(t.put, t.strike, coin),
        "atTheEnd": if t.put { format!("Over ${0}: you take back {1} USDC. Under ${0}: you may be paid in {coin}, up to {2} {coin}.", text(t.strike), text(size), text(coins)) } else { format!("Under ${0}: you take back {1} {coin}. Over ${0}: you may be paid in USDC, up to {2} USDC.", text(t.strike), text(size), text(size * t.strike)) },
        "btbFee": "No BTB fee", "simulation": sim, "transactions": crate::builders::tx_out(&cs, BASE, &wallet), "warnings": warnings,
        "notes": ["The last step has no price in it yet: the signer's own browser asks the venue for one, BTB checks it and runs it dry, then the wallet opens.", "The collateral is locked until the option ends. After that: build_option with action redeem.", "Nothing was signed or sent. Not financial advice."],
    });
    let sims: Vec<Option<Value>> = (0..cs.len()).map(|i| (i + 1 == cs.len()).then(|| out["simulation"].clone())).collect();
    let sw = json!({ "kind": "option", "ask": url, "option": t.option, "receipt": t.receipt, "locked": t.locked, "amount": raw.to_string(), "premium": firm.premium.to_string() });
    let mut out = crate::signlink::with_sign_link(out, &title, &wallet, &sims, Some(sw));
    if let Some(l) = out["preview"]["changes"].as_array_mut() {
        l.push(json!({ "label": "You get", "detail": "USDC on Base, at once", "amount": format!("+{} USDC", text(prem)), "tone": "in" }));
    }
    // Written here, so that the general wording ("pay") does not hide that the money is locked and what is given up.
    let (summary, warning) = (json!(format!("Lock {} {} until {} and get about {} USDC now.", text(size), t.symbol, day(t.expiry), text(prem))), json!(give_up(t.put, t.strike, coin)));
    out["summary"] = summary.clone();
    out["warning"] = warning.clone();
    if let Some(link) = out["signLink"].as_str() {
        crate::signlink::change(link, |p| {
            p["summary"] = summary.clone();
            p["warning"] = warning.clone();
            p["warnings"] = json!(warnings);
            p["money"] = json!([[t.symbol, -size, locked_usd], ["USDC", prem, prem]]);
        });
    }
    Ok(out)
}

async fn redeem(http: &reqwest::Client, wallet: &str, option: &str) -> Result<Value, ToolError> {
    let t = terms(http, option).await?;
    let have = crate::builders::balance_of(http, BASE, &t.receipt, wallet).await?;
    if have == 0 { return Err(ToolError("This wallet holds no receipts of that option.".into())); }
    if now() <= t.deadline { return Err(ToolError(format!("This option can be redeemed after {}.", day(t.deadline)))); }
    let title = format!("Redeem {} {} ${}", if t.put { &t.other_symbol } else { &t.symbol }, if t.put { "put" } else { "call" }, text(t.strike));
    let cs = [Call { to: t.receipt.clone(), data: calldata("redeem()", &[]), value: 0, gas: None, label: title.clone() }];
    let (res, moved) = crate::sim::run(http, BASE, wallet, &[crate::sim::Step { to: &cs[0].to, data: &cs[0].data, value: 0 }]).await.ok_or_else(|| ToolError("The dry run could not be done. Try again.".into()))?;
    let gets: Vec<(String, f64)> = moved.net.iter().filter(|x| *x.1 > 0).filter_map(|(a, x)| {
        let a = a.to_lowercase();
        if a == t.locked { Some((t.symbol.clone(), units(*x as u128, t.dec))) } else if a == t.other { Some((t.other_symbol.clone(), units(*x as u128, t.other_dec))) } else { None }
    }).collect();
    let sim = crate::sim::summary(&res);
    if sim["status"] == "passed" && gets.is_empty() {
        return Err(ToolError("Redeeming would burn the receipts and pay nothing (the amount is too small), so it is not built.".into()));
    }
    let out = json!({ "chainId": BASE, "wallet": wallet, "action": "redeem", "receiptToken": t.receipt, "optionToken": t.option, "receipts": text(units(have, t.dec)),
        "youGet": gets.iter().map(|(s, x)| json!({ "symbol": s, "amount": text(*x) })).collect::<Vec<_>>(), "btbFee": "No BTB fee", "simulation": sim, "transactions": crate::builders::tx_out(&cs, BASE, wallet),
        "notes": ["If buyers exercised, the first to redeem get what the buyers paid and later ones the collateral, so the mix can change until this confirms.", "Nothing was signed or sent. Not financial advice."] });
    let sims = [Some(out["simulation"].clone())];
    let mut out = crate::signlink::with_sign_link(out, &title, wallet, &sims, None);
    if let Some(l) = out["preview"]["changes"].as_array_mut() {
        for (s, x) in &gets { l.push(json!({ "label": "You get", "detail": format!("{s} on Base"), "amount": format!("+{} {s}", text(*x)), "tone": "in" })); }
    }
    Ok(out)
}

/// A sale's last step when it is signed: the quote the signer's browser got from the venue, checked and run dry.
/// The answer has the shape of a refreshed swap, so the sign page treats both alike.
pub async fn fresh(http: &reqwest::Client, plan: &Value, step: usize, quote: &Value) -> Result<Value, ToolError> {
    if !SELLING { return Err(ToolError("BTB does not sell options.".into())); }
    let sw = &plan["steps"][step.saturating_sub(1)]["swap"];
    let s = |k: &str| sw[k].as_str().unwrap_or("");
    if s("kind") != "option" { return Err(ToolError("This step is not an option sale.".into())); }
    let wallet = plan["wallet"].as_str().unwrap_or("").to_lowercase();
    let (amount, was) = match (s("amount").parse::<u128>(), s("premium").parse::<u128>()) { (Ok(a), Ok(p)) if a > 0 => (a, p), _ => return Err(ToolError("This link is not complete. Build it again.".into())) };
    if quote["error"].is_object() { return Err(ToolError(refusal(quote["status"].as_u64().unwrap_or(0) as u16, quote))); }
    let firm = check_quote(quote, &wallet, s("option"), amount, now()).map_err(ToolError)?;
    let mut steps: Vec<(String, String)> = plan["steps"].as_array().into_iter().flatten().take(step).map(|x| (x["to"].as_str().unwrap_or("").to_string(), x["data"].as_str().unwrap_or("0x").to_string())).collect();
    if let Some(l) = steps.last_mut() { *l = (SETTLEMENT.into(), firm.data.clone()); }
    dry_sale(http, &wallet, &steps, s("locked"), s("receipt"), amount, firm.premium).await.map_err(ToolError)?;
    Ok(json!({ "to": SETTLEMENT, "data": firm.data, "value": "0x0", "fresh": true, "quote": { "minReceived": text(units(firm.premium, 6)), "validUntil": firm.expiry }, "changed": fell(was, firm.premium) }))
}

fn fell(was: u128, is: u128) -> Option<String> {
    (is * 100 < was * 99).then(|| format!("The price moved: the premium is now {} USDC, not {}.", text(units(is, 6)), text(units(was, 6))))
}

/// The sign page's "you pay" and "you get" for a sale, whose last step has no price until it is signed.
pub fn money(plan: &Value) -> Option<Vec<(String, f64, Option<f64>)>> {
    Some(plan["money"].as_array()?.iter().filter_map(|x| Some((x[0].as_str()?.to_string(), x[1].as_f64()?, x[2].as_f64()))).collect())
}
pub fn is_sale(step: &Value) -> bool {
    step["swap"]["kind"] == "option"
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    let chain = "Ethereum or Base. Leave out for all.";
    vec![
        json!({ "name": "options_markets", "title": "Options: covered calls and cash secured puts",
            "description": "Live options of Greek and Bebop Options on every chain they list: coin, call or put, strike, end date, indicative premium and yearly rate, the most a maker takes, the option token address, and what the seller gives up. Prices are indications, never offers. Out of the money options that makers buy now, unless asked otherwise.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": chain }, "underlying": { "type": "string", "description": "Coin symbol (ETH, cbBTC, BTC) or token address." }, "type": { "type": "string", "enum": ["call", "put", "both"] },
                "minDays": { "type": "number", "description": "At least this many days left." }, "maxDays": { "type": "number", "description": "At most this many days left." },
                "maxChancePct": { "type": "number", "description": "Hide options more likely than this to be exercised (the list's own estimate)." }, "minYearlyPct": { "type": "number" },
                "includeInTheMoney": { "type": "boolean", "description": "Also options that would be exercised at today's price. Default false." }, "all": { "type": "boolean", "description": "Also options no maker buys now. Default false." },
                "sort": { "type": "string", "enum": ["yearly", "expiry", "strike", "chance"] }, "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Default 20." }
            } }, "annotations": read.clone() }),
        json!({ "name": "option_positions", "title": "A wallet's options",
            "description": "Greek options a wallet sold (its receipt tokens) or holds, on every chain they list: strike, end date, what is locked, value now and how it is known, and what can be redeemed after the end.",
            "inputSchema": { "type": "object", "properties": { "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" }, "chain": { "type": "string", "description": chain } }, "required": ["wallet"] }, "annotations": read.clone() }),
        json!({ "name": "build_option", "title": "Redeem an option that ended (unsigned)",
            "description": "On Base: redeem a sold option after it ended, for what buyers paid or the collateral back. Dry run and sign link. No BTB fee. BTB does not sell options. A wallet's options: option_positions.",
            "inputSchema": { "type": "object", "properties": {
                "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The wallet that signs." }, "option": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "optionToken from options_markets or option_positions." },
                "action": { "type": "string", "enum": ["redeem"], "description": "redeem: works from one hour after the end." }, "chain": { "type": "string", "description": "Base only." }
            }, "required": ["wallet", "option", "action"] }, "annotations": write.clone() }),
    ]
}

#[cfg(test)]
#[path = "options/tests.rs"]
mod tests;
