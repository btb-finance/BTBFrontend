//! Wallet token balances, read from chain: every listed token on a chain (one eth_call per 500
//! tokens), also where it only ever received something; and one token's balance on one chain in a single call.
//! Token lists and USD prices come from LI.FI, kept an hour.

use crate::launchpads::{calldata, unhex, word, T};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};


#[derive(Clone)]
pub struct Tok {
    pub address: String,
    pub symbol: String,
    pub name: String,
    pub decimals: u32,
    pub price: Option<f64>,
}

type List = Arc<Vec<Tok>>;

/// Token logos by (chain, address), filled whenever a chain's list is read from LI.FI.
fn logos() -> &'static Mutex<HashMap<(i64, String), String>> {
    static L: OnceLock<Mutex<HashMap<(i64, String), String>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Unified token logo lookup: BTB mark, LI.FI cache, then disk-persisted GeckoTerminal/DEX Screener cache.
pub fn logo(chain: i64, address: &str) -> Option<String> {
    // BTB's own tokens carry the BTB mark.
    if crate::btb::is_btb_family(address) {
        return Some("https://mcp.btb.finance/logo-512.png".to_string());
    }
    if let Some(u) = logos().lock().unwrap().get(&(chain, address.to_lowercase())).cloned() {
        return Some(u);
    }
    crate::poolsync::logo_lookup(chain, address).and_then(|(u, _)| u)
}
fn lists() -> &'static Mutex<HashMap<i64, (Instant, List)>> {
    static L: OnceLock<Mutex<HashMap<i64, (Instant, List)>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Addresses of these symbols on a chain, from the list already in memory (never waits; empty until it is loaded).
pub fn listed(chain: i64, symbols: &[&str]) -> Vec<String> {
    let Some(l) = lists().lock().unwrap().get(&chain).map(|x| x.1.clone()) else { return vec![] };
    l.iter().filter(|t| t.price.is_some() || crate::btb::is_btb_family(&t.address)).filter(|t| symbols.contains(&t.symbol.to_uppercase().as_str())).map(|t| t.address.clone()).filter(|a| a != "0x0000000000000000000000000000000000000000").take(40).collect()
}

/// Loads the biggest token lists at the start, so the first wallet does not wait for them.
pub fn warm(http: reqwest::Client) {
    tokio::spawn(async move {
        for c in MAIN_CHAINS.iter().copied().chain([999]) {
            for _ in 0..4 {
                if !token_list(&http, c).await.is_empty() && lists().lock().unwrap().contains_key(&c) {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(6)).await;
            }
        }
    });
}

/// LI.FI's token list for a chain (flagged tokens dropped), cached an hour.
pub async fn token_list(http: &reqwest::Client, chain: i64) -> List {
    if let Some((at, l)) = lists().lock().unwrap().get(&chain) && at.elapsed() < Duration::from_hours(1) {
        return l.clone();
    }
    // On its own task: a slow download goes on when the wallet that asked stops waiting, and serves the next one.
    let h = http.clone();
    let (l, read) = tokio::spawn(async move { load_list(&h, chain).await }).await.unwrap_or_default();
    if !read {
        crate::missed::note(chain, "token list");
    }
    l
}

/// Downloads a chain's list, and whether it could be read (an older list counts).
async fn load_list(http: &reqwest::Client, chain: i64) -> (List, bool) {
    // Wallets read at the same time share one download.
    static BUSY: LazyLock<Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
    let one = BUSY.lock().unwrap().entry(chain).or_default().clone();
    let _one = one.lock().await;
    if let Some((at, l)) = lists().lock().unwrap().get(&chain) && at.elapsed() < Duration::from_hours(1) {
        return (l.clone(), true);
    }
    // A download that just failed is not tried again by each of those waiting, one after another.
    static FAILED: LazyLock<Mutex<HashMap<i64, Instant>>> = LazyLock::new(Default::default);
    let just_failed = FAILED.lock().unwrap().get(&chain).is_some_and(|t| t.elapsed() < Duration::from_secs(5));
    let mut out = Vec::new();
    let mut read = false;
    if !just_failed && let Ok(r) = http.get(format!("https://li.quest/v1/tokens?chains={chain}")).timeout(Duration::from_secs(25)).send().await {
        let ok = r.status().is_success();
        // LI.FI answers 400 for a chain it does not list: a real answer, there is no list.
        let not_listed = r.status().as_u16() == 400;
        if let Ok(b) = r.json::<Value>().await {
            read = not_listed || (ok && b["tokens"].is_object());
            for t in b["tokens"][chain.to_string()].as_array().into_iter().flatten() {
                if t["verificationStatus"].as_str() == Some("flagged") {
                    continue;
                }
                let (Some(a), Some(s), Some(d)) = (t["address"].as_str(), t["symbol"].as_str(), t["decimals"].as_u64()) else { continue };
                if let Some(l) = t["logoURI"].as_str().filter(|l| l.starts_with("https://")) {
                    let al = a.to_lowercase();
                    logos().lock().unwrap().insert((chain, al.clone()), l.to_string());
                    crate::poolsync::logo_store(chain, &al, Some(l.to_string()), chrono::Utc::now().timestamp());
                }
                out.push(Tok {
                    address: a.to_lowercase(),
                    symbol: s.to_string(),
                    name: t["name"].as_str().unwrap_or(s).to_string(),
                    decimals: d as u32,
                    price: t["priceUSD"].as_str().and_then(|p| p.parse().ok()).filter(|p: &f64| *p > 0.0),
                });
            }
        }
    }
    if !read {
        if !just_failed {
            FAILED.lock().unwrap().insert(chain, Instant::now());
        }
        // The last list, however old, is better than none; with none, what is read with it is incomplete.
        if let Some((_, l)) = lists().lock().unwrap().get(&chain) {
            return (l.clone(), true);
        }
    }
    // BTB's own tokens are not on LI.FI's list; always read them on Ethereum.
    if chain == 1 {
        // Public names: the pool token's on-chain symbol is never shown.
        for (a, sym, name, dec) in [
            (crate::btb::BTB, "BTB", "BTB", 18),
            (crate::btb::BTBB, "BTBB", "BTB Bear", 18),
            (crate::btb::WRAPPER, "BTB-POOL", "BTB pool token (1 BTB = 1,000,000 BTB-POOL, for trading in BTB pools)", 18),
            (crate::btb::FLIP, "FLIP", "FLIP", 6),
        ] {
            let a = a.to_lowercase();
            out.retain(|t| t.address != a);
            out.push(Tok { address: a, symbol: sym.into(), name: name.into(), decimals: dec, price: None });
        }
    }
    let l = Arc::new(out);
    if read && !l.is_empty() {
        lists().lock().unwrap().insert(chain, (Instant::now(), l.clone()));
    }
    (l, read)
}

