//! Tokens and swaps for agents: the LI.FI token catalog, KyberSwap quotes (through btb.finance's relay when
//! KyberSwap refuses the server), find_token and quote_swap. Ports of src/lib/kyberswap.ts and src/lib/mcp/tokens.ts,
//! with numbers printed the way JavaScript prints them, so both servers give the same answers.

use crate::lite::token_chain_id;
use crate::tools::{bad, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const BTB: &str = "0x88888888c90cd71b35830dabfd24743dbc135b51";
const NATIVE_ADDR: &str = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
pub const BTB_SWAP_FEE_BPS: u32 = 100;

pub fn kyber_slug(chain_id: i64) -> Option<&'static str> {
    Some(match chain_id {
        1 => "ethereum", 56 => "bsc", 137 => "polygon", 42161 => "arbitrum", 10 => "optimism", 8453 => "base", 43114 => "avalanche",
        59144 => "linea", 80094 => "berachain", 2020 => "ronin", 130 => "unichain", 999 => "hyperevm", 9745 => "plasma", 42793 => "etherlink",
        143 => "monad", 4326 => "megaeth", 4663 => "robinhood", 5042 => "arc",
        _ => return None,
    })
}
/// In chain id order, as JavaScript lists an object with number keys.
const KYBER_LIST: &str = "ethereum, optimism, bsc, unichain, polygon, monad, hyperevm, ronin, megaeth, robinhood, arc, base, plasma, arbitrum, etherlink, avalanche, linea, berachain";

pub fn native_symbol(chain_id: i64) -> &'static str {
    match chain_id {
        56 => "BNB", 100 => "xDAI", 137 => "POL", 43114 => "AVAX", 80094 => "BERA", 143 => "MON", 999 => "HYPE", 9745 => "XPL", 2020 => "RON",
        _ => "ETH",
    }
}

pub(crate) fn ds_chain(chain_id: i64) -> Option<&'static str> {
    Some(match chain_id {
        1 => "ethereum", 8453 => "base", 56 => "bsc", 100 => "gnosischain", 42161 => "arbitrum", 10 => "optimism", 137 => "polygon", 130 => "unichain",
        4663 => "robinhood", 43114 => "avalanche", 59144 => "linea",
        _ => return None,
    })
}

// ---- numbers as JavaScript's toLocaleString('en-US') prints them ----

fn group(int: &str) -> String {
    let (sign, digits) = int.strip_prefix('-').map_or(("", int), |d| ("-", d));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}
fn trim_join(s: &str) -> String {
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() { group(int) } else { format!("{}.{}", group(int), frac) }
}
/// toLocaleString('en-US', { maximumFractionDigits: d })
pub fn locale_frac(n: f64, d: usize) -> String {
    trim_join(&format!("{n:.d$}"))
}
/// toLocaleString('en-US', { maximumSignificantDigits: d })
pub fn locale_sig(n: f64, d: usize) -> String {
    if n == 0.0 || !n.is_finite() {
        return "0".into();
    }
    let mag = n.abs().log10().floor() as i32;
    let decimals = (d as i32 - 1 - mag).max(0) as usize;
    let rounded: f64 = format!("{n:.d$e}", d = d - 1).parse().unwrap_or(n);
    trim_join(&format!("{rounded:.decimals$}"))
}
pub fn r2(x: Option<f64>) -> Value {
    x.map(|v| crate::pools::num(crate::pools::js_round(v * 100.0) / 100.0)).unwrap_or(Value::Null)
}

// ---- the LI.FI token catalog: the list btb.finance's Swap screen shows ----

#[derive(Clone)]
pub struct CatToken {
    pub address: String,
    pub symbol: String,
    pub name: String,
    pub decimals: u32,
    pub price_usd: Option<f64>,
    pub verified: bool,
}

#[derive(Clone, Default)]
pub struct Catalog(Arc<Mutex<HashMap<i64, (Instant, Arc<Vec<CatToken>>)>>>);

impl Catalog {
    pub async fn list(&self, http: &reqwest::Client, chain_id: i64) -> Arc<Vec<CatToken>> {
        if let Some((at, l)) = self.0.lock().await.get(&chain_id) && at.elapsed() < Duration::from_hours(1) {
            return l.clone();
        }
        let mut out = Vec::new();
        if let Ok(r) = http.get(format!("https://li.quest/v1/tokens?chains={chain_id}")).timeout(Duration::from_secs(10)).send().await {
            if let Ok(b) = r.json::<Value>().await {
                for t in b["tokens"][chain_id.to_string()].as_array().into_iter().flatten() {
                    let (Some(a), Some(s), Some(d)) = (t["address"].as_str(), t["symbol"].as_str(), t["decimals"].as_u64()) else { continue };
                    if t["verificationStatus"].as_str() == Some("flagged") || s.is_empty() {
                        continue;
                    }
                    let p: f64 = t["priceUSD"].as_str().and_then(|x| x.parse().ok()).or_else(|| t["priceUSD"].as_f64()).unwrap_or(0.0);
                    out.push(CatToken {
                        address: a.to_lowercase(), symbol: s.to_string(), name: t["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(s).to_string(),
                        decimals: d as u32, price_usd: (p > 0.0).then_some(p), verified: t["verificationStatus"].as_str() == Some("verified"),
                    });
                }
            }
        }
        let l = Arc::new(out);
        if !l.is_empty() {
            self.0.lock().await.insert(chain_id, (Instant::now(), l.clone()));
        }
        l
    }

    /// The list held now, for a search box. A missing or old one is fetched behind, once at a time and at most once a
    /// minute when it fails; only the very first search waits a moment for the lists to arrive.
    async fn ready(&self, http: &reqwest::Client, chain_id: i64) -> Arc<Vec<CatToken>> {
        static BUSY: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<i64>>> = std::sync::LazyLock::new(Default::default);
        let (held, first) = { let l = self.0.lock().await; (l.get(&chain_id).cloned(), l.is_empty()) };
        if let Some((at, l)) = &held && at.elapsed() < Duration::from_hours(1) {
            return l.clone();
        }
        if BUSY.lock().unwrap().insert(chain_id) {
            let (me, http) = (self.clone(), http.clone());
            tokio::spawn(async move {
                if me.list(&http, chain_id).await.is_empty() {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                BUSY.lock().unwrap().remove(&chain_id);
            });
        }
        if let Some((_, l)) = held {
            return l;
        }
        for _ in 0..if first { 8 } else { 0 } {
            tokio::time::sleep(Duration::from_millis(150)).await;
            if let Some((_, l)) = self.0.lock().await.get(&chain_id) {
                return l.clone();
            }
        }
        Arc::default()
    }

    /// Fetches the lists a search box needs before the first letter is typed.
    pub fn warm(&self, http: &reqwest::Client) {
        let (me, http) = (self.clone(), http.clone());
        tokio::spawn(async move {
            futures::future::join_all(MAIN_CHAINS.iter().filter_map(|c| token_chain_id(c)).map(|id| me.ready(&http, id))).await;
        });
    }
}

// ---- chain reads ----

pub fn rpc_url(chain_id: i64) -> Option<&'static str> {
    crate::txstatus::rpc_for(chain_id)
}

pub async fn eth_call(http: &reqwest::Client, chain_id: i64, to: &str, data: &str, from: Option<&str>) -> Result<String, String> {
    let mut call = json!({ "to": to, "data": data });
    if let Some(f) = from {
        call["from"] = json!(f);
    }
    let r = crate::rpcpool::post(http, chain_id, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [call, "latest"] }), Duration::from_secs(12)).await?;
    if let Some(e) = r.get("error") {
        return Err(e["message"].as_str().unwrap_or("call reverted").to_string());
    }
    r["result"].as_str().map(String::from).ok_or_else(|| "no result".into())
}