/// Unified liquidity-ranked token catalog for a chain: merges LI.FI tokens with our indexed pools,
/// attaches unified logos + pool `liquidityUsd`, ranks by BTB family -> highest pool liquidity -> priced -> symbol
/// (so spam tokens sink to the bottom), and returns `(popular, all_tokens)`.
pub async fn catalog_for_chain(
    http: &reqwest::Client,
    snap: Option<&crate::snapshot::Snapshot>,
    chain_id: i64,
    popular_limit: usize,
) -> (Vec<Value>, Vec<Value>) {
    let list = token_list(http, chain_id).await;
    let mut tvl_by_addr: HashMap<String, f64> = HashMap::new();
    if let Some(snap) = snap {
        for p in &snap.pools {
            let pid = p.chain_id.map(|x| x as i64).or_else(|| crate::lite::token_chain_id(&p.chain));
            if pid != Some(chain_id) {
                continue;
            }
            let tvl = p.tvl_usd.filter(|x| x.is_finite() && *x > 0.0).unwrap_or(0.0);
            if tvl <= 0.0 {
                continue;
            }
            for raw in p.underlying_tokens.iter().flatten() {
                let al = raw.to_lowercase();
                if al.len() == 42 && al.starts_with("0x") {
                    *tvl_by_addr.entry(al).or_insert(0.0) += tvl;
                }
            }
        }
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::with_capacity(list.len() + 64);
    let mut toks: Vec<(f64, bool, Value)> = list
        .iter()
        .map(|t| {
            let al = t.address.to_lowercase();
            let tvl = tvl_by_addr.get(&al).copied().unwrap_or(0.0);
            seen.insert(al);
            (
                tvl,
                t.price.is_some(),
                json!({
                    "symbol": t.symbol,
                    "name": t.name,
                    "address": t.address,
                    "priceUsd": t.price,
                    "liquidityUsd": (tvl > 0.0).then_some(tvl),
                    "logo": logo(chain_id, &t.address).map(|_| crate::logos::token_logo_path(chain_id, &t.address)),
                }),
            )
        })
        .collect();
    if let Some(snap) = snap {
        let now = chrono::Utc::now().timestamp();
        for p in &snap.pools {
            let pid = p.chain_id.map(|x| x as i64).or_else(|| crate::lite::token_chain_id(&p.chain));
            if pid != Some(chain_id) {
                continue;
            }
            let Some(addrs) = p.underlying_tokens.as_ref() else { continue };
            let syms: Vec<&str> = p.pair.split(['-', '/']).map(str::trim).filter(|s| !s.is_empty()).collect();
            for (i, raw) in addrs.iter().enumerate() {
                let al = raw.to_lowercase();
                if al.len() != 42 || !al.starts_with("0x") || !seen.insert(al.clone()) {
                    continue;
                }
                let sym = syms.get(i).copied().filter(|s| !s.is_empty()).unwrap_or("");
                if sym.is_empty() {
                    continue;
                }
                let plogo = p
                    .token_logos
                    .as_ref()
                    .and_then(|ls| ls.get(i))
                    .and_then(|v| v.as_ref())
                    .filter(|u| u.starts_with("https://"))
                    .cloned();
                if let Some(ref u) = plogo {
                    crate::poolsync::logo_store(chain_id, &al, Some(u.clone()), now);
                }
                let l = logo(chain_id, &al).or(plogo).map(|_| crate::logos::token_logo_path(chain_id, &al));
                let tvl = tvl_by_addr.get(&al).copied().unwrap_or(0.0);
                toks.push((
                    tvl,
                    false,
                    json!({
                        "symbol": sym,
                        "name": sym,
                        "address": al,
                        "priceUsd": Value::Null,
                        "liquidityUsd": (tvl > 0.0).then_some(tvl),
                        "logo": l,
                    }),
                ));
            }
        }
    }
    let key = |v: &Value| v["symbol"].as_str().unwrap_or("").trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let own = |v: &Value| v["address"].as_str().map(crate::btb::is_btb_family).unwrap_or(false);
    let any_priced = toks.iter().any(|(tvl, priced, _)| *priced && *tvl > 0.0);
    // Rank: BTB family -> priced tokens with pool liquidity -> other priced tokens -> unpriced pool tokens -> symbol.
    // On chains without LI.FI prices (e.g. Robinhood), pool liquidity alone drives the ranking.
    toks.sort_by(|a, b| {
        let tier = |x: &(f64, bool, Value)| -> u8 {
            if own(&x.2) { 3 }
            else if x.1 && x.0 > 0.0 { 2 }
            else if (!any_priced && x.0 > 0.0) || x.1 { 1 }
            else { 0 }
        };
        tier(b)
            .cmp(&tier(a))
            .then_with(|| b.0.total_cmp(&a.0))
            .then_with(|| key(&a.2).cmp(&key(&b.2)))
    });
    let mut pop_syms: std::collections::HashSet<String> = std::collections::HashSet::new();
    let popular: Vec<Value> = toks
        .iter()
        .filter(|(tvl, priced, v)| own(v) || (*tvl > 0.0 && (*priced || !any_priced)))
        .filter(|(_, _, v)| pop_syms.insert(v["symbol"].as_str().unwrap_or("").to_uppercase()))
        .take(popular_limit.clamp(1, 100))
        .map(|(_, _, v)| v.clone())
        .collect();
    let tokens: Vec<Value> = toks.into_iter().take(1500).map(|x| x.2).collect();
    (popular, tokens)
}

async fn rpc(http: &reqwest::Client, chain: i64, method: &str, params: Value) -> Result<Value, String> {
    let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }), Duration::from_secs(12)).await?;
    if let Some(e) = v.get("error") {
        return Err(e["message"].as_str().unwrap_or("rpc error").to_string());
    }
    Ok(v["result"].clone())
}

pub(crate) fn hex_u128(v: &Value) -> u128 {
    let s = v.as_str().unwrap_or("0x0").trim_prefix("0x");
    let s = s.trim_start_matches('0');
    if s.len() > 32 { u128::MAX } else { u128::from_str_radix(if s.is_empty() { "0" } else { s }, 16).unwrap_or(0) }
}

/// True when the wallet ever sent a transaction on the chain or holds its gas coin there; false when RPC fails (prevents dead-chain stalls).
///
/// "Never used" needs both answers: with one missing the chain counts as used and the read as incomplete.
pub async fn used(http: &reqwest::Client, chain: i64, wallet: &str) -> (Option<bool>, u128) {
    let (n, b) = futures::join!(rpc(http, chain, "eth_getTransactionCount", json!([wallet, "latest"])), rpc(http, chain, "eth_getBalance", json!([wallet, "latest"])));
    match (n, b) {
        (Ok(n), Ok(b)) => {
            let bal = hex_u128(&b);
            (Some(hex_u128(&n) > 0 || bal > 0), bal)
        }
        (_, Ok(b)) => {
            let bal = hex_u128(&b);
            ((bal > 0).then_some(true), bal)
        }
        // The gas coin balance is part of the answer, so without it the read is incomplete.
        _ => (None, 0),
    }
}

/// Listed tokens whose balanceOf used up its gas or failed in every way, and when: they count as not held for an hour, so
/// each wallet does not pay two more requests to learn it again. At most 5,000, under 1 MB.
static BROKEN: LazyLock<Mutex<HashMap<(i64, String), Instant>>> = LazyLock::new(Default::default);

struct Balances {
    amounts: Vec<u128>,
    whole: bool,
    /// The gas coin, when the one call that reads everything answered.
    coin: Option<u128>,
}

/// Balances of a wallet, whether every token was read, and the gas coin. First one program that returns only what is held
/// (held.rs), then a request with one word per token, then Multicall3.
async fn balances(http: &reqwest::Client, chain: i64, wallet: &str, tokens: &[Tok]) -> Balances {
    balances_at(http, chain, wallet, tokens, None).await
}

async fn balances_at(http: &reqwest::Client, chain: i64, wallet: &str, tokens: &[Tok], block: Option<u64>) -> Balances {
    let mut out = vec![0u128; tokens.len()];
    let ask = [(wallet.to_lowercase(), tokens.iter().map(|t| t.address.clone()).collect::<Vec<_>>())];
    let (mut all, mut coin): (Vec<usize>, _) = ((0..tokens.len()).collect(), None);
    if let Some(r) = crate::held::read(http, chain, &ask, block, Duration::from_secs(5)).await.and_then(|mut l| l.pop()) {
        coin = r.gas;
        let broken = BROKEN.lock().unwrap();
        all.retain(|&i| match r.got[i] {
            Some(b) => {
                out[i] = b;
                false
            }
            None => broken.get(&(chain, tokens[i].address.clone())).is_none_or(|t| t.elapsed() > Duration::from_hours(1)),
        });
    }
    let few = all.len() < tokens.len() && all.len() <= 40;
    let short = !few && block.is_none() && !crate::rpcpool::is_after() && !NO_SHORT.lock().unwrap().get(&chain).is_some_and(|t| t.elapsed() < Duration::from_mins(10));
    let mut left: Vec<usize> = Vec::new();
    if short {
        let parts = futures::future::join_all(all.chunks(500).map(|c| async move { (c, short_balances(http, chain, wallet, &c.iter().map(|&i| tokens[i].address.as_str()).collect::<Vec<_>>()).await) })).await;
        // A node that allows little work per call is asked again in smaller parts.
        let parts = futures::future::join_all(parts.into_iter().map(|(c, r)| async move {
            if !matches!(r, Err(true)) {
                return vec![(c, r)];
            }
            futures::future::join_all(c.chunks(125).map(|c| async move { (c, short_balances(http, chain, wallet, &c.iter().map(|&i| tokens[i].address.as_str()).collect::<Vec<_>>()).await) })).await
        })).await;
        for (c, r) in parts.into_iter().flatten() {
            match r {
                Ok(r) => c.iter().zip(r).for_each(|(&i, b)| match b {
                    Some(b) => out[i] = b,
                    None => left.push(i),
                }),
                Err(_) => left.extend(c),
            }
        }
    } else {
        left = all;
    }
    if left.is_empty() {
        return Balances { amounts: out, whole: true, coin };
    }
    // What the short way did not answer is asked through Multicall3, which reads around the tokens that burn a batch's gas.
    let call = unhex(&calldata("balanceOf(address)", &[T::Addr(wallet.into())]));
    let calls: Vec<(String, Vec<u8>)> = left.iter().map(|&i| (tokens[i].address.clone(), call.clone())).collect();
    let (got, missed) = crate::missed::trial(async {
        match block {
            None => crate::positions::mc_balances(http, chain, &calls).await,
            block => crate::positions::mc_at(http, chain, &calls, block).await,
        }
    })
    .await;
    if few && missed.is_empty() {
        let mut m = BROKEN.lock().unwrap();
        if m.len() > 5_000 {
            m.clear();
        }
        left.iter().zip(&got).filter(|(_, b)| b.is_none()).for_each(|(&i, _)| {
            m.insert((chain, tokens[i].address.clone()), Instant::now());
        });
    }
    for (i, b) in left.into_iter().zip(got) {
        out[i] = b.filter(|b| b.len() >= 32).map(|b| word(&b, 0)).unwrap_or(0);
    }
    Balances { amounts: out, whole: missed.is_empty(), coin }
}

/// Chains whose nodes do not run code sent with a call and when that was seen.
static NO_SHORT: LazyLock<Mutex<HashMap<i64, Instant>>> = LazyLock::new(Default::default);

/// Asks balanceOf for each address appended to it, 200,000 gas each, and returns 32 bytes per token: the balance, 0 when the
/// token answered nothing, all ones when it failed. It runs inside an eth_call and is never put on chain.
/// Multicall3 needs 448 characters of request per token, this needs 40: five wallets at once sent 151 MB to the nodes and
/// every request timed out on our own connection (2026-12-24).
const BALANCES_CODE: &str = "602460486000396060606c5b601481604c396020826024600060405162030d40fa801560000390601f3d11168351021782526014019060200190388110600b5750606090036060f3";

fn short_call(wallet: &str, tokens: &[&str]) -> String {
    let mut d = format!("0x{BALANCES_CODE}70a08231{:0>64}", wallet.trim_start_matches("0x").to_lowercase());
    tokens.iter().for_each(|t| d.push_str(t.trim_start_matches("0x")));
    d
}

/// The balances of up to 500 tokens: None for a token that failed. Err when the node did not run it, true when it was too
/// much work for one call.
async fn short_balances(http: &reqwest::Client, chain: i64, wallet: &str, tokens: &[&str]) -> Result<Vec<Option<u128>>, bool> {
    if wallet.len() != 42 || tokens.iter().any(|t| t.len() != 42) {
        return Err(false);
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "data": short_call(wallet, tokens) }, "latest"] });
    let v = crate::rpcpool::post(http, chain, &body, Duration::from_secs(5)).await.map_err(|_| false)?;
    if v["error"]["message"].as_str().is_some_and(|m| m.to_lowercase().contains("out of gas")) {
        return Err(true);
    }
    let b = v["result"].as_str().map(unhex).unwrap_or_default();
    if b.len() != tokens.len() * 32 {
        NO_SHORT.lock().unwrap().insert(chain, Instant::now());
        return Err(false);
    }
    Ok(b.chunks(32).enumerate().map(|(i, w)| (!w.iter().all(|x| *x == 0xff)).then(|| word(&b, i))).collect())
}

/// Decodes (bool success, bytes returnData)[] and takes the first word of each successful result.
pub(crate) fn decode_aggregate3(b: &[u8], n: usize) -> Vec<u128> {
    let mut out = vec![0u128; n];
    let at = |o: usize| word(b, o / 32) as usize;
    if b.len() < 64 {
        return out;
    }
    let arr = at(0);
    let len = word(&b[arr..], 0) as usize;
    let base = arr + 32;
    for (i, slot) in out.iter_mut().enumerate().take(len.min(n)) {
        let el = base + word(&b[base..], i) as usize;
        if el + 64 > b.len() || word(&b[el..], 0) == 0 {
            continue;
        }
        let data = el + word(&b[el..], 1) as usize;
        if data + 64 <= b.len() && word(&b[data..], 0) >= 32 {
            *slot = word(&b[data + 32..], 0);
        }
    }
    out
}

/// The address to price a token by: the gas coin is priced as its wrapped token.
/// The chain's wrapped gas coin (WETH, WBNB, WPOL...), where ETH can be wrapped and unwrapped 1:1.
pub fn wrapped_native(chain: i64) -> Option<&'static str> {
    Some(match chain {
        1 => "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2",
        8453 | 10 | 130 => "0x4200000000000000000000000000000000000006",
        42161 => "0x82af49447d8a07e3bd95bd0d56f35241523fbab1",
        56 => "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
        137 => "0x0d500b1d8e8ef31e21c99d1db9a6444d3adf1270",
        43114 => "0xb31f66aa3c1e785363f0875a1b74e27b85fd66c7",
        _ => return None,
    })
}