pub fn decode_string(hex: &str) -> Option<String> {
    let h = hex.trim_prefix("0x");
    let bytes: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect();
    if bytes.len() >= 96 {
        let len = u128::from_str_radix(&h[64..128], 16).ok()? as usize;
        Some(String::from_utf8_lossy(&bytes[64..(64 + len).min(bytes.len())]).to_string())
    } else if !bytes.is_empty() {
        Some(String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_string())
    } else {
        None
    }
}

/// Symbol, decimals and USD price (src/lib/mcp/tokens.ts tokenMeta): native, then the catalog, then the contract.
pub async fn token_meta(http: &reqwest::Client, cat: &Catalog, chain_id: i64, token: &str) -> Result<(String, u32, Option<f64>), String> {
    let list = cat.list(http, chain_id).await;
    // The live on-chain price (prices.rs) when the token has a deep pool; the catalog's price otherwise.
    let live = |a: &str| crate::prices::usd_of(&[(chain_id, a.to_lowercase())]).into_values().next();
    if token.eq_ignore_ascii_case("ETH") {
        let eth = list.iter().find(|t| t.address == "0x0000000000000000000000000000000000000000" || t.address == NATIVE_ADDR);
        let weth = crate::tokens::wrapped_native(chain_id).and_then(live);
        return Ok((native_symbol(chain_id).to_string(), 18, weth.or(eth.and_then(|t| t.price_usd))));
    }
    if let Some(t) = list.iter().find(|t| t.address == token.to_lowercase()) {
        return Ok((t.symbol.clone(), t.decimals, live(&t.address).or(t.price_usd)));
    }
    let (sym, dec) = futures::join!(eth_call(http, chain_id, token, "0x95d89b41", None), eth_call(http, chain_id, token, "0x313ce567", None));
    let dec = dec.map(|h| u32::from_str_radix(h.trim_prefix("0x").trim_start_matches('0'), 16).unwrap_or(0))?;
    let symbol = sym.ok().and_then(|h| decode_string(&h)).unwrap_or_else(|| token[..8].to_string());
    // Not in the list: priced as the wallet tools price it. No price is a missing figure, not a reason to fail.
    let k = (chain_id, token.to_lowercase());
    let price = crate::missed::trial(crate::portfolio::prices(http, std::slice::from_ref(&k))).await.0.get(&k).copied();
    Ok((symbol, dec, price))
}

// ---- KyberSwap ----

pub struct Quote {
    pub amount_out: String,
    pub amount_out_formatted: String,
    pub amount_out_usd: f64,
    pub rate: f64,
    pub price_impact: f64,
    pub gas_usd: f64,
    pub route: String,
    pub route_summary: Value,
    pub router: String,
}

/// GET to KyberSwap; refused (403/451) server requests go again through btb.finance's /api/kyber relay.
pub async fn kyber_fetch(http: &reqwest::Client, path: &str, query: &str, body: Option<&Value>) -> Result<Value, String> {
    let url = format!("https://aggregator-api.kyberswap.com/{path}{}", if query.is_empty() { String::new() } else { format!("?{query}") });
    let relay_ready = std::env::var("KYBER_PROXY_URL").is_ok() && std::env::var("KYBER_PROXY_SECRET").is_ok();
    let direct = match body {
        Some(b) => http.post(&url).header("x-client-id", "btb-finance").json(b),
        None => http.get(&url).header("x-client-id", "btb-finance"),
    }
    .timeout(Duration::from_secs(15))
    .send()
    .await;
    // Some hosts are blocked by KyberSwap (403/451) or cannot reach it at all: both go through the relay.
    let blocked = match &direct {
        Ok(r) => matches!(r.status().as_u16(), 403 | 451),
        Err(_) => true,
    };
    let res = if blocked && relay_ready {
        http.post(std::env::var("KYBER_PROXY_URL").unwrap())
            .header("x-btb-relay-key", std::env::var("KYBER_PROXY_SECRET").unwrap())
            .json(&json!({ "path": path, "query": query, "body": body }))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| e.to_string())?
    } else {
        direct.map_err(|e| e.to_string())?
    };
    let code = res.status();
    let v: Value = res.json().await.map_err(|e| e.to_string())?;
    if !code.is_success() {
        return Err(format!("KyberSwap {}", code.as_u16()));
    }
    Ok(v)
}

/// Where the BTB swap fee goes.
pub fn fee_receiver() -> String {
    std::env::var("NEXT_PUBLIC_BTB_SWAP_FEE_RECEIVER").unwrap_or_else(|_| "0xfed2Ff614E0289D41937139730B49Ee158D02299".into())
}

tokio::task_local! { static AVOID: String; }

/// Runs `f` with swap routes that can be dry run on top of other steps: no market maker quotes (they are signed for one
/// moment), and none of the DEXes named in `avoid` (comma separated).
pub async fn steady<F: Future>(avoid: String, f: F) -> F::Output {
    AVOID.scope(avoid, f).await
}