pub(crate) fn wrapped_for_price(chain: i64, addr: &str) -> String {
    if addr != "0x0000000000000000000000000000000000000000" {
        return addr.to_string();
    }
    match chain {
        1 => "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2",
        8453 | 10 | 130 => "0x4200000000000000000000000000000000000006",
        42161 => "0x82af49447d8a07e3bd95bd0d56f35241523fbab1",
        56 => "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
        137 => "0x0d500b1d8e8ef31e21c99d1db9a6444d3adf1270",
        43114 => "0xb31f66aa3c1e785363f0875a1b74e27b85fd66c7",
        99901 => "0xba876237b0f021a6c6d852d6c26e107997cc5e81",
        _ => addr,
    }
    .to_string()
}

fn units(raw: u128, dec: u32) -> String {
    crate::lite::format_units(&raw.to_string(), dec as usize)
}

pub fn chain_name(id: i64) -> String {
    crate::swap::kyber_slug(id).map(String::from).unwrap_or_else(|| crate::portfolio::chain_label(id).to_lowercase().replace(' ', ""))
}

fn matches(t: &Tok, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    t.address == q || t.symbol.to_lowercase() == q.trim_start_matches('$') || t.name.to_lowercase() == q
}

/// Complete reads by (wallet, chain): when the read started (ms) and its answer.
type Kept = HashMap<(String, i64), (i64, Value)>;
static KEPT: std::sync::LazyLock<Mutex<Kept>> = std::sync::LazyLock::new(Default::default);
const KEEP_MS: i64 = 55 * 60_000;
/// "Never used" is asked again sooner; the main chains are also covered by the check for changes.
const KEEP_UNUSED_MS: i64 = 10 * 60_000;
/// Smaller chains that ran out of time, and when (ms): for a while they get less time, so they do not hold up answers.
static SLOW: std::sync::LazyLock<Mutex<HashMap<i64, i64>>> = std::sync::LazyLock::new(Default::default);

/// A chain's tokens: the last read while nothing changed there since (see walletcheck.rs), else a new one.
async fn read_chain(http: &reqwest::Client, chain: i64, wallet: &str, search: Option<&str>) -> Value {
    if search.is_some() {
        return read_chain_now(http, chain, wallet, search).await;
    }
    let started = crate::walletcheck::now_ms();
    let k = (wallet.to_lowercase(), chain);
    let kept = KEPT.lock().unwrap().get(&k).cloned();
    if let Some((at, v)) = kept && started - at < (if v["skipped"].is_null() { KEEP_MS } else { KEEP_UNUSED_MS }) && !crate::walletcheck::stale(wallet, chain, at) {
        return v;
    }
    let v = read_chain_now(http, chain, wallet, None).await;
    // A half read chain is not kept: it is read again next time. Unless only the token index is missing, and has been for long.
    if (v["partial"].is_null() || v["partial"].as_str().is_some_and(crate::extra::index_down_long)) && (!v["skipped"].is_null() || v["listed"].as_u64().unwrap_or(0) > 0) {
        let mut m = KEPT.lock().unwrap();
        if m.len() > 20_000 {
            m.retain(|_, (at, _)| started - *at < 2 * KEEP_MS);
        }
        m.insert(k, (started, v.clone()));
    }
    v
}

pub fn forget(keep: &dyn Fn(&str) -> bool) {
    let now = crate::walletcheck::now_ms();
    KEPT.lock().unwrap().retain(|(w, _), (at, _)| now - *at < 24 * KEEP_MS && keep(w));
}

pub fn mem_stats() -> (usize, usize) {
    let m = KEPT.lock().unwrap();
    (m.len(), m.values().map(|(_, v)| 80 + crate::memreport::value_bytes(v)).sum())
}

/// Every token a wallet holds on one chain: gas coin plus every listed token with a balance.
async fn read_chain_now(http: &reqwest::Client, chain: i64, wallet: &str, search: Option<&str>) -> Value {
    crate::missed::collect(async {
        let mut v = read_held(http, chain, wallet, search).await;
        let missed: Vec<String> = crate::missed::so_far().into_iter().map(|m| m.1).collect();
        if v["partial"].is_null() && !missed.is_empty() {
            v["partial"] = json!(format!("not read: {}", missed.join(", ")));
        }
        v
    })
    .await
}

/// The tokens a wallet holds that are not on the chain's list: those with a market price, how many have none, and the first
/// of those by address. None when
/// the chain has no index of holdings, or it did not answer in time.
async fn unlisted(http: &reqwest::Client, chain: i64, wallet: &str, list: &[Tok], all: Option<Vec<(String, f64, u32)>>, search: Option<&str>) -> Option<(Vec<(Tok, u128)>, usize, Vec<String>)> {
    Some(priced_new(http, chain, wallet, list, all?, search).await)
}

/// The listed tokens to read a balance of. With an index of what the wallet holds only those, plus the first few hundred of
/// the list in one request, in case the index is behind; without one, the whole list. Asking about every listed token
/// (thousands on Ethereum) for every wallet made public nodes refuse us as soon as three wallets were read at once.
fn to_read(listed: Vec<Tok>, held: Option<&[(String, f64, u32)]>) -> Vec<Tok> {
    let Some(held) = held else { return listed };
    let held: std::collections::HashSet<String> = held.iter().map(|t| t.0.to_lowercase()).collect();
    listed.into_iter().enumerate().filter(|(i, t)| *i < 400 || held.contains(&t.address)).map(|x| x.1).collect()
}

/// Of the tokens an index names: those off the list with a price and a balance, and how many more have no price.
async fn priced_new(http: &reqwest::Client, chain: i64, wallet: &str, list: &[Tok], all: Vec<(String, f64, u32)>, search: Option<&str>) -> (Vec<(Tok, u128)>, usize, Vec<String>) {
    let known: std::collections::HashSet<&str> = list.iter().map(|t| t.address.as_str()).collect();
    let new: Vec<String> = all.into_iter().map(|t| t.0).filter(|a| !known.contains(a.as_str())).collect();
    // Spam wallets hold thousands: the first few hundred are priced, the rest only counted.
    let ask: Vec<(i64, String)> = new.iter().take(400).map(|a| (chain, a.clone())).collect();
    if ask.is_empty() {
        return (vec![], 0, vec![]);
    }
    let (px, _) = crate::missed::trial(crate::portfolio::prices(http, &ask)).await;
    let (priced, without): (Vec<String>, Vec<String>) = ask.into_iter().map(|k| k.1).partition(|a| px.contains_key(&(chain, a.clone())));
    let (meta, _) = crate::missed::trial(crate::extra::metas(http, chain, &priced)).await;
    let toks: Vec<Tok> = priced.iter().filter_map(|a| {
        let (symbol, decimals) = meta.get(a).cloned()?;
        Some(Tok { address: a.clone(), name: symbol.clone(), symbol, decimals, price: px.get(&(chain, a.clone())).copied() })
    }).filter(|t| search.is_none_or(|q| matches(t, q))).collect();
    let raw = balances(http, chain, wallet, &toks).await.amounts;
    (toks.into_iter().zip(raw).filter(|t| t.1 > 0).collect(), new.len() - priced.len(), without)
}

/// Most tokens looked at for a pool price, all in one call.
const SALES: usize = 100;

/// For held tokens no price source values: what their deepest pool asks, and what a pretended sale of the whole balance
/// there brings (toktest.rs). Added to the rows of `tokens` as `poolSale`, which no total counts. Of the tokens on no list
/// (`nameless`) those that would bring a dollar or more are returned.
async fn pool_sales(http: &reqwest::Client, chain: i64, wallet: &str, tokens: &mut [Value], nameless: Vec<String>) -> Vec<Value> {
    const COIN: &str = "0x0000000000000000000000000000000000000000";
    let mut ask: Vec<String> = tokens.iter().filter(|t| t["usd"].is_null()).filter_map(|t| t["address"].as_str()).filter(|a| *a != COIN).map(str::to_lowercase).collect();
    ask.extend(nameless);
    ask.truncate(SALES);
    if ask.is_empty() {
        return vec![];
    }
    let Ok(Some((_, found))) = tokio::time::timeout(Duration::from_secs(3), crate::toktest::sales(http, chain, wallet, &ask, None)).await else { return vec![] };
    let mut out = Vec::new();
    for s in found {
        let usd = s.sale_usd.map(|u| (u * 100.0).round() / 100.0);
        let sale = json!({
            "poolPriceUsd": s.pool_price, "saleUsd": usd, "takenPct": s.taken_pct, "pool": s.pool, "exchange": s.exchange,
            "note": if usd.is_some() { "saleUsd: what a pretended sale of the whole balance in this one pool brings now, before gas. Not part of any total." } else { "A pretended sale in this one pool failed. Not part of any total." },
        });
        if let Some(t) = tokens.iter_mut().find(|t| t["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(&s.token))) {
            t["poolSale"] = sale;
        } else if usd.is_some_and(|u| u >= 1.0) {
            out.push(json!({ "chain": chain_name(chain), "chainId": chain, "address": s.token, "symbol": s.symbol, "balance": s.balance, "poolSale": sale }));
        }
    }
    out.sort_by(|a, b| b["poolSale"]["saleUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["poolSale"]["saleUsd"].as_f64().unwrap_or(0.0)));
    out
}

async fn read_held(http: &reqwest::Client, chain: i64, wallet: &str, search: Option<&str>) -> Value {
    // Also where the wallet never sent anything: tokens can be received there without it.
    let list = token_list(http, chain).await;
    let mut held = Vec::new();
    // The gas coin, even where LI.FI does not list the chain.
    let native_tok = list.iter().find(|t| t.address == "0x0000000000000000000000000000000000000000").cloned().or_else(|| {
        crate::txstatus::native_symbol(chain).map(|sym| Tok { address: "0x0000000000000000000000000000000000000000".into(), symbol: sym.into(), name: sym.into(), decimals: 18, price: None })
    });
    let erc: Vec<Tok> = list.iter().filter(|t| t.address != "0x0000000000000000000000000000000000000000" && search.is_none_or(|q| matches(t, q))).cloned().collect();
    let mut index = tokio::time::timeout(Duration::from_secs(5), crate::extra::indexed_tokens(http, chain, wallet)).await.ok().flatten();
    // On Arc the index is our own list of vaults, which names no other token.
    let erc = to_read(erc, index.as_deref().filter(|_| chain != crate::arcvaults::ARC));
    // An index that exists and gave nothing is a gap, or those tokens would look as if they had left the wallet. Our own
    // list of tokens fills part of it; a chain that never had an index is told apart, and is not a gap.
    let token_index = if index.is_some() {
        None
    } else if crate::extra::has_index(chain) {
        crate::missed::note(chain, &format!("tokens on no list: {}", crate::extra::index_failed(chain, wallet)));
        let known: std::collections::HashSet<&str> = list.iter().map(|t| t.address.as_str()).collect();
        let own = tokio::time::timeout(Duration::from_secs(7), crate::universe::held(http, chain, wallet, &known)).await.ok().flatten();
        Some(match own {
            Some((l, n)) => {
                index = Some(l);
                format!("did not answer; {n} more tokens found in exchange pools were checked instead, which is not all of them")
            }
            None => "did not answer; tokens on no list may be missing".to_string(),
        })
    } else {
        Some("none for this chain; only listed tokens were checked".to_string())
    };
    let (Balances { amounts, whole: all_read, coin }, other) = futures::join!(balances(http, chain, wallet, &erc), unlisted(http, chain, wallet, &list, index, search));
    let (was_used, native) = match coin {
        Some(c) => (Some(true), c),
        None => used(http, chain, wallet).await,
    };
    if native > 0 && let Some(t) = native_tok.filter(|t| search.is_none_or(|q| matches(t, q))) {
        held.push((t, native));
    }
    let (other, unpriced, nameless) = other.map_or((vec![], None, vec![]), |(l, n, a)| (l, Some(n), a));
    held.extend(other);
    held.extend(erc.iter().cloned().zip(amounts).filter(|(_, x)| *x > 0));
    let partial = was_used.is_none() || !all_read;
    // Prices for what is actually held come from DefiLlama first: LI.FI's list price is sometimes far off (it had
    // RPL on Optimism at $290,945 instead of $1.24 on 2026-11-28). LI.FI's is the fallback for tokens DefiLlama lacks.
    let llama = crate::portfolio::prices(http, &held.iter().map(|(t, _)| (chain, wrapped_for_price(chain, &t.address))).collect::<Vec<_>>()).await;
    let tokens: Vec<Value> = held
        .into_iter()
        .map(|(mut t, raw)| {
            if let Some(p) = llama.get(&(chain, wrapped_for_price(chain, &t.address))) {
                t.price = Some(*p);
            }
            let bal = units(raw, t.decimals);
            let usd = t.price.map(|p| bal.parse::<f64>().unwrap_or(0.0) * p);
            json!({ "chain": chain_name(chain), "chainId": chain, "address": t.address, "symbol": t.symbol, "name": t.name, "decimals": t.decimals, "balance": bal, "priceUsd": t.price, "usd": usd.map(|u| (u * 100.0).round() / 100.0) })
        })
        .collect();
    // Big holdings of tokens with almost no market are shown without a USD value.
    let mut tokens = tokens;
    if let Some(ds) = crate::swap::ds_chain(chain) {
        let held: Vec<(String, f64)> = tokens.iter().filter_map(|t| Some((t["address"].as_str()?.to_string(), t["usd"].as_f64()?))).collect();
        let thin = crate::liquidity::thin(http, ds, &held).await;
        for t in tokens.iter_mut() {
            let a = t["address"].as_str().unwrap_or("").to_lowercase();
            if let Some(l) = thin.get(&a) {
                let quoted = t["usd"].as_f64().unwrap_or(0.0);
                t["usd"] = Value::Null;
                t["unpriced"] = json!(crate::liquidity::reason(*l, quoted));
            }
        }
    }
    let sellable = if search.is_none() { pool_sales(http, chain, wallet, &mut tokens, nameless).await } else { vec![] };
    let mut r = json!({ "chainId": chain, "chain": chain_name(chain), "tokens": tokens, "listed": erc.len() });
    if !sellable.is_empty() {
        r["sellableWithoutPrice"] = json!(sellable);
    }
    // Tokens on no list and without a price are counted, not named: most are spam.
    match unpriced {
        Some(0) => {}
        Some(n) => r["unpricedTokens"] = json!(n),
        None => r["unlistedTokens"] = json!("not checked"),
    }
    if let Some(t) = token_index {
        r["unlistedTokens"] = json!("not checked");
        r["tokenIndex"] = json!(t);
    }
    if partial {
        r["partial"] = json!("some tokens did not answer; read again or pass chain");
    }
    r
}

/// The chains most wallets use: read first, so a new wallet's balances come back in seconds.
pub const MAIN_CHAINS: &[i64] = &[1, 8453, 42161, 10, 56, 137, 4663, 130];

/// Most tokens listed in one answer; `tokensOmitted` counts the rest, which the total includes.
const LISTED: usize = 100;

pub async fn wallet_tokens(http: &reqwest::Client, wallet: &str, chain: Option<i64>, search: Option<&str>, min_usd: f64) -> Value {
    // Every chain BTB has nodes for.
    let chains: Vec<i64> = chain.map(|c| vec![c]).unwrap_or_else(|| crate::rpcpool::chains().into_iter().filter(|c| !crate::portfolio::NO_NODE.contains(c)).collect());
    wallet_tokens_on(http, wallet, chains, search, min_usd).await
}

pub async fn wallet_tokens_on(http: &reqwest::Client, wallet: &str, chains: Vec<i64>, search: Option<&str>, min_usd: f64) -> Value {
    let single = chains.len() == 1;
    let per = futures::future::join_all(chains.iter().map(|&c| async move {
        let main = single || MAIN_CHAINS.contains(&c);
        let was_slow = SLOW.lock().unwrap().get(&c).is_some_and(|t| crate::walletcheck::now_ms() - t < KEEP_UNUSED_MS);
        // A read that comes back with holes is made once more: one node's bad moment must not make the whole answer incomplete.
        let cap = if main { Duration::from_secs(18) } else if was_slow { Duration::from_secs(12) } else { Duration::from_secs(16) };
        let read = async {
            let began = Instant::now();
            let v = read_chain(http, c, wallet, search).await;
            // The index had its tries already; reading every balance again would not bring it back.
            if v["partial"].as_str().is_none_or(crate::extra::index_gap) {
                return v;
            }
            let left = cap.saturating_sub(began.elapsed()).saturating_sub(Duration::from_millis(200));
            match tokio::time::timeout(left, read_chain(http, c, wallet, search)).await {
                Ok(again) => again,
                Err(_) => v,
            }
        };
        match tokio::time::timeout(cap, read).await {
            Ok(v) => v,
            Err(_) => {
                if !main && !was_slow {
                    SLOW.lock().unwrap().insert(c, crate::walletcheck::now_ms());
                }
                // The last balances read there, said to be old, rather than none.
                let old = if search.is_none() { KEPT.lock().unwrap().get(&(wallet.to_lowercase(), c)).cloned() } else { None };
                match old.filter(|(_, v)| v["skipped"].is_null()) {
                    Some((at, mut v)) => {
                        v["partial"] = json!(format!("chain timed out; these balances are from {} minute(s) ago", (crate::walletcheck::now_ms() - at) / 60_000));
                        v
                    }
                    None => json!({ "chainId": c, "chain": crate::portfolio::chain_label(c), "tokens": [], "partial": "chain timed out" }),
                }
            }
        }
    }))
    .await;
    let mut tokens: Vec<Value> = per.iter().flat_map(|c| c["tokens"].as_array().cloned().unwrap_or_default()).filter(|t| t["usd"].as_f64().map_or(min_usd <= 0.0, |u| u >= min_usd)).collect();
    tokens.sort_by(|a, b| b["usd"].as_f64().unwrap_or(-1.0).total_cmp(&a["usd"].as_f64().unwrap_or(-1.0)));
    let total: f64 = tokens.iter().filter_map(|t| t["usd"].as_f64()).sum();
    let omitted = &tokens[tokens.len().min(LISTED)..];
    let no_price: usize = per.iter().filter_map(|c| c["unpricedTokens"].as_u64()).sum::<u64>() as usize;
    let sellable: Vec<&Value> = per.iter().flat_map(|c| c["sellableWithoutPrice"].as_array().into_iter().flatten()).take(LISTED).collect();
    let omitted_usd: f64 = omitted.iter().filter_map(|t| t["usd"].as_f64()).fold(0.0, |a, b| a + b);
    let mut out = json!({
        "wallet": wallet, "totalUsd": (total * 100.0).round() / 100.0 + 0.0, "tokens": tokens.iter().take(LISTED).collect::<Vec<_>>(),
        "tokensOmitted": { "count": omitted.len() + no_price, "usd": (omitted_usd * 100.0).round() / 100.0, "withoutPrice": no_price, "note": (no_price > 0).then_some("withoutPrice: tokens on no known list and with no market price, often spam. Read one with token_balance and its address.") },
        "chainsRead": per.iter().map(|c| { let mut m = json!({ "chainId": c["chainId"], "chain": c["chain"] }); for k in ["skipped", "partial", "unlistedTokens", "tokenIndex"] { if !c[k].is_null() { m[k] = c[k].clone(); } } m }).collect::<Vec<_>>(),
        "chainsNotCovered": crate::portfolio::NO_NODE.iter().map(|c| json!({ "chainId": c, "chain": crate::portfolio::chain_label(*c) })).collect::<Vec<_>>(),
    });
    // Tokens on no list and without a price that still sold in a pretended sale; totalUsd leaves them out.
    if !sellable.is_empty() {
        out["sellableWithoutPrice"] = json!(sellable);
    }
    out
}

/// One token's balance on one chain: "native" (or the gas coin's symbol), a symbol, or a contract address.
pub async fn token_balance(http: &reqwest::Client, wallet: &str, chain: i64, token: &str) -> Result<Value, String> {
    let q = token.trim();
    let is_native = q.eq_ignore_ascii_case("native") || q.eq_ignore_ascii_case("0x0000000000000000000000000000000000000000");
    let list = token_list(http, chain).await;
    let t = if is_native {
        list.iter().find(|t| t.address == "0x0000000000000000000000000000000000000000").cloned()
    } else {
        // Address or exact symbol first, a name match only after: "WETH" must not land on an Aave aToken named "WETH".
        let ql = q.to_lowercase();
        let ql = ql.trim_start_matches('$');
        list.iter().find(|t| t.address == ql || t.symbol.to_lowercase() == ql).or_else(|| list.iter().find(|t| matches(t, q))).cloned()
    };
    let t = match t {
        Some(t) => t,
        None if q.len() == 42 && q.starts_with("0x") => {
            // Not listed: read symbol and decimals from the contract.
            let (s, d) = futures::join!(rpc(http, chain, "eth_call", json!([{ "to": q, "data": "0x95d89b41" }, "latest"])), rpc(http, chain, "eth_call", json!([{ "to": q, "data": "0x313ce567" }, "latest"])));
            Tok { address: q.to_lowercase(), symbol: s.ok().and_then(|v| crate::swap::decode_string(v.as_str().unwrap_or(""))).unwrap_or_else(|| "?".into()), name: String::new(), decimals: d.map(|v| hex_u128(&v) as u32).unwrap_or(18), price: None }
        }
        None => return Err(format!("No token \"{q}\" listed on {}. Pass its contract address.", chain_name(chain))),
    };
    // The balance and the price are read at the same time.
    let read = async {
        if t.address == "0x0000000000000000000000000000000000000000" {
            rpc(http, chain, "eth_getBalance", json!([wallet, "latest"])).await.map(|v| hex_u128(&v))
        } else {
            let data = calldata("balanceOf(address)", &[T::Addr(wallet.into())]);
            rpc(http, chain, "eth_call", json!([{ "to": t.address, "data": data }, "latest"])).await.map(|v| hex_u128(&v))
        }
    };
    let px_key = (chain, wrapped_for_price(chain, &t.address));
    let (raw, px) = futures::join!(read, crate::portfolio::prices(http, std::slice::from_ref(&px_key)));
    let raw = raw?;
    let price = px.get(&px_key).copied().or(t.price);
    let t = Tok { price, ..t };
    let bal = units(raw, t.decimals);
    let usd = t.price.map(|p| ((bal.parse::<f64>().unwrap_or(0.0) * p) * 100.0).round() / 100.0);
    Ok(json!({ "wallet": wallet, "chain": chain_name(chain), "chainId": chain, "token": { "address": t.address, "symbol": t.symbol, "name": t.name, "decimals": t.decimals }, "balance": bal, "raw": raw.to_string(), "priceUsd": t.price, "usd": usd }))
}

#[cfg(test)]
mod tests {
    /// Real nodes: the short request and Multicall3 give the same balances.
    #[tokio::test]
    #[ignore]
    async fn short_balances_match_multicall() {
        let http = reqwest::Client::new();
        let w = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";
        for chain in [1, 56, 137, 143, 5000, 8453] {
            let list: Vec<super::Tok> = super::token_list(&http, chain).await.iter().filter(|t| t.address != "0x0000000000000000000000000000000000000000").take(400).cloned().collect();
            let short = super::short_balances(&http, chain, w, &list.iter().map(|t| t.address.as_str()).collect::<Vec<_>>()).await.unwrap_or_else(|_| panic!("{chain} did not run it"));
            let call = super::unhex(&super::calldata("balanceOf(address)", &[super::T::Addr(w.into())]));
            let long = crate::positions::mc_balances(&http, chain, &list.iter().map(|t| (t.address.clone(), call.clone())).collect::<Vec<_>>()).await;
            // A balance can grow between the two reads (tokens that pay interest), so held or not is what must agree.
            let odd: Vec<_> = list.iter().zip(short.iter().zip(&long)).filter(|(_, (s, l))| s.is_some_and(|s| (s > 0) != l.as_ref().is_some_and(|b| b.len() >= 32 && super::word(b, 0) > 0))).map(|(t, _)| &t.address).collect();
            println!("{chain}: {} tokens, {} held, {} left to Multicall3, differ {odd:?}", list.len(), short.iter().flatten().filter(|b| **b > 0).count(), short.iter().filter(|b| b.is_none()).count());
            assert!(list.len() > 100 && odd.is_empty());
        }
    }

    /// Real users (senders in a recent block) on nine chains at one fixed block: `balances` against Multicall3 alone.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn balances_match_the_usual_way_live() {
        use futures::StreamExt;
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let one = |chain: i64| {
            let http = http.clone();
            async move {
                let list = super::token_list(&http, chain).await;
                let toks: Vec<super::Tok> = list.iter().filter(|t| t.address != "0x0000000000000000000000000000000000000000").take(1400).cloned().collect();
                let head = super::rpc(&http, chain, "eth_blockNumber", serde_json::json!([])).await.unwrap();
                let at = super::hex_u128(&head) as u64 - 4;
                let b = super::rpc(&http, chain, "eth_getBlockByNumber", serde_json::json!([format!("0x{at:x}"), true])).await.unwrap_or_default();
                let mut ws: Vec<String> = b["transactions"].as_array().into_iter().flatten().filter_map(|t| t["from"].as_str().map(String::from)).collect();
                ws.sort();
                ws.dedup();
                ws.truncate(4);
                ws.push("0xd8da6bf26964af9d7eed9e03e53415d37aa96045".into());
                let (mut same, mut bad, mut held, mut coin, mut new_ms, mut old_ms, mut skipped) = (0, 0, 0, 0, 0, 0, 0);
                for w in &ws {
                    let t = std::time::Instant::now();
                    let new = super::balances_at(&http, chain, w, &toks, Some(at)).await;
                    new_ms += t.elapsed().as_millis();
                    let of = super::unhex(&super::calldata("balanceOf(address)", &[super::T::Addr(w.clone())]));
                    let mut calls: Vec<_> = toks.iter().map(|t| (t.address.clone(), of.clone())).collect();
                    calls.push(("0xca11bde05977b3631167028862be2a173976ca11".into(), super::unhex(&super::calldata("getEthBalance(address)", &[super::T::Addr(w.clone())]))));
                    let t = std::time::Instant::now();
                    let (old, missed) = crate::missed::trial(crate::positions::mc_usual(&http, chain, &calls, Some(at))).await;
                    old_ms += t.elapsed().as_millis();
                    if !missed.is_empty() || !new.whole {
                        skipped += 1;
                        continue;
                    }
                    let old: Vec<u128> = old.iter().map(|b| b.as_ref().filter(|b| b.len() >= 32).map_or(0, |b| super::word(b, 0))).collect();
                    coin += (new.coin == old.last().copied()) as usize;
                    for ((x, o), t) in new.amounts.iter().zip(&old).zip(&toks) {
                        held += (*o > 0) as usize;
                        if x == o { same += 1 } else { bad += 1; println!("{chain} {w} {}: {x} and {o}", t.address) }
                    }
                }
                (chain, bad, format!("{} wallets x {} tokens: equal {same}, different {bad}, held {held}, gas coin equal {coin}, not compared {skipped}; per wallet new {} ms, usual {} ms", ws.len(), toks.len(), new_ms / ws.len() as u128, old_ms / ws.len() as u128))
            }
        };
        let all: Vec<_> = futures::stream::iter([1, 8453, 42161, 10, 56, 137, 43114, 130, 5000].map(one)).buffered(3).collect().await;
        all.iter().for_each(|x| println!("{}: {}", x.0, x.2));
        assert!(all.iter().all(|x| x.1 == 0));
    }

    /// One wallet, 1,400 tokens: how long the program and the short request take, five rounds each in turn.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn balance_speed_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        for chain in [1, 8453, 42161, 10, 56, 137] {
            let list = super::token_list(&http, chain).await;
            let l: Vec<String> = list.iter().map(|t| t.address.clone()).filter(|t| t != "0x0000000000000000000000000000000000000000").take(1400).collect();
            let (mut new, mut old) = (vec![], vec![]);
            for i in 0..5 {
                let ask = [(format!("0x{:040x}", 0xd8da6bf26964af9d7eed9e03e53415d3u128 + i), l.clone())];
                let t = std::time::Instant::now();
                let r = crate::held::read(&http, chain, &ask, None, std::time::Duration::from_secs(8)).await;
                new.push((t.elapsed().as_millis(), r.map_or(9999, |r| r[0].got.iter().filter(|b| b.is_none()).count())));
                let t = std::time::Instant::now();
                let r = futures::future::join_all(l.chunks(500).map(|c| { let http = http.clone(); let w = ask[0].0.clone(); async move { super::short_balances(&http, chain, &w, &c.iter().map(String::as_str).collect::<Vec<_>>()).await } })).await;
                old.push((t.elapsed().as_millis(), r.iter().filter(|x| x.is_err()).count()));
            }
            new.sort();
            old.sort();
            println!("{chain}: program (ms, left open) {new:?} | short request (ms, parts failed) {old:?}");
        }
    }

    /// The pool prices and pretended sales of a wallet, in a whole read of one chain.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn pool_sales_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        for c in [1, 8453] {
            let w = "0xd8da6bf26964af9d7eed9e03e53415d37aa96045";
            let list = super::token_list(&http, c).await;
            // Read as if they were on no list and had no price.
            let l: Vec<String> = list.iter().map(|t| t.address.clone()).take(100).collect();
            let mut rows = vec![serde_json::json!({ "address": l[5], "usd": null })];
            let t = std::time::Instant::now();
            let out = super::pool_sales(&http, c, w, &mut rows, l).await;
            println!("{c}: {} ms, {} would bring a dollar or more; first {}", t.elapsed().as_millis(), out.len(), out.first().cloned().unwrap_or_default());
            let t = std::time::Instant::now();
            let v = super::wallet_tokens_on(&http, w, vec![c], None, 0.0).await;
            println!("   whole read {} ms: total ${}, {} tokens, poolSale on {}, {}", t.elapsed().as_millis(), v["totalUsd"], v["tokens"].as_array().unwrap().len(), v["tokens"].as_array().unwrap().iter().filter(|t| !t["poolSale"].is_null()).count(), v["chainsRead"]);
        }
    }

    /// Nodes answer nothing here; what matters is what is said of the index, on a chain that has one and one that does not.
    #[tokio::test]
    async fn a_failed_index_is_a_gap_and_no_index_is_not() {
        let http = reqwest::Client::builder().proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap()).build().unwrap();
        for (c, gap) in [(8453, true), (137, false)] {
            let (v, missed) = crate::missed::trial(super::read_held(&http, c, "0x00000000000000000000000000000000000000aa", None)).await;
            assert_eq!(missed.iter().any(|m| m.1.starts_with("tokens on no list: token index")), gap, "{c} {missed:?}");
            assert_eq!(v["unlistedTokens"], "not checked");
            assert_eq!(v["tokenIndex"].as_str().unwrap().starts_with("none for this chain"), !gap, "{v}");
        }
        // The note becomes the chain's `partial` when nothing else is missing.
        let v = crate::missed::collect(async {
            crate::missed::note(8453, "tokens on no list: token index did not answer");
            let m: Vec<String> = crate::missed::so_far().into_iter().map(|m| m.1).collect();
            format!("not read: {}", m.join(", "))
        })
        .await;
        assert!(crate::extra::index_gap(&v));
    }

    #[test]
    fn a_short_request_carries_only_addresses() {
        let t = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";
        let d = super::short_call("0x1111111111111111111111111111111111111111", &[t; 500]);
        // 72 bytes of code, 36 of the question, 20 per token.
        assert_eq!(d.len(), 2 + 2 * (72 + 36 + 20 * 500));
        assert!(d.ends_with(&t[2..]));
    }

    #[test]
    fn an_index_saves_reading_the_whole_list() {
        let list: Vec<super::Tok> = (0..5000).map(|i| super::Tok { address: format!("0x{i:040x}"), symbol: "T".into(), name: "T".into(), decimals: 18, price: None }).collect();
        // Held token 4321 is far down the list, and written with capitals by the index.
        let held = [(format!("0X{:040X}", 4321).replace("0X", "0x"), 1.0, 18u32)];
        let r = super::to_read(list.clone(), Some(&held));
        assert!(r.len() == 401 && r[400].address == list[4321].address);
        assert_eq!((super::to_read(list.clone(), None).len(), super::to_read(list, Some(&[])).len()), (5000, 400));
    }

    /// KIBBLE on Base is on no list, and was left out of wallet_tokens without a word (2026-12-24). Read at a wallet that
    /// holds it for good: its own pool.
    #[tokio::test]
    #[ignore]
    async fn a_token_on_no_list_is_found_and_spam_is_counted() {
        const KIBBLE: &str = "0x64cc19a52f4d631ef5be07947caba14ae00c52eb";
        let http = reqwest::Client::new();
        let v: serde_json::Value = http.get(format!("https://api.dexscreener.com/tokens/v1/base/{KIBBLE}")).send().await.unwrap().json().await.unwrap();
        let pool = v.as_array().unwrap().iter().filter_map(|p| p["pairAddress"].as_str()).find(|p| p.len() == 42).unwrap().to_string();
        let list = super::token_list(&http, 8453).await;
        assert!(!list.iter().any(|t| t.address == KIBBLE), "it is listed now: take another token");
        let all = vec![(KIBBLE.to_string(), 1.0, 18), ("0x4200000000000000000000000000000000000006".into(), 1.0, 18), ("0x00000000000000000000000000000000000000aa".into(), 1.0, 18)];
        let (l, n, _) = super::priced_new(&http, 8453, &pool, &list, all, None).await;
        println!("{:?} and {n} without a price", l.iter().map(|x| (&x.0.symbol, x.0.price, x.1)).collect::<Vec<_>>());
        assert!(l.len() == 1 && l[0].0.symbol == "KIBBLE" && l[0].0.price.is_some() && l[0].1 > 0 && n == 1);
    }

    #[tokio::test]
    #[ignore]
    async fn live() {
        let http = reqwest::Client::new();
        let w = "0xA6a1f137D07bE21A0BF4d15B11D295A09DF04d22";
        let t = std::time::Instant::now();
        let r = super::wallet_tokens(&http, w, None, None, 0.0).await;
        println!("all chains {:?}: total ${} {} tokens; {}", t.elapsed(), r["totalUsd"], r["tokens"].as_array().unwrap().len(), r["chainsRead"]);
        for x in r["tokens"].as_array().unwrap().iter().take(5) {
            println!("  {} {} {} ${}", x["chain"], x["symbol"], x["balance"], x["usd"]);
        }
        let t = std::time::Instant::now();
        let r = super::wallet_tokens(&http, w, None, None, 0.5).await;
        println!("again (lists cached) {:?}", t.elapsed());
        let _ = r;
        let t = std::time::Instant::now();
        let b = super::token_balance(&http, w, 1, "BTB").await.unwrap();
        println!("token_balance {:?}: {} {}", t.elapsed(), b["balance"], b["token"]["symbol"]);
        let b = super::token_balance(&http, w, 8453, "native").await.unwrap();
        println!("native base: {} {}", b["balance"], b["token"]["symbol"]);
    }
}