pub async fn kyber_quote(http: &reqwest::Client, chain_id: i64, token_in: &str, token_out: &str, amount_in: &str, decimals_out: u32, decimals_in: u32, fee_bps: Option<u32>) -> Result<Quote, String> {
    let slug = kyber_slug(chain_id).ok_or_else(|| format!("KyberSwap is not configured for chain {chain_id}"))?;
    let addr = |t: &str| if t.eq_ignore_ascii_case("ETH") { NATIVE_ADDR.to_string() } else { t.to_string() };
    let mut q = format!("tokenIn={}&tokenOut={}&amountIn={amount_in}&saveGas=0&gasInclude=1", addr(token_in), addr(token_out));
    if let Ok(avoid) = AVOID.try_with(Clone::clone) {
        q.push_str("&excludeRFQSources=true");
        if !avoid.is_empty() { q.push_str(&format!("&excludedSources={}", urlencode(&avoid))); }
    }
    if let Some(bps) = fee_bps {
        let receiver = fee_receiver();
        q.push_str(&format!("&chargeFeeBy=currency_out&isInBps=true&feeAmount={bps}&feeReceiver={receiver}"));
    }
    let json = kyber_fetch(http, &format!("{slug}/api/v1/routes"), &q, None).await?;
    if json["code"].as_i64() != Some(0) {
        return Err(json["message"].as_str().unwrap_or("KyberSwap error").to_string());
    }
    let rs = json["data"]["routeSummary"].clone();
    let amount_out = rs["amountOut"].as_str().unwrap_or("0").to_string();
    let out_num = amount_out.parse::<f64>().unwrap_or(0.0) / 10f64.powi(decimals_out as i32);
    let in_num = rs["amountIn"].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) / 10f64.powi(decimals_in as i32);
    let mut paths: Vec<String> = Vec::new();
    for route in rs["route"].as_array().into_iter().flatten() {
        for pool in route.as_array().into_iter().flatten() {
            if let Some(ex) = pool["exchange"].as_str() && !paths.iter().any(|p| p == ex) {
                paths.push(ex.to_string());
            }
        }
    }
    let f = |k: &str| rs[k].as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| rs[k].as_f64()).unwrap_or(0.0);
    Ok(Quote {
        amount_out_formatted: if out_num > 0.0 && out_num < 0.001 { locale_sig(out_num, 4) } else { locale_frac(out_num, 6) },
        amount_out,
        amount_out_usd: f("amountOutUsd"),
        rate: if in_num > 0.0 { out_num / in_num } else { 0.0 },
        price_impact: f("priceImpact"),
        gas_usd: f("gasUsd"),
        route: if paths.is_empty() { "KyberSwap".into() } else { paths.into_iter().take(3).collect::<Vec<_>>().join(" · ") },
        router: json["data"]["routerAddress"].as_str().unwrap_or("").to_string(),
        route_summary: rs,
    })
}

// ---- find_token ----

fn is_addr(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Marks each match tradeable or not: whether KyberSwap finds a route selling one unit for the native coin.
async fn with_tradeable(http: &reqwest::Client, chain_id: i64, tokens: Vec<Value>) -> Vec<Value> {
    if kyber_slug(chain_id).is_none() {
        return tokens;
    }
    futures::future::join_all(tokens.into_iter().map(|mut t| async move {
        let addr = t["address"].as_str().unwrap_or("").to_string();
        if !is_addr(&addr) {
            return t;
        }
        let dec = t["decimals"].as_u64().unwrap_or(18) as u32;
        let one = format!("1{}", "0".repeat(dec as usize));
        let ok = tokio::time::timeout(Duration::from_secs(4), kyber_quote(http, chain_id, &addr, "ETH", &one, 18, dec, None)).await;
        if let Ok(r) = ok {
            let traded = r.map(|q| q.amount_out.trim_start_matches('0') != "").unwrap_or(false);
            t.as_object_mut().map(|m| m.insert("tradeable".into(), json!(traded)));
        }
        t
    }))
    .await
}

/// LI.FI's answer for one symbol or address on a chain, unless it is flagged.
async fn lifi_lookup(http: &reqwest::Client, chain_id: i64, q: &str) -> Option<Value> {
    let r = http.get(format!("https://li.quest/v1/token?chain={chain_id}&token={}", urlencode(q))).timeout(Duration::from_secs(5)).send().await.ok()?;
    let t: Value = r.error_for_status().ok()?.json().await.ok()?;
    let a = t["address"].as_str().unwrap_or("");
    if a.is_empty() || t["verificationStatus"].as_str() == Some("flagged") || a.trim_prefix("0x").chars().all(|c| c == '0') {
        return None;
    }
    let mut m = Map::new();
    m.insert("address".into(), json!(a.to_lowercase()));
    for k in ["symbol", "name", "decimals"] {
        if !t[k].is_null() {
            m.insert(k.into(), t[k].clone());
        }
    }
    let p: f64 = t["priceUSD"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    if p != 0.0 && p.is_finite() {
        m.insert("priceUsd".into(), json!(p));
    }
    if t["verificationStatus"].as_str() == Some("verified") {
        m.insert("verified".into(), json!(true));
    }
    m.insert("source".into(), json!("lifi"));
    Some(Value::Object(m))
}

/// The token with this symbol that the catalog misses, when its deepest pool holds more than that of any listed token.
/// `pools` is each token's address and the USD in its deepest live pool (prices.rs keeps pools of $50,000 and more).
fn bigger_unlisted<'a>(listed: &[&str], pools: &'a [(String, f64)]) -> Option<&'a str> {
    let (top, _) = pools.iter().max_by(|x, y| x.1.total_cmp(&y.1))?;
    (!listed.contains(&top.as_str())).then_some(top.as_str())
}

/// The answer of `find_one`, after a look for another token with this symbol and more money in its pools. The catalog can
/// hold only a copy (PEPE on Ethereum) or one of two projects that share a symbol (GMT on BNB). `by_name` is what the
/// single lookup says the symbol means, when it was asked already.
async fn with_unlisted(http: &reqwest::Client, chain_id: i64, q: &str, listed: &[String], by_name: Option<&str>, mut tokens: Vec<Value>) -> Value {
    let known: Vec<&str> = listed.iter().map(String::as_str).collect();
    let pools = pools_of(chain_id, q);
    let (mut note, mut ask) = (None, false);
    if let Some(other) = bigger_unlisted(&known, &pools) {
        let name = async { match by_name { Some(a) => Some(a.to_string()), None => lifi_lookup(http, chain_id, q).await.and_then(|t| t["address"].as_str().map(String::from)) } };
        let (name, found) = futures::join!(name, lifi_lookup(http, chain_id, other));
        if let Some(t) = found {
            tokens.insert(0, t);
            tokens.truncate(3);
            // Two signs for the same token settle it. Otherwise nobody can tell which one is meant.
            ask = name.as_deref() != Some(other);
            note = Some(if ask { "Different tokens use this symbol. Ask which one is meant, and use its address." } else { "Different tokens use this symbol. The first has the most money in its pools; compare the address with the project's website." });
        }
    } else if rivals(&known, &pools) {
        // Two listed tokens with real money behind both (Base has the old and the new AERO): the list order is no answer.
        ask = true;
        note = Some("Different tokens use this symbol, and more than one of them is widely traded. Ask which one is meant, and use its address.");
    }
    let mut out = json!({ "chainId": chain_id, "tokens": with_tradeable(http, chain_id, tokens).await });
    if let Some(n) = note {
        out["note"] = json!(n);
    }
    if ask {
        out["sharedSymbol"] = json!(true);
    }
    out
}

/// Whether a token the catalog does not list under this symbol holds more money than those it does (no request made
/// beyond the catalog itself).
pub async fn may_be_shared(http: &reqwest::Client, cat: &Catalog, chain_id: i64, symbol: &str) -> bool {
    let list = cat.list(http, chain_id).await;
    let listed: Vec<&str> = list.iter().filter(|t| t.symbol.eq_ignore_ascii_case(symbol)).map(|t| t.address.as_str()).collect();
    bigger_unlisted(&listed, &pools_of(chain_id, symbol)).is_some()
}

/// Whether two of the listed tokens under one symbol both have real money in their pools, or the first of the list is not
/// the one that has it: copies have next to nothing, and the list order alone is no answer.
fn rivals(listed: &[&str], pools: &[(String, f64)]) -> bool {
    let depth = |l: &str| pools.iter().filter(|(a, _)| a.eq_ignore_ascii_case(l)).map(|p| p.1).fold(0.0, f64::max);
    let d: Vec<f64> = listed.iter().map(|l| depth(l)).collect();
    d.iter().filter(|x| **x >= 100_000.0).count() > 1 || d.iter().skip(1).any(|x| *x >= 100_000.0 && *x > d[0])
}

/// Each token with this symbol on a chain, and the USD in its deepest live pool.
fn pools_of(chain_id: i64, symbol: &str) -> Vec<(String, f64)> {
    crate::prices::by_symbol(symbol).into_iter().filter(|(c, _, t)| *c == chain_id && t.live).map(|(_, a, t)| (a, t.pool_tvl)).collect()
}

/// Refuses a symbol that several tokens share (`find_one`), naming each address: a swap must not guess.
pub fn one_meaning(found: &Value, t: &str, chain: &str) -> Result<(), ToolError> {
    if found["sharedSymbol"] != true {
        return Ok(());
    }
    let list: Vec<String> = found["tokens"].as_array().into_iter().flatten().map(|x| format!("{} ({})", x["name"].as_str().unwrap_or("?"), x["address"].as_str().unwrap_or("?"))).collect();
    let on = found["chainId"].as_i64().map_or_else(|| chain.to_string(), |id| crate::portfolio::chain_label(id).to_string());
    Err(ToolError(format!("Different tokens on {on} use the symbol \"{t}\": {}. Ask which one is meant, then pass its address.", list.join(", "))))
}

/// How many letters differ (insert, delete or replace), for short names.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut left = i + 1;
        for (j, y) in b.iter().enumerate() {
            let v = (row[j] + usize::from(x != *y)).min(row[j + 1] + 1).min(left + 1);
            row[j] = left;
            left = v;
        }
        row[b.len()] = left;
    }
    row[b.len()]
}

/// How close a token's symbol is to what was typed; None when it is not close. "KIBBL" is one letter from KIBBLE.
fn closeness(typed: &str, symbol: &str) -> Option<usize> {
    let (t, s) = (typed.trim_start_matches('$').to_lowercase(), symbol.trim_start_matches('$').to_lowercase());
    let n = t.chars().count();
    if n < 3 || s.is_empty() || s.chars().count() > 30 { return None; }
    let d = distance(&t, &s);
    (d <= if n <= 5 { 1 } else { 2 }).then_some(d).or_else(|| s.starts_with(&t).then_some(3))
}

pub async fn find_one(http: &reqwest::Client, cat: &Catalog, query: &str, chain_in: &str) -> Result<Value, ToolError> {
    let q: String = query.trim().chars().take(80).collect();
    let chain_id = token_chain_id(chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    if q.is_empty() {
        return Err(ToolError("query is required.".into()));
    }
    let lower = q.to_lowercase();
    if lower == "btb" || lower == "btb finance" || lower == BTB {
        if chain_id != 1 {
            return Ok(json!({ "chainId": chain_id, "tokens": [], "note": "BTB Finance's BTB is only on Ethereum (chain 1). A BTB on this chain is a different token." }));
        }
        return Ok(json!({ "chainId": chain_id, "tokens": [{ "address": BTB, "symbol": "BTB", "name": "BTB Finance", "decimals": 18, "source": "btb" }] }));
    }
    if ["eth", "ether", "native"].contains(&lower.as_str()) || lower == native_symbol(chain_id).to_lowercase() {
        return Ok(json!({ "chainId": chain_id, "tokens": [{ "address": "ETH", "symbol": native_symbol(chain_id), "name": "Native coin", "decimals": 18, "source": "native", "note": "Use \"ETH\" as the token for the native coin in swaps." }] }));
    }
    // 1. The swap catalog, by exact symbol, name or address; verified first.
    let list = cat.list(http, chain_id).await;
    let mut exact: Vec<&CatToken> = list.iter().filter(|t| t.address == lower || t.symbol.to_lowercase() == lower || t.name.to_lowercase() == lower).collect();
    // Address or exact symbol before a name match, verified before not.
    exact.sort_by_key(|t| (!(t.address == lower || t.symbol.to_lowercase() == lower), !t.verified));
    if !exact.is_empty() {
        let tokens: Vec<Value> = exact
            .iter()
            .take(3)
            .map(|t| {
                let mut m = Map::new();
                m.insert("address".into(), json!(t.address));
                m.insert("symbol".into(), json!(t.symbol));
                m.insert("name".into(), json!(t.name));
                m.insert("decimals".into(), json!(t.decimals));
                if let Some(p) = crate::prices::usd_of(&[(chain_id, t.address.clone())]).into_values().next().or(t.price_usd) {
                    m.insert("priceUsd".into(), json!(p));
                }
                m.insert("verified".into(), json!(t.verified));
                m.insert("source".into(), json!("catalog"));
                Value::Object(m)
            })
            .collect();
        let listed: Vec<String> = exact.iter().map(|t| t.address.clone()).collect();
        return Ok(with_unlisted(http, chain_id, &q, &listed, None, tokens).await);
    }
    // 2. LI.FI's single lookup.
    if let Some(t) = lifi_lookup(http, chain_id, &q).await {
        let a = t["address"].as_str().unwrap_or("").to_string();
        return Ok(with_unlisted(http, chain_id, &q, std::slice::from_ref(&a), Some(&a), vec![t]).await);
    }
    // Names close to it, only ever offered as a question: (letters off, liquidity, the token).
    let mut close: Vec<(usize, f64, Value)> = if is_addr(&lower) { vec![] } else {
        list.iter().filter_map(|t| closeness(&lower, &t.symbol).map(|d| (d, if t.verified { 1e12 } else { 1e6 }, json!({ "address": t.address, "symbol": t.symbol, "name": t.name, "verified": t.verified })))).collect()
    };
    // 3. DEX Screener: anything trading on a DEX, most liquid first.
    if let Some(ds) = ds_chain(chain_id) {
        if let Ok(r) = http.get(format!("https://api.dexscreener.com/latest/dex/search?q={}", urlencode(&q))).header("user-agent", "curl/8.4.0").timeout(Duration::from_secs(6)).send().await {
            if let Ok(d) = r.json::<Value>().await {
                let mut found: indexmap::IndexMap<String, (String, String, f64, Option<f64>)> = indexmap::IndexMap::new();
                for p in d["pairs"].as_array().into_iter().flatten() {
                    if p["chainId"].as_str() != Some(ds) {
                        continue;
                    }
                    for (side, price) in [(&p["baseToken"], p["priceUsd"].as_str()), (&p["quoteToken"], None)] {
                        let Some(a) = side["address"].as_str() else { continue };
                        let (sym, name) = (side["symbol"].as_str().unwrap_or(""), side["name"].as_str().unwrap_or(""));
                        if !(sym.to_lowercase() == lower || name.to_lowercase() == lower || a.to_lowercase() == lower) {
                            let liq = p["liquidity"]["usd"].as_f64().unwrap_or(0.0);
                            // Copies with almost no market are not offered.
                            if liq >= 5_000.0 && !is_addr(&lower) && let Some(d) = closeness(&lower, sym) {
                                close.push((d, liq, json!({ "address": a.to_lowercase(), "symbol": sym, "name": name, "liquidityUsd": liq.round() })));
                            }
                            continue;
                        }
                        let e = found.entry(a.to_lowercase()).or_insert((sym.to_string(), name.to_string(), 0.0, None));
                        e.2 += p["liquidity"]["usd"].as_f64().unwrap_or(0.0);
                        if e.3.is_none() {
                            e.3 = price.and_then(|x| x.parse::<f64>().ok()).filter(|x| *x != 0.0);
                        }
                    }
                }
                let mut rows: Vec<(String, (String, String, f64, Option<f64>))> = found.into_iter().collect();
                rows.sort_by(|a, b| b.1 .2.partial_cmp(&a.1 .2).unwrap_or(std::cmp::Ordering::Equal));
                let tokens: Vec<Value> = rows
                    .into_iter()
                    .take(3)
                    .map(|(a, (sym, name, liq, price))| {
                        let mut m = Map::new();
                        m.insert("address".into(), json!(a));
                        m.insert("symbol".into(), json!(sym));
                        m.insert("name".into(), json!(name));
                        m.insert("liquidityUsd".into(), crate::pools::num(crate::pools::js_round(liq)));
                        if let Some(p) = price {
                            m.insert("priceUsd".into(), json!(p));
                        }
                        m.insert("source".into(), json!("dexscreener"));
                        Value::Object(m)
                    })
                    .collect();
                if !tokens.is_empty() {
                    return Ok(json!({ "chainId": chain_id, "tokens": with_tradeable(http, chain_id, tokens).await, "note": "Not in the swap catalog: the most liquid match is first; copies with tiny liquidity may be fakes." }));
                }
            }
        }
    }
    close.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
    let mut seen = std::collections::HashSet::new();
    close.retain(|c| seen.insert(c.2["address"].as_str().unwrap_or("").to_string()));
    let close: Vec<Value> = close.into_iter().take(3).map(|c| c.2).collect();
    if !close.is_empty() {
        let names: Vec<String> = close.iter().map(|c| format!("{} ({})", c["symbol"].as_str().unwrap_or("?"), c["address"].as_str().unwrap_or("?"))).collect();
        return Ok(json!({ "chainId": chain_id, "tokens": [], "didYouMean": close, "note": format!("No token \"{q}\" on this chain. Close names: {}. Ask the person which one they mean before using it.", names.join(", ")) }));
    }
    Ok(json!({ "chainId": chain_id, "tokens": [], "note": format!("No token \"{q}\" found on chain {chain_id}. Do not guess an address; ask for the contract address.") }))
}

pub(crate) fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// How well a token fits what is typed so far, or None. The match counts, and so does the money in its pools: a copy with
/// the exact name and nothing behind it must not come before the real one.
fn suggest_score(symbol: &str, name: &str, exact_address: bool, verified: bool, depth_usd: f64, q: &str) -> Option<f64> {
    let (sym, name) = (symbol.trim_start_matches('$').to_lowercase(), name.to_lowercase());
    let fit = if exact_address {
        20.0
    } else if sym == q {
        3.0
    } else if sym.starts_with(q) {
        1.5
    } else if name.starts_with(q) || name.split_whitespace().any(|w| w.starts_with(q)) {
        0.0
    } else {
        return None;
    };
    Some(fit + if verified { 1.0 } else { 0.0 } + depth_usd.max(1.0).log10() - (sym.len() as f64).min(30.0) / 100.0)
}

/// Tokens for a search box, while the person types: from the catalogs held in memory, on every main chain and Solana.
/// `depth` is the USD in the pools of each token, by (chain id, address).
async fn suggest(http: &reqwest::Client, cat: &Catalog, query: &str, snap: &crate::snapshot::Snapshot) -> Value {
    let q = query.trim().trim_start_matches('$').to_lowercase();
    let mut depth: HashMap<(i64, String), f64> = HashMap::new();
    // The catalogs miss some large tokens (PEPE on Ethereum), so the tokens of our own pools are searched too.
    let mut pooled: HashMap<(i64, String), &str> = HashMap::new();
    for p in &snap.pools {
        let Some(id) = crate::pools::chain_id_of(p).filter(|c| *c != crate::sui::CHAIN_ID) else { continue }; // no swaps on Sui here
        let mut names = p.pair.split(['-', '/']).map(str::trim);
        for t in p.underlying_tokens.as_deref().unwrap_or(&[]) {
            let key = (id, t.to_lowercase());
            if let Some(n) = names.next().filter(|n| suggest_score(n, n, *t == q, false, 0.0, &q).is_some()) {
                pooled.entry(key.clone()).or_insert(n);
            }
            *depth.entry(key).or_default() += p.tvl_usd.unwrap_or(0.0);
        }
    }
    let lists = futures::future::join_all(MAIN_CHAINS.iter().map(|c| async move { let id = token_chain_id(c).unwrap_or(0); (*c, id, cat.ready(http, id).await) }));
    let (lists, sol) = futures::join!(lists, crate::jup::search_soon(http, query.trim()));
    let more = sol.is_none();
    let sol = sol.unwrap_or_default();
    let mut hits: Vec<(f64, Value)> = Vec::new();
    for (chain, id, list) in &lists {
        for t in list.iter() {
            let score = |d: f64| suggest_score(&t.symbol, &t.name, t.address == q, t.verified, d, &q);
            if score(0.0).is_none() {
                continue;
            }
            let key = (*id, t.address.to_lowercase());
            pooled.remove(&key);
            let d = depth.get(&key).copied().unwrap_or(0.0);
            if let Some(sc) = score(d) {
                hits.push((sc, json!({ "chain": chain, "chainId": id, "address": t.address, "symbol": t.symbol, "name": t.name, "priceUsd": t.price_usd, "verified": t.verified, "logo": crate::logos::token_logo_path(*id, &t.address) })));
            }
        }
    }
    for ((id, a), sym) in &pooled {
        let Some((chain, _, _)) = lists.iter().find(|l| l.1 == *id) else { continue };
        let d = depth.get(&(*id, a.clone())).copied().unwrap_or(0.0);
        if a != BTB && d >= 100_000.0 && let Some(sc) = suggest_score(sym, sym, *a == q, false, d, &q) {
            hits.push((sc, json!({ "chain": chain, "chainId": id, "address": a, "symbol": sym, "name": sym, "priceUsd": null, "verified": false, "logo": crate::logos::token_logo_path(*id, a) })));
        }
    }
    if q == "btb" || q == BTB {
        hits.push((99.0, json!({ "chain": "ethereum", "chainId": 1, "address": BTB, "symbol": "BTB", "name": "BTB Finance", "priceUsd": null, "verified": true, "logo": crate::logos::token_logo_path(1, BTB) })));
    }
    for t in sol.iter().take(12) {
        let (sym, name, liq, ok) = (t["symbol"].as_str().unwrap_or(""), t["name"].as_str().unwrap_or(""), t["liquidity"].as_f64().unwrap_or(0.0), t["isVerified"] == true);
        let same = t["id"].as_str() == Some(query.trim());
        if let Some(sc) = suggest_score(sym, name, same, ok, liq, &q).filter(|_| same || ok || liq >= 50_000.0) {
            let mut b = crate::jup::brief(t);
            b["chain"] = json!("solana");
            hits.push((sc, b));
        }
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    json!({ "query": query, "tokens": hits.into_iter().take(12).map(|h| h.1).collect::<Vec<_>>(), "more": more })
}

const MAIN_CHAINS: [&str; 8] = ["ethereum", "base", "bnb", "arbitrum", "optimism", "polygon", "unichain", "robinhood"];

pub async fn find_token(a: &Map<String, Value>, http: &reqwest::Client, cat: &Catalog, snap: &crate::snapshot::Snapshot) -> Result<Value, ToolError> {
    let query = opt_str(a, "query")?.ok_or_else(|| bad("query is required"))?;
    if a.get("quick").and_then(Value::as_bool) == Some(true) {
        return Ok(suggest(http, cat, &query, snap).await);
    }
    if let Some(chain) = opt_str(a, "chain")? {
        return find_one(http, cat, &query, &chain).await;
    }
    // Every main chain in one call: where a token lives is often the question.
    let chains = MAIN_CHAINS;
    let found = futures::future::join_all(chains.iter().map(|c| find_one(http, cat, &query, c))).await;
    let mut close: Vec<Value> = vec![];
    let hits: Vec<Value> = found
        .into_iter()
        .filter_map(|f| f.ok())
        .filter(|f| if f["tokens"].as_array().is_some_and(|t| !t.is_empty()) { true } else { if f["didYouMean"].is_array() { close.push(json!({ "chainId": f["chainId"], "tokens": f["didYouMean"] })); } false })
        .map(|f| {
            let mut m = Map::new();
            m.insert("chainId".into(), f["chainId"].clone());
            m.insert("tokens".into(), f["tokens"].clone());
            if let Some(n) = f["note"].as_str().filter(|n| !n.is_empty()) {
                m.insert("note".into(), json!(n));
            }
            Value::Object(m)
        })
        .collect();
    let mut out = Map::new();
    out.insert("query".into(), json!(query));
    let empty = hits.is_empty();
    out.insert("chains".into(), Value::Array(hits));
    if empty && !close.is_empty() {
        out.insert("didYouMean".into(), Value::Array(close));
        out.insert("note".into(), json!(format!("No token \"{query}\" by that exact name. didYouMean lists close names per chain: ask the person which one they mean before using it.")));
    } else if empty {
        out.insert("note".into(), json!(format!("No token \"{query}\" on {}. Ask for the contract address and chain.", chains.join(", "))));
    }
    Ok(Value::Object(out))
}

/// The issuer's own coin where another widely traded one uses the same symbol: a swap to dollars must not stop there.
/// Robinhood Chain: Global Dollar (0x0a3b... calls itself "Paxos USDG"). Polygon: Circle's USDC, not the bridged one.
pub(crate) fn official(chain_id: i64, symbol: &str) -> Option<&'static str> {
    match (chain_id, symbol.trim_start_matches('$').to_uppercase().as_str()) {
        (4663, "USDG") => Some("0x5fc5360d0400a0fd4f2af552add042d716f1d168"),
        (137, "USDC") => Some("0x3c499c542cef5e3811e1192ce70d8cc03d5c3359"),
        _ => None,
    }
}

#[test]
fn a_shared_dollar_symbol_means_the_issuers_coin() {
    assert_eq!(official(4663, "usdg"), Some("0x5fc5360d0400a0fd4f2af552add042d716f1d168"));
    assert_eq!(official(137, "$USDC"), Some("0x3c499c542cef5e3811e1192ce70d8cc03d5c3359"));
    assert!(official(1, "USDC").is_none() && official(4663, "AAPL").is_none());
}

/// A token as the swap tools take it: "ETH" (native) and 0x addresses as given, a symbol looked up on the chain
/// (find_token) when exactly that symbol is listed there.
pub async fn resolve_token(http: &reqwest::Client, cat: &Catalog, t: &str, chain: &str) -> Result<String, ToolError> {
    let t = t.trim();
    if is_addr(t) || matches!(t.to_lowercase().as_str(), "eth" | "bnb" | "native" | "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee") {
        return Ok(t.to_string());
    }
    // Robinhood Chain's dollar stablecoin is USDG; there is no USDC there. The quote names USDG, so the swap shows it.
    let robinhood = crate::lite::rpc_chain_id(chain) == Some(4663);
    let t = if robinhood && matches!(t.trim_start_matches('$').to_lowercase().as_str(), "usdc" | "usd" | "usdt") { "USDG" } else { t };
    if let Some(a) = crate::lite::rpc_chain_id(chain).and_then(|id| official(id, t)) {
        return Ok(a.into());
    }
    let found = find_one(http, cat, t, chain).await?;
    one_meaning(&found, t, chain)?;
    let want = t.trim_start_matches('$');
    let matches: Vec<&Value> = found["tokens"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["symbol"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(want)))
        .collect();
    matches
        .iter()
        .find(|x| x["tradeable"].as_bool() == Some(true))
        .or_else(|| matches.first())
        .and_then(|x| x["address"].as_str().map(String::from))
        .ok_or_else(|| ToolError(match found["didYouMean"].as_array() {
            Some(_) => found["note"].as_str().unwrap_or("").to_string(),
            None => format!("No token \"{t}\" on {chain}. Use find_token, or pass the token address."),
        }))
}

// ---- quote_swap ----

pub async fn quote_swap(a: &Map<String, Value>, http: &reqwest::Client, cat: &Catalog) -> Result<Value, ToolError> {
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let token_in = opt_str(a, "tokenIn")?.ok_or_else(|| bad("tokenIn is required"))?;
    let token_out = opt_str(a, "tokenOut")?.ok_or_else(|| bad("tokenOut is required"))?;
    let (token_in, token_out) = futures::join!(resolve_token(http, cat, &token_in, &chain_in), resolve_token(http, cat, &token_out, &chain_in));
    let (token_in, token_out) = (token_in?, token_out?);
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let chain_id = token_chain_id(&chain_in).filter(|c| kyber_slug(*c).is_some()).ok_or_else(|| ToolError(format!("Swaps are not available on \"{chain_in}\". Chains: {KYBER_LIST}.")))?;
    let ok_token = |t: &str| t.eq_ignore_ascii_case("ETH") || is_addr(t);
    if !ok_token(&token_in) || !ok_token(&token_out) {
        return Err(ToolError("tokenIn and tokenOut must be \"ETH\" (the native coin) or a token address from find_token.".into()));
    }
    let decimal = amount.split_once('.').map_or(amount.chars().all(|c| c.is_ascii_digit()) && !amount.is_empty(), |(i, f)| !i.is_empty() && !f.is_empty() && (i.to_owned() + f).chars().all(|c| c.is_ascii_digit()));
    if !decimal {
        return Err(ToolError("amount must be a plain number of whole units, e.g. \"1\" or \"0.25\".".into()));
    }
    let (inm, outm) = futures::join!(token_meta(http, cat, chain_id, &token_in), token_meta(http, cat, chain_id, &token_out));
    let (in_sym, in_dec, in_price) = inm.map_err(ToolError)?;
    let (out_sym, out_dec, out_price) = outm.map_err(ToolError)?;
    let raw = to_base_units(&amount, in_dec);
    let tin = if token_in.eq_ignore_ascii_case("ETH") { "ETH" } else { &token_in };
    let tout = if token_out.eq_ignore_ascii_case("ETH") { "ETH" } else { &token_out };
    let q = kyber_quote(http, chain_id, tin, tout, &raw, out_dec, in_dec, Some(BTB_SWAP_FEE_BPS)).await.map_err(ToolError)?;
    let out_num = q.amount_out.parse::<f64>().unwrap_or(0.0) / 10f64.powi(out_dec as i32);
    let sell_usd = in_price.map(|p| amount.parse::<f64>().unwrap_or(0.0) * p);
    let get_usd = out_price.map(|p| out_num * p).or(Some(q.amount_out_usd).filter(|x| *x != 0.0));
    let loss = match (sell_usd, get_usd) {
        (Some(s), Some(g)) if s != 0.0 && g != 0.0 => Some(crate::pools::js_round((1.0 - g / s) * 1000.0) / 10.0),
        _ => None,
    };
    // Price impact: what the trade loses against market prices, leaving out the 1% BTB fee. KyberSwap's own
    // figure is often 0, so it is the fallback only.
    let impact = match (sell_usd, get_usd) {
        (Some(s), Some(g)) if s != 0.0 && g != 0.0 => (crate::pools::js_round((1.0 - g / (1.0 - BTB_SWAP_FEE_BPS as f64 / 10_000.0) / s) * 1000.0) / 10.0).max(0.0),
        _ => q.price_impact,
    };
    let mut price = Map::new();
    price.insert(in_sym.clone(), in_price.map(|x| json!(x)).unwrap_or(Value::Null));
    price.insert(out_sym.clone(), out_price.map(|x| json!(x)).unwrap_or(Value::Null));
    let mut out = Map::new();
    out.insert("chainId".into(), json!(chain_id));
    out.insert("sell".into(), json!({ "amount": amount, "symbol": in_sym, "usd": r2(sell_usd) }));
    out.insert("get".into(), json!({ "amount": q.amount_out_formatted, "amountExact": crate::lite::format_units(&q.amount_out, out_dec as usize), "symbol": out_sym, "usd": r2(get_usd) }));
    out.insert("rate".into(), json!(format!("1 {in_sym} = {} {out_sym}", locale_sig(q.rate, 6))));
    out.insert("priceUsd".into(), Value::Object(price));
    out.insert("priceImpactPct".into(), crate::pools::num(impact));
    out.insert("btbFeePct".into(), json!(BTB_SWAP_FEE_BPS as f64 / 100.0));
    out.insert("gasUsd".into(), r2(Some(q.gas_usd)));
    out.insert("route".into(), json!(q.route));
    if impact > 4.0 {
        out.insert("warning".into(), json!(format!("Price impact {}% (about {}% less than the market value of what is sold, with the 1% fee): the pool is thin for this size. Suggest a smaller amount.", crate::pools::num_text(impact), crate::pools::num_text(loss.unwrap_or(impact)))));
    }
    out.insert("note".into(), json!("After the 1% BTB fee (shared with BTB users every Friday). Quotes move with the market. This is only a price: to swap for a person, call build_swap with their wallet and give them its signLink."));
    out.insert("swapLink".into(), json!(format!("https://btb.finance/swap?chain={chain_id}&from={token_in}&to={token_out}&amount={amount}")));
    Ok(Value::Object(out))
}

/// "1.5" with 6 decimals → "1500000" (viem parseUnits, truncating extra digits).
pub fn to_base_units(amount: &str, decimals: u32) -> String {
    let (int, frac) = amount.split_once('.').unwrap_or((amount, ""));
    let mut frac: String = frac.chars().take(decimals as usize).collect();
    while frac.len() < decimals as usize {
        frac.push('0');
    }
    let s = format!("{int}{frac}").trim_start_matches('0').to_string();
    if s.is_empty() { "0".into() } else { s }
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "find_token",
            "title": "Find a token address",
            "description": "A token's contract address on one chain, by symbol, name or address, with decimals and USD price: first the swap catalog btb.finance uses (verified tokens first), then any token trading on a DEX (most liquid first). Use it before quoting, swapping or reading a balance; never write a token address from memory. \"ETH\" is the native coin. With chain \"solana\" it searches Jupiter's token list (mint addresses, verified first).",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Symbol, name or address, e.g. \"USDC\", \"ezETH\", \"PONS\"." },
                "chain": { "type": "string", "description": "Chain name or id, e.g. \"base\", \"ethereum\", \"bnb\", \"robinhood\", 8453. Omit to search every main chain at once." },
                "quick": { "type": "boolean", "description": "For a search box: tokens on every main chain and Solana that start with the text typed so far, one flat list, from memory, without the check that each can be traded. more true: Solana is still answering, ask again in a second." }
            }, "required": ["query"] },
            "annotations": read,
        }),
        json!({
            "name": "quote_swap",
            "title": "Swap quote",
            "description": "A live quote at the best KyberSwap route (on Solana, chain \"solana\": Jupiter), after the 1% BTB fee: what an amount of one token gets of another, both sides in USD, rate, price impact, gas, and a warning when the pool is thin for the size. Read-only; use build_swap to get the transactions, or give the swapLink to a person.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id." },
                "tokenIn": { "type": "string", "description": "Token sold: its address, its symbol on that chain (\"USDC\"), or \"ETH\" for the native coin." },
                "tokenOut": { "type": "string", "description": "Token bought: address, symbol on that chain, or \"ETH\"." },
                "amount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$", "description": "Amount of tokenIn in whole units, e.g. \"1\" or \"0.25\"." }
            }, "required": ["chain", "tokenIn", "tokenOut", "amount"] },
            "annotations": read,
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_names_are_offered() {
        assert_eq!((closeness("kibbl", "KIBBLE"), closeness("KIBLBE", "$KIBBLE"), closeness("virt", "VIRTUAL")), (Some(1), Some(2), Some(3)));
        assert!(closeness("usd", "WETH").is_none() && closeness("ki", "KIB").is_none() && closeness("AERO", "ZORA").is_none());
    }

    #[test]
    fn a_catalog_with_only_the_copy_is_noticed() {
        let pools = |v: &[(&str, f64)]| v.iter().map(|(a, d)| (a.to_string(), *d)).collect::<Vec<_>>();
        assert_eq!(bigger_unlisted(&["0xcopy"], &pools(&[("0xreal", 2_300_000.0)])), Some("0xreal"));
        assert_eq!(bigger_unlisted(&["0xreal"], &pools(&[("0xcopy", 300_000.0), ("0xreal", 2_300_000.0)])), None);
        assert_eq!(bigger_unlisted(&["0xreal"], &pools(&[])), None);
        // AERO on Base: the old token (Aerodrome Finance) and the new one (Aero) both trade, so neither is picked.
        let aero = ["0x940181a94a35a4569e4529a3cdfb74e38fd98631", "0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee"];
        assert!(rivals(&aero, &pools(&[(aero[0], 9_000_000.0), (aero[1], 4_000_000.0)])));
        // The live depths of 2026-12-24, and the old one gone from the pools: still not a reason to pick the old one.
        assert!(rivals(&aero, &pools(&[(aero[0], 125_345.0), (aero[1], 5_655_813.0)])) && rivals(&aero, &pools(&[(aero[1], 5_655_813.0)])));
        assert!(!rivals(&aero, &pools(&[(aero[0], 9_000_000.0), (aero[1], 30_000.0)])) && !rivals(&aero[..1], &pools(&[(aero[0], 9e6), (aero[1], 9e6)])));
        let shared = json!({ "chainId": 56, "sharedSymbol": true, "tokens": [{ "name": "GoMining", "address": "0xa" }, { "name": "STEPN", "address": "0xb" }] });
        let e = one_meaning(&shared, "GMT", "56").unwrap_err().0;
        assert!(!e.contains("on 56") && e.contains("GoMining (0xa)") && e.contains("STEPN (0xb)"));
        assert!(one_meaning(&json!({ "tokens": [] }), "GMT", "bnb").is_ok());
    }

    #[test]
    fn the_real_token_comes_before_its_copies() {
        let real = suggest_score("$WIF", "dogwifhat", false, true, 3_300_000.0, "wif").unwrap();
        let copy = suggest_score("WIF", "DogWifHat", false, false, 1_800.0, "wif").unwrap();
        assert!(real > copy);
        assert!(suggest_score("AERO", "Aerodrome Finance", false, true, 9e6, "ae").is_some() && suggest_score("USDC", "USD Coin", false, true, 9e9, "ae").is_none());
    }
}
