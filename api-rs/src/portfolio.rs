//! wallet_portfolio: what a wallet holds in the protocols BTB supports, on every EVM chain they run on, valued in USD.
//! Candidates come from the BTB registry (each protocol's tokens, receipt tokens and vaults) and from the yield
//! index (every listed Morpho vault and other ERC-4626 vaults). Balances are read on chain in JSON-RPC batches,
//! vault shares are converted to the underlying asset, prices come from DefiLlama, and Aave V3 adds supplied,
//! borrowed and the health factor per chain. Read-only, public on-chain data.

use crate::tools::{bad, opt_str, Ctx, ToolError};
use futures::future::join_all;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod venus;

const CACHE_SECS: u64 = 60;

pub(crate) fn llama_chain(id: i64) -> Option<&'static str> {
    Some(match id {
        1 => "ethereum", 10 => "optimism", 25 => "cronos", 50 => "xdc", 56 => "bsc", 100 => "xdai", 130 => "unichain", 137 => "polygon",
        143 => "monad", 146 => "sonic", 196 => "xlayer", 252 => "fraxtal", 324 => "era", 480 => "wc", 999 => "hyperliquid",
        1135 => "lisk", 1329 => "sei", 1776 => "injective", 1868 => "soneium", 2020 => "ronin", 2222 => "kava", 2818 => "morph",
        4326 => "megaeth", 4663 => "robinhood", 5000 => "mantle", 5042 => "arc", 8217 => "klaytn", 8453 => "base", 9745 => "plasma",
        34443 => "mode", 42161 => "arbitrum", 42220 => "celo", 42793 => "etherlink", 43114 => "avax", 48900 => "zircuit",
        57073 => "ink", 59144 => "linea", 80094 => "berachain", 81457 => "blast", 98866 => "plume_mainnet", 534352 => "scroll",
        _ => return None,
    })
}

pub fn chain_label(id: i64) -> String {
    match id {
        -2 => "Sui", 1 => "Ethereum", 10 => "Optimism", 25 => "Cronos", 50 => "XDC", 56 => "BNB Chain", 100 => "Gnosis", 130 => "Unichain", 137 => "Polygon",
        143 => "Monad", 146 => "Sonic", 250 => "Fantom", 81457 => "Blast", 99901 => "Elysium", 196 => "X Layer", 252 => "Fraxtal", 324 => "zkSync Era", 480 => "World Chain",
        999 => "HyperEVM", 1135 => "Lisk", 1329 => "Sei", 1776 => "Injective", 1868 => "Soneium", 1923 => "Swellchain",
        2222 => "Kava", 2818 => "Morph", 4326 => "MegaETH", 4663 => "Robinhood Chain", 5000 => "Mantle", 5042 => "Arc", 8217 => "Kaia",
        8453 => "Base", 9745 => "Plasma", 34443 => "Mode", 42161 => "Arbitrum", 42220 => "Celo", 43114 => "Avalanche",
        48900 => "Zircuit", 57073 => "Ink", 59144 => "Linea", 80094 => "Berachain", 98866 => "Plume", 534352 => "Scroll",
        _ => return format!("chain {id}"),
    }
    .to_string()
}

/// Names that are a chain's wrapped coin or a generic bridged dollar: holding them is not a position in the protocol.
const GENERIC: &[&str] = &["WETH", "WHYPE", "WBNB", "WPOL", "WAVAX", "USDC.e"];
/// Governance and utility tokens: shown as the protocol's token, not as money deposited in it.
const GOV: &[&str] = &[
    "AAVE", "LINK", "COMP", "CRV", "ENA", "FF", "FT", "MORPHO", "PENDLE", "RPL", "OGN", "SKY", "MKR", "INV", "USUAL", "SYRUP", "UP",
    "KITTEN", "SWAP", "IMU", "YB", "DBR", "OHM", "SIERRA", "LDO", "EIGEN", "REZ", "STO", "AID",
];
/// Dollar coins a protocol issues. Holding one is money in the wallet, not a deposit; what the protocol pays yield on is
/// the savings or staked version (sDAI, sUSDS, sUSDe), a token of its own.
const DOLLARS: &[&str] = &[
    "AID", "BOLD", "DAI", "DOLA", "GHO", "GREEN", "LUSD", "USD0", "USDD", "USDF", "USDS", "USDai", "USDat", "USDe", "USDf", "avUSD", "cUSD", "crvUSD",
    "frxUSD", "ftUSD", "pUSD", "thUSD",
];
/// Coins that are only held, neither dollars nor in GOV: wrapped coins, and tokens that earn nothing by themselves.
const COINS: &[&str] = &["AERO", "BTB", "BTBB", "BTCB", "CVX", "FLIP", "JANE", "RIPE", "SPXA", "WBTC", "WETH", "WHYPE", "deSPXA"];
/// Categories whose positions are not ERC-20 balances, or that have nothing to hold.
const NOT_YET: &[(&str, &str)] = &[
    ("uniswap", "LP positions: see wallet_positions"),
    ("curve-dex", "LP positions: see wallet_positions"),
    ("liquity-v2", "troves (coming next)"),
    ("polymarket", "prediction shares (coming next)"),
    ("ens", "names (coming next)"),
];

#[derive(Clone)]
struct Candidate {
    chain: i64,
    address: String,
    protocol: String,
    slug: String,
    category: String,
    name: String,
    /// The underlying asset for an ERC-4626 vault, when the index knows it.
    asset: Option<String>,
    from_index: bool,
}

fn candidates(ctx: &Ctx<'_>, markets: &[crate::store::Market]) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut protos: Vec<&Value> = crate::registry::protocols().iter().collect();
    // Issuers first, so USDC belongs to Circle and not to a protocol that merely uses it.
    protos.sort_by_key(|p| if p["category"].as_str() == Some("Stablecoin Issuer") { 0 } else { 1 });
    // vTokens are read with the Venus account, next to the debt against them.
    for p in protos.into_iter().filter(|p| p["slug"] != VENUS.slug) {
        for c in p["contracts"].as_array().into_iter().flatten() {
            let role = c["role"].as_str().unwrap_or("");
            if !matches!(role, "token" | "vault" | "staking") {
                continue;
            }
            let (Some(chain), Some(addr)) = (c["chainId"].as_i64(), c["address"].as_str()) else { continue };
            let name = c["name"].as_str().unwrap_or("").to_string();
            // USDC and USDT belong to their issuers; another protocol listing them (as collateral) is not a position.
            let foreign_dollar = (name.starts_with("USDC") || name.starts_with("USDT")) && p["category"].as_str() != Some("Stablecoin Issuer");
            if foreign_dollar || GENERIC.iter().any(|g| name.eq_ignore_ascii_case(g)) || addr.len() != 42 {
                continue;
            }
            if seen.insert((chain, addr.to_lowercase())) {
                out.push(Candidate {
                    chain,
                    address: addr.to_lowercase(),
                    protocol: p["name"].as_str().unwrap_or("").to_string(),
                    slug: p["slug"].as_str().unwrap_or("").to_string(),
                    category: p["category"].as_str().unwrap_or("").to_string(),
                    name,
                    asset: None,
                    from_index: false,
                });
            }
        }
    }
    let _ = ctx;
    for m in markets {
        let Some(addr) = m.address.as_deref().filter(|a| a.len() == 42 && a.starts_with("0x")) else { continue };
        if m.kind == "lend" {
            continue;
        }
        if seen.insert((m.chain_id, addr.to_lowercase())) {
            let slug = crate::registry::protocols()
                .iter()
                .find(|p| p["name"].as_str().map(|n| n.to_lowercase().starts_with(&m.protocol.to_lowercase())).unwrap_or(false))
                .and_then(|p| p["slug"].as_str())
                .unwrap_or("")
                .to_string();
            out.push(Candidate {
                chain: m.chain_id,
                address: addr.to_lowercase(),
                protocol: m.protocol.clone(),
                slug,
                category: if m.kind == "vault" { "Vault".into() } else { "Yield".into() },
                name: m.name.clone(),
                asset: m.asset_address.clone().map(|a| a.to_lowercase()),
                from_index: true,
            });
        }
    }
    out
}

fn pad_addr(a: &str) -> String {
    format!("{:0>64}", a.trim_prefix("0x").to_lowercase())
}
fn word(h: &str, i: usize) -> Option<&str> {
    let h = h.trim_prefix("0x");
    h.get(i * 64..(i + 1) * 64)
}
/// A 256-bit word as a decimal string (balances can exceed u128 only in theory; this keeps every digit).
fn word_dec(w: &str) -> String {
    let mut digits: Vec<u32> = vec![0];
    for c in w.chars() {
        let mut carry = c.to_digit(16).unwrap_or(0);
        for d in digits.iter_mut() {
            let v = *d * 16 + carry;
            *d = v % 10;
            carry = v / 10;
        }
        while carry > 0 {
            digits.push(carry % 10);
            carry /= 10;
        }
    }
    let s: String = digits.iter().rev().map(|d| char::from_digit(*d, 10).unwrap()).collect();
    let t = s.trim_start_matches('0');
    if t.is_empty() { "0".into() } else { t.into() }
}
fn as_f64(dec: &str, decimals: u32) -> f64 {
    dec.parse::<f64>().unwrap_or(0.0) / 10f64.powi(decimals as i32)
}

/// eth_call for many (to, data) pairs on one chain: JSON-RPC batches of 40 executed in parallel,
/// falling back to Multicall3 when a node refuses batches.
async fn calls(http: &reqwest::Client, chain: i64, reqs: &[(String, String)]) -> Result<Vec<Option<String>>, String> {
    if reqs.is_empty() {
        return Ok(vec![]);
    }
    // A few requests that run a small program each (onecall.rs); only what it leaves open is asked in batches.
    let asks: Vec<(String, Vec<u8>)> = reqs.iter().map(|(to, d)| (to.clone(), crate::launchpads::unhex(d))).collect();
    let said = crate::onecall::many(http, chain, &asks, None, 400, 3_000_000, Duration::from_secs(8)).await;
    use crate::onecall::Said;
    let open: Vec<usize> = (0..reqs.len()).filter(|&i| said[i] == Said::Open).collect();
    if open.len() == reqs.len() {
        return calls_usual(http, chain, reqs).await;
    }
    let mut out: Vec<Option<String>> = said.into_iter().map(|s| match s { Said::Yes(d) if !d.is_empty() => Some(format!("0x{}", d.iter().map(|x| format!("{x:02x}")).collect::<String>())), _ => None }).collect();
    if !open.is_empty() {
        let rest: Vec<(String, String)> = open.iter().map(|&i| reqs[i].clone()).collect();
        for (i, a) in open.into_iter().zip(calls_usual(http, chain, &rest).await?) {
            out[i] = a;
        }
    }
    Ok(out)
}

/// The usual way of `calls`.
async fn calls_usual(http: &reqwest::Client, chain: i64, reqs: &[(String, String)]) -> Result<Vec<Option<String>>, String> {
    let chunk_results = join_all(reqs.chunks(40).enumerate().map(|(ci, chunk)| async move {
        let body: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(i, (to, data))| json!({ "jsonrpc": "2.0", "id": i, "method": "eth_call", "params": [{ "to": to, "data": data }, "latest"] }))
            .collect();
        let v = crate::rpcpool::post(http, chain, &json!(body), Duration::from_secs(12)).await.unwrap_or(Value::Null);
        let mut part = vec![None; chunk.len()];
        let mut answered = vec![false; chunk.len()];
        if let Some(arr) = v.as_array() {
            for x in arr {
                let Some(i) = x["id"].as_u64().map(|i| i as usize).filter(|i| *i < part.len()) else { continue };
                if let Some(res) = x["result"].as_str() {
                    answered[i] = true;
                    part[i] = (res.len() > 2).then(|| res.to_string());
                } else if crate::missed::refused(&x["error"]) {
                    answered[i] = true;
                }
            }
        }
        // Whatever the batch left out (nodes that cap or refuse batches answer none of it) is asked again as one
        // Multicall3 call, which every node takes. zkSync Era has no Multicall3 at the shared address.
        let left: Vec<usize> = (0..chunk.len()).filter(|i| !answered[*i]).collect();
        if !left.is_empty() && chain != 324 {
            let asks: Vec<(String, Vec<u8>)> = left.iter().map(|i| (chunk[*i].0.clone(), crate::launchpads::unhex(&chunk[*i].1))).collect();
            let (res, missed) = crate::missed::trial(crate::positions::mc(http, chain, &asks)).await;
            if !missed.is_empty() {
                return Err(format!("{} did not answer", chain_label(chain)));
            }
            for (i, b) in left.into_iter().zip(res) {
                part[i] = b.map(|b| format!("0x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()));
            }
        } else if !left.is_empty() {
            let single = join_all(left.iter().map(|i| &chunk[*i]).map(|(to, data)| async move {
                let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": to, "data": data }, "latest"] }), Duration::from_secs(10)).await.ok()?;
                match v["result"].as_str() {
                    Some(s) => Some((s.len() > 2).then(|| s.to_string())),
                    None => crate::missed::refused(&v["error"]).then_some(None),
                }
            }))
            .await;
            for (i, s) in left.into_iter().zip(single) {
                match s {
                    Some(s) => part[i] = s,
                    None => crate::missed::note(chain, "on-chain reads"),
                }
            }
        }
        Ok::<(usize, Vec<Option<String>>), String>((ci, part))
    }))
    .await;
    let mut out = vec![None; reqs.len()];
    let mut any_ok = false;
    let mut last_err = String::new();
    for res in chunk_results {
        match res {
            Ok((ci, part)) => {
                any_ok = true;
                for (i, v) in part.into_iter().enumerate() {
                    out[ci * 40 + i] = v;
                }
            }
            Err(e) => last_err = e,
        }
    }
    if !any_ok {
        return Err(last_err);
    }
    if !last_err.is_empty() {
        crate::missed::note(chain, "on-chain reads");
    }
    Ok(out)
}

struct Holding {
    c: Candidate,
    raw: String,
    decimals: u32,
    symbol: String,
    /// For vaults: the asset amount the shares are worth, and the asset.
    underlying: Option<(String, String, u32, String)>, // (raw assets, asset address, asset decimals, asset symbol)
}

/// Raw balance of each token as decimal text, None where nothing is held. One program returns the held ones (held.rs); what
/// it leaves open is asked with `calls`.
async fn balances(http: &reqwest::Client, chain: i64, wallet: &str, tokens: Vec<String>) -> Result<Vec<Option<String>>, String> {
    let ask = [(wallet.to_lowercase(), tokens)];
    let got = crate::held::read(http, chain, &ask, None, Duration::from_secs(5)).await.and_then(|mut l| l.pop()).map(|r| r.got).unwrap_or_else(|| vec![None; ask[0].1.len()]);
    let open: Vec<usize> = (0..got.len()).filter(|&i| got[i].is_none()).collect();
    let mut out: Vec<Option<String>> = got.into_iter().map(|b| b.filter(|b| *b > 0).map(|b| b.to_string())).collect();
    let data = format!("0x70a08231{}", pad_addr(wallet));
    let reqs: Vec<(String, String)> = open.iter().map(|&i| (ask[0].1[i].clone(), data.clone())).collect();
    for (i, b) in open.into_iter().zip(calls(http, chain, &reqs).await?) {
        // An answer of another length is not an ERC-20 balance.
        out[i] = b.filter(|b| b.trim_prefix("0x").len() == 64).and_then(|b| word(&b, 0).map(word_dec)).filter(|d| d != "0");
    }
    Ok(out)
}

async fn scan_chain(http: &reqwest::Client, chain: i64, wallet: &str, cands: Vec<Candidate>) -> Result<Vec<Holding>, String> {
    let raws = balances(http, chain, wallet, cands.iter().map(|c| c.address.clone()).collect()).await?;
    let held: Vec<(Candidate, String)> = cands.into_iter().zip(raws).filter_map(|(c, b)| Some((c, b?))).collect();
    if held.is_empty() {
        return Ok(vec![]);
    }
    // decimals, symbol, asset() and convertToAssets(balance) for each holding.
    let mut reqs = Vec::new();
    for (c, raw) in &held {
        let amount = format!("{:0>64}", u128_hex(raw));
        reqs.push((c.address.clone(), "0x313ce567".to_string()));
        reqs.push((c.address.clone(), "0x95d89b41".to_string()));
        reqs.push((c.address.clone(), "0x38d52e0f".to_string()));
        reqs.push((c.address.clone(), format!("0x07a2d13a{amount}")));
    }
    let meta = calls(http, chain, &reqs).await?;
    let mut out = Vec::new();
    let mut assets_needed = Vec::new();
    for (i, (c, raw)) in held.into_iter().enumerate() {
        let decimals = meta[i * 4].as_deref().and_then(|h| word(h, 0)).map(|w| u32::from_str_radix(&w[56..], 16).unwrap_or(18)).unwrap_or(18);
        let symbol = meta[i * 4 + 1].as_deref().and_then(crate::swap::decode_string).unwrap_or_else(|| c.name.clone());
        let asset = meta[i * 4 + 2].as_deref().and_then(|h| word(h, 0)).map(|w| format!("0x{}", &w[24..])).or(c.asset.clone());
        let assets_raw = meta[i * 4 + 3].as_deref().and_then(|h| word(h, 0)).map(word_dec);
        let underlying = match (asset, assets_raw) {
            (Some(a), Some(r)) if a != "0x0000000000000000000000000000000000000000" => {
                assets_needed.push(a.clone());
                Some((r, a, 18, String::new()))
            }
            _ => None,
        };
        out.push(Holding { c, raw, decimals, symbol, underlying });
    }
    if !assets_needed.is_empty() {
        let reqs: Vec<(String, String)> = assets_needed.iter().flat_map(|a| [(a.clone(), "0x313ce567".to_string()), (a.clone(), "0x95d89b41".to_string())]).collect();
        let meta = calls(http, chain, &reqs).await.unwrap_or_default();
        let mut info: HashMap<String, (u32, String)> = HashMap::new();
        for (i, a) in assets_needed.iter().enumerate() {
            let d = meta.get(i * 2).cloned().flatten().as_deref().and_then(|h| word(h, 0).map(|w| u32::from_str_radix(&w[56..], 16).unwrap_or(18))).unwrap_or(18);
            let s = meta.get(i * 2 + 1).cloned().flatten().as_deref().and_then(crate::swap::decode_string).unwrap_or_default();
            info.insert(a.clone(), (d, s));
        }
        for h in out.iter_mut() {
            if let Some(u) = h.underlying.as_mut() && let Some((d, s)) = info.get(&u.1) {
                u.2 = *d;
                u.3 = s.clone();
            }
        }
    }
    Ok(out)
}

fn u128_hex(dec: &str) -> String {
    // Decimal string to hex (any length).
    let mut digits: Vec<u32> = vec![0];
    for c in dec.chars() {
        let mut carry = c.to_digit(10).unwrap_or(0);
        for d in digits.iter_mut() {
            let v = *d * 10 + carry;
            *d = v % 16;
            carry = v / 16;
        }
        while carry > 0 {
            digits.push(carry % 16);
            carry /= 16;
        }
    }
    digits.iter().rev().map(|d| char::from_digit(*d, 16).unwrap()).collect::<String>().trim_start_matches('0').to_string()
}

/// DefiLlama prices for (chain, address) pairs, in batches of 80, with a 60s in-memory TTL cache.
pub(crate) async fn prices(http: &reqwest::Client, keys: &[(i64, String)]) -> HashMap<(i64, String), f64> {
    static LLAMA_CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<(i64, String), (std::time::Instant, f64)>>> = std::sync::LazyLock::new(Default::default);
    // Live prices read from the pools (prices.rs) first; then 60s DefiLlama cache; DefiLlama HTTP only for misses.
    let mut out = crate::prices::usd_of(keys);
    {
        let c = LLAMA_CACHE.lock().unwrap();
        for (ch, a) in keys {
            let k = (*ch, a.to_lowercase());
            if !out.contains_key(&k) && let Some((at, px)) = c.get(&k) && at.elapsed() < Duration::from_secs(60) {
                out.insert(k, *px);
            }
        }
    }
    let ids: Vec<String> = keys.iter().filter(|(c, a)| !out.contains_key(&(*c, a.to_lowercase()))).filter_map(|(c, a)| llama_chain(*c).map(|s| format!("{s}:{a}"))).collect::<HashSet<_>>().into_iter().collect();
    if !ids.is_empty() {
        let pages = join_all(ids.chunks(80).map(|chunk| {
            let url = format!("https://coins.llama.fi/prices/current/{}", chunk.join(","));
            async move {
                for wait in [300, 0] {
                    if let Ok(r) = http.get(&url).timeout(Duration::from_secs(8)).send().await && let Ok(v) = r.json::<Value>().await && v["coins"].is_object() {
                        return Some(v);
                    }
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                }
                None
            }
        }))
        .await;
        if pages.iter().any(Option::is_none) {
            for c in keys.iter().filter(|(c, a)| llama_chain(*c).is_some() && !out.contains_key(&(*c, a.to_lowercase()))).map(|k| k.0).collect::<HashSet<_>>() {
                crate::missed::note(c, "prices");
            }
        }
        let rev: HashMap<&str, i64> = keys.iter().filter_map(|(c, _)| llama_chain(*c).map(|s| (s, *c))).collect();
        let now = std::time::Instant::now();
        let mut cache_updates = Vec::new();
        for p in pages.into_iter().flatten() {
            for (k, v) in p["coins"].as_object().into_iter().flatten() {
                if v["confidence"].as_f64().is_some_and(|c| c < 0.5) {
                    continue;
                }
                if let (Some((slug, addr)), Some(price)) = (k.split_once(':'), v["price"].as_f64()) && let Some(c) = rev.get(slug) {
                    let key = (*c, addr.to_lowercase());
                    out.entry(key.clone()).or_insert(price);
                    cache_updates.push((key, price));
                }
            }
        }
        if !cache_updates.is_empty() {
            let mut c = LLAMA_CACHE.lock().unwrap();
            if c.len() > 20_000 {
                c.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
            }
            for (k, px) in cache_updates {
                c.insert(k, (now, px));
            }
        }
    }
    // BTB is in no price feed: priced from a live quote, and its 1:1 tokens with it.
    let btb: Vec<&(i64, String)> = keys.iter().filter(|(c, a)| *c == 1 && crate::btb::is_btb_family(a)).collect();
    if !btb.is_empty() && let Some(p) = crate::btb::btb_price(http).await {
        for k in btb {
            out.insert((1, k.1.to_lowercase()), p / crate::btb::units_per_btb(&k.1));
        }
    }
    out
}

fn hex_u128(h: &str) -> u128 {
    let t = h.trim_prefix("0x").trim_start_matches('0');
    if t.len() > 32 { u128::MAX } else { u128::from_str_radix(if t.is_empty() { "0" } else { t }, 16).unwrap_or(0) }
}

/// EigenLayer restaking on Ethereum: StrategyManager.getDeposits(wallet) gives (strategies, shares); each strategy's
/// sharesToUnderlyingView gives the restaked amount of its underlying token (the beacon-chain strategy is native ETH).
/// Rows of (symbol, amount, usd, strategy).
async fn eigenlayer(http: &reqwest::Client, wallet: &str) -> Vec<Value> {
    const SM: &str = "0x858646372CC42E1A627fcE94aa7A7033e7CF075A";
    const BEACON: &str = "0xbeac0eeeeeeeeeeeeeeeeeeeeeeeeeeeeeebeac0";
    let missed = || crate::missed::note(1, "EigenLayer");
    let Ok(h) = crate::swap::eth_call(http, 1, SM, &format!("0x94f649dd{}", pad_addr(wallet)), None).await else {
        missed();
        return vec![];
    };
    let b = crate::launchpads::unhex(&h);
    let w = |i: usize| -> u128 { b.get(i * 32 + 16..i * 32 + 32).map(|x| u128::from_be_bytes(x.try_into().unwrap())).unwrap_or(0) };
    if b.len() < 128 {
        missed();
        return vec![];
    }
    let (o1, o2) = (w(0) as usize / 32, w(1) as usize / 32);
    let n = w(o1) as usize;
    let strategies: Vec<String> = (0..n.min(30)).map(|i| format!("0x{}", crate::launchpads::unhex(&h).get((o1 + 1 + i) * 32 + 12..(o1 + 2 + i) * 32).map(|x| x.iter().map(|y| format!("{y:02x}")).collect::<String>()).unwrap_or_default())).collect();
    let shares: Vec<u128> = (0..n.min(30)).map(|i| w(o2 + 1 + i)).collect();
    let rows = join_all(strategies.iter().zip(shares).filter(|(_, sh)| *sh > 0).map(|(st, sh)| async move {
        if st.eq_ignore_ascii_case(BEACON) {
            return Some((st.clone(), "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2".to_string(), "ETH".to_string(), 18u32, sh));
        }
        let q = format!("0x7a8b2637{:064x}", sh);
        // One retry each: under a busy overview a single failed read would otherwise drop a whole restaked balance.
        let read = |data: String| async move {
            match crate::swap::eth_call(http, 1, st, &data, None).await {
                Ok(x) => Ok(x),
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    crate::swap::eth_call(http, 1, st, &data, None).await
                }
            }
        };
        let (u, amt) = futures::join!(read("0x2495a599".into()), read(q));
        let token = format!("0x{}", &u.ok()?.trim_prefix("0x")[24..64]);
        let amount = hex_u128(&amt.ok()?);
        let (sym, dec) = futures::join!(crate::swap::eth_call(http, 1, &token, "0x95d89b41", None), crate::swap::eth_call(http, 1, &token, "0x313ce567", None));
        Some((st.clone(), token, sym.ok().and_then(|x| crate::swap::decode_string(&x)).unwrap_or_else(|| "?".into()), dec.map(|d| hex_u128(&d) as u32).unwrap_or(18), amount))
    }))
    .await;
    if rows.iter().any(Option::is_none) {
        missed();
    }
    let rows: Vec<(String, String, String, u32, u128)> = rows.into_iter().flatten().collect();
    // bEIGEN (EIGEN's backing token, 1:1) is priced as EIGEN.
    let price_key = |t: &str| if t.eq_ignore_ascii_case("0x83E9115d334D248Ce39a6f36144aEaB5b3456e75") { "0xec53bf9167f50cdeb3ae105f56099aaab9061f83".to_string() } else { t.to_lowercase() };
    let px = prices(http, &rows.iter().map(|r| (1i64, price_key(&r.1))).collect::<Vec<_>>()).await;
    rows.into_iter()
        .map(|(st, token, sym, dec, amount)| {
            let amt = amount as f64 / 10f64.powi(dec as i32);
            let usd = px.get(&(1, price_key(&token))).map(|p| amt * p);
            json!({ "chainId": 1, "chain": "Ethereum", "kind": "restaked", "name": format!("{sym} restaked"), "symbol": sym, "amount": crate::lite::format_units(&amount.to_string(), dec as usize), "usd": usd.map(r2), "strategy": st })
        })
        .collect()
}

/// Aave V3 markets the registry does not list, from Aave's own API (api.v3.aave.com, 2026-12-22). A market left out here
/// shows its deposits as plain tokens and hides the debt against them. Gnosis and Metis are missing: no node here.
const MORE_AAVE: &[(i64, &str)] = &[
    (1, "0xae05cd22df81871bc7cc2a04becfb516bfe332c8"), // Horizon
    (1, "0x0aa97c284e98396202b6a04024f5e2c65026f3c0"), // EtherFi
    (143, "0x69a5f9ad4f96ebf0a0c792dd42a01cc5c0102fef"),
    (146, "0x5362dbb1e601abf3a4c14c22ffeda64042e5eaa3"),
    (196, "0xe3f3caefdd7180f884c01e57f65df979af84f116"),
    (324, "0x78e30497a3c7527d953c6b1e3541b021a98ac43c"),
    (1868, "0xdd3d7a7d03d9fd9ef45f3e587287922ef65ca38b"),
    (4326, "0x7e324abc5de01d112afc03a584966ff199741c28"),
    (5000, "0x458f293454fe0d67ec0655f3672301301dd51422"),
    (9745, "0x925a2a7214ed92428b5b1b090f80b25700095e12"),
    (42220, "0x3e59a31363e2ad014dcbc521c4a0d5757d9f3402"),
    (57073, "0x2816cf15f6d2a220e789aa011d5ee4eb6c47feba"),
    (59144, "0xc47b8c00b0f69a36fa203ffeac0334874574a8ac"),
    (534352, "0x11fcfe756c05ad438e312a7fd934381537d3cffe"),
];

/// Other lending markets where a wallet can owe money: SparkLend and HyperLend are copies of Aave V3, Venus is not.
/// Venus also has pools with almost nothing borrowed (Optimism, Unichain and the small ones on BNB Chain and Ethereum),
/// which are not read; nor is SparkLend on Gnosis, where there is no node.
const OTHER_LENDERS: &[(i64, &str, Lender)] = &[
    (1, "0xc13e21b648a5ee794902342038ff3adab66be987", SPARK),
    (999, "0x00a89d7a5a02160f20150ebea7a2b5e4879a1a8b", HYPERLEND),
    (99901, "0xdd254b2ebabd203684f04f085ca147a038bcb025", HYPERLEND),
    (56, "0xfd36e2c2a6789db23113685031d7f16329158384", VENUS), // Core
    (56, "0xd933909a4a2b7a4638903028f44d1d38ce27c352", VENUS), // Liquid Staked BNB
    (1, "0x687a01ecf6d3907658f7a7c714749fac32336d1b", VENUS),
    (42161, "0x317c1a5739f39046e20b08ac9beea3f10fd43326", VENUS),
    (8453, "0x0c7973f9598aa62f9e03b94e92c967fd5437426c", VENUS),
];

#[derive(Clone, Copy, PartialEq)]
struct Lender {
    name: &'static str,
    slug: &'static str,
}
const AAVE: Lender = Lender { name: "Aave V3", slug: "aave-v3" };
const SPARK: Lender = Lender { name: "SparkLend", slug: "sparklend" };
const HYPERLEND: Lender = Lender { name: "HyperLend", slug: "hyperlend-pooled" };
const VENUS: Lender = Lender { name: venus::NAME, slug: "venus-core-pool" };

/// Supplied USD, borrowed USD, health factor, and one row per receipt token held.
type Account = (f64, f64, Option<f64>, Vec<Value>);

/// Asked a second time when something was not read: a chain with one public node refuses part of a full scan's burst
/// (Elysium, Plasma), and a moment later it answers.
async fn loan_account(http: &reqwest::Client, chain: i64, pool: &str, lender: Lender, wallet: &str) -> Option<Account> {
    let (account, missed) = crate::missed::trial(loan_once(http, chain, pool, lender, wallet)).await;
    if missed.is_empty() {
        return account;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    loan_once(http, chain, pool, lender, wallet).await
}

async fn loan_once(http: &reqwest::Client, chain: i64, pool: &str, lender: Lender, wallet: &str) -> Option<Account> {
    if lender == VENUS { venus::account(http, chain, pool, wallet).await } else { aave_account(http, chain, pool, lender.name, wallet).await }
}

type Reserve = (String, String, i32, String, String);

/// Cached global Aave V3 reserve metadata per (chain, pool): (underlying_lower, aToken_lower, decimals, symbol, the underlying's symbol).
async fn aave_reserves(http: &reqwest::Client, chain: i64, pool: &str, lender: &str) -> Vec<Reserve> {
    static CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<(i64, String), (std::time::Instant, Vec<Reserve>)>>> = std::sync::LazyLock::new(Default::default);
    let key = (chain, pool.to_lowercase());
    if let Some((at, rows)) = CACHE.lock().unwrap().get(&key) && at.elapsed() < Duration::from_secs(7200) {
        return rows.clone();
    }
    let Ok(l) = crate::swap::eth_call(http, chain, pool, "0xd1946dbc", None).await else {
        crate::missed::note(chain, lender);
        return vec![];
    };
    let b = crate::launchpads::unhex(&l);
    let n = b.get(32..64).map(|x| u128::from_be_bytes(x[16..].try_into().unwrap()) as usize).unwrap_or(0);
    let reserves: Vec<String> = (0..n.min(80)).filter_map(|i| b.get(64 + i * 32 + 12..64 + i * 32 + 32).map(|x| format!("0x{}", x.iter().map(|y| format!("{y:02x}")).collect::<String>()))).collect();
    if reserves.is_empty() {
        crate::missed::note(chain, lender);
        return vec![];
    }
    let data_calls: Vec<(String, String)> = reserves.iter().map(|r| (pool.to_string(), format!("0x35ea6a75{}", pad_addr(r)))).collect();
    let rd = calls(http, chain, &data_calls).await.unwrap_or_default();
    // Only a whole list is kept: a token left out, or read with the wrong decimals, would stay wrong for two hours.
    let mut whole = rd.len() == reserves.len() && rd.iter().all(Option::is_some);
    let atokens: Vec<(String, String)> = reserves.iter().zip(rd).filter_map(|(r, d)| d.and_then(|d| word(&d, 8).map(|w| (r.to_lowercase(), format!("0x{}", &w[24..64]).to_lowercase())))).collect();
    let meta_calls: Vec<(String, String)> = atokens.iter().flat_map(|(u, a)| [(a.clone(), "0x313ce567".to_string()), (a.clone(), "0x95d89b41".to_string()), (u.clone(), "0x95d89b41".to_string())]).collect();
    let metas = calls(http, chain, &meta_calls).await.unwrap_or_default();
    let rows: Vec<Reserve> = atokens
        .into_iter()
        .enumerate()
        .filter_map(|(i, (u, a))| {
            let Some(dec) = metas.get(i * 3).cloned().flatten().map(|h| hex_u128(&h) as i32) else {
                whole = false;
                return None;
            };
            let name = |k: usize| metas.get(k).cloned().flatten().and_then(|h| crate::swap::decode_string(&h));
            let sym = name(i * 3 + 1).unwrap_or_else(|| "?".into());
            let under = name(i * 3 + 2).unwrap_or_else(|| sym.clone());
            Some((u, a, dec, sym, under))
        })
        .collect();
    if !whole {
        crate::missed::note(chain, lender);
    } else if !rows.is_empty() {
        CACHE.lock().unwrap().insert(key, (std::time::Instant::now(), rows.clone()));
    }
    rows
}

/// Aave V3, or a copy of it, on one chain: (supplied USD, borrowed USD, health factor, one row per aToken held). Supplies are read from
/// the aToken balances themselves: getUserAccountData counts only deposits enabled as collateral, so a deposit with
/// collateral off would otherwise read as nothing (and its aToken as a plain wallet token).
async fn aave_account(http: &reqwest::Client, chain: i64, pool: &str, lender: &str, wallet: &str) -> Option<Account> {
    let q = format!("0xbf92857c{}", pad_addr(wallet));
    let (acct, reserves) = futures::join!(crate::swap::eth_call(http, chain, pool, &q, None), aave_reserves(http, chain, pool, lender));
    // A debt that could not be read is not a wallet without debt.
    let Some(h) = acct.ok().filter(|h| word(h, 5).is_some()) else {
        crate::missed::note(chain, lender);
        return None;
    };
    let usd = |i: usize| word(&h, i).map(word_dec).map(|d| as_f64(&d, 8)).unwrap_or(0.0);
    let (collateral, borrowed) = (usd(0), usd(1));
    let hf = (borrowed > 0.0).then(|| word(&h, 5).map(word_dec).map(|d| as_f64(&d, 18)).unwrap_or(0.0));
    let bal_calls: Vec<(String, String)> = reserves.iter().map(|(_, a, ..)| (a.clone(), format!("0x70a08231{}", pad_addr(wallet)))).collect();
    let bals = calls(http, chain, &bal_calls).await.unwrap_or_else(|_| {
        crate::missed::note(chain, lender);
        vec![]
    });
    let mut held: Vec<(String, String, String, f64, String)> = Vec::new();
    for ((u, a, dec, sym, under), raw_opt) in reserves.into_iter().zip(bals) {
        let raw = raw_opt.map(|h| hex_u128(&h)).unwrap_or(0);
        if raw == 0 {
            continue;
        }
        held.push((u, a, sym, raw as f64 / 10f64.powi(dec), under));
    }
    let px = prices(http, &held.iter().map(|h| (chain, h.0.clone())).collect::<Vec<_>>()).await;
    let mut supplied = 0.0;
    let rows: Vec<Value> = held
        .iter()
        .map(|(u, a, sym, amt, under)| {
            let v = px.get(&(chain, u.clone())).map(|p| amt * p);
            supplied += v.unwrap_or(0.0);
            // usd null: the account row carries the total; this row names the aToken so it is not counted again as
            // a wallet token.
            json!({ "chainId": chain, "chain": chain_label(chain), "kind": "aToken", "name": format!("{sym} (supplied)"), "address": a, "pool": pool.to_lowercase(), "amount": round_amount(*amt), "underlying": { "symbol": under, "amount": round_amount(*amt), "address": u }, "valueUsd": v.map(r2), "usd": Value::Null })
        })
        .collect();
    let supplied = supplied.max(collateral);
    if supplied == 0.0 && borrowed == 0.0 {
        return None;
    }
    Some((supplied, borrowed, hf, rows))
}

fn round_amount(x: f64) -> Value {
    if x == 0.0 {
        return json!(0);
    }
    let d = (6 - x.abs().log10().floor() as i32).clamp(0, 18);
    let m = 10f64.powi(d);
    json!((x * m).round() / m)
}

fn r2(x: f64) -> Value {
    crate::pools::num((x * 100.0).round() / 100.0)
}
fn amount_text(x: f64) -> String {
    if x >= 1000.0 {
        format!("{x:.2}")
    } else if x >= 1.0 {
        format!("{x:.4}")
    } else {
        format!("{x:.6}")
    }
    .trim_end_matches('0')
    .trim_end_matches('.')
    .to_string()
}

/// The coin a registry entry is about: "DAI" for "DAI (MCD_DAI)", "GHO" for "GHO stablecoin (Base, bridged)".
fn ticker(name: &str) -> &str {
    name.split([' ', '(']).next().unwrap_or("")
}

fn kind_of(h: &Holding) -> &'static str {
    let sym = h.symbol.to_uppercase();
    // Only our own registry names are trusted here: anyone can name a token DAI.
    let coin = if h.c.from_index { "" } else { ticker(&h.c.name) };
    if h.c.category == "Stablecoin Issuer" || DOLLARS.contains(&coin) {
        "stablecoin"
    } else if COINS.contains(&coin) {
        "token"
    } else if GOV.contains(&sym.as_str()) || h.c.name.to_lowercase().ends_with(" token") {
        "token"
    } else if h.underlying.is_some() || h.c.category == "Vault" {
        "vault"
    } else if h.c.category.contains("Staking") || h.c.category.contains("Restaking") {
        "staked"
    } else {
        "deposit"
    }
}

static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Value)>>> = OnceLock::new();

/// Chains no public node serves any more: said to be not covered, not "failed" on every read. Lisk: its own node's
/// address stopped resolving and the others refuse the chain (checked 2026-12-22).
pub const NO_NODE: &[i64] = &[1135];

pub async fn wallet_portfolio(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    crate::missed::collect(read_wallet(a, ctx)).await
}

async fn read_wallet(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let raw = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
    if crate::solana::is_address(raw.trim()) {
        return crate::solana::portfolio(ctx.http, raw.trim()).await.map_err(ToolError);
    }
    let wallet = raw.to_lowercase();
    if wallet.len() != 42 || !wallet.starts_with("0x") || !wallet[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad("wallet must be a 0x address"));
    }
    let only: Option<HashSet<i64>> = opt_str(a, "chains")?.map(|s| s.split(',').filter_map(|c| crate::lite::token_chain_id(c.trim())).collect());
    let key = format!("{wallet}|{:?}", only.as_ref().map(|s| { let mut v: Vec<_> = s.iter().collect(); v.sort(); v }));
    let cache = CACHE.get_or_init(Default::default);
    // Also skipped right after a change, which this short cache may not have.
    let skip_cache = flag(a, "fresh") || !crate::walletcheck::stale_chains(&wallet, crate::walletcheck::now_ms() - 75_000).is_empty();
    if let Some((t, v)) = cache.lock().ok().and_then(|m| m.get(&key).cloned()).filter(|_| !skip_cache) && t.elapsed() < Duration::from_secs(CACHE_SECS) {
        return Ok(v);
    }
    let http = ctx.http;
    let markets: Vec<crate::store::Market> = ctx.index.markets.read().await.values().cloned().collect();
    let mut by_chain: BTreeMap<i64, Vec<Candidate>> = BTreeMap::new();
    for c in candidates(ctx, &markets) {
        if only.as_ref().map(|o| o.contains(&c.chain)).unwrap_or(true) {
            by_chain.entry(c.chain).or_default().push(c);
        }
    }
    let unavailable: Vec<i64> = by_chain.keys().copied().filter(|c| NO_NODE.contains(c) || crate::txstatus::rpc_for(*c).is_none()).collect();
    by_chain.retain(|c, _| !unavailable.contains(c));
    let checked_protocols: HashSet<String> = by_chain.values().flatten().filter(|c| !c.from_index).map(|c| c.slug.clone()).collect();
    let known: HashSet<(i64, String)> = by_chain.values().flatten().map(|c| (c.chain, c.address.clone())).collect();
    let extra_chains: Vec<i64> = [1, 8453, 56, 10, 42161, 130, 4663, 5042, 57073].into_iter().filter(|c| only.as_ref().map(|o| o.contains(c)).unwrap_or(true)).collect();
    let pools: Vec<(i64, String, Lender)> = crate::registry::protocols()
        .iter()
        .filter(|p| p["slug"].as_str() == Some("aave-v3"))
        .flat_map(|p| p["contracts"].as_array().cloned().unwrap_or_default())
        .filter(|c| c["role"].as_str() == Some("pool"))
        .filter_map(|c| Some((c["chainId"].as_i64()?, c["address"].as_str()?.to_lowercase(), AAVE)))
        .chain(MORE_AAVE.iter().map(|(c, a)| (*c, a.to_string(), AAVE)))
        .chain(OTHER_LENDERS.iter().map(|(c, a, l)| (*c, a.to_string(), *l)))
        .filter(|(c, ..)| only.as_ref().map(|o| o.contains(c)).unwrap_or(true))
        .collect();

    // Smart scan: a full scan the first time (and once a day), then only the tokens the wallet held, and only on
    // chains where it sent a transaction since (its nonce moved). Chains with nothing held and no new transaction
    // cost one nonce read.
    let fresh = flag(a, "fresh");
    let now = chrono::Utc::now().timestamp();
    let mem = load_memory(ctx, &wallet).await;
    let live: Vec<i64> = by_chain.keys().copied().filter(|c| crate::txstatus::rpc_for(*c).is_some()).collect();
    let fetch_nonces = || {
        let live = live.clone();
        let w = wallet.clone();
        async move {
            join_all(live.iter().map(|c| {
                let w = w.clone();
                async move { (*c, nonce(http, *c, &w).await) }
            }))
            .await
            .into_iter()
            .collect::<HashMap<i64, Option<u64>>>()
        }
    };
    // With nothing remembered every chain is scanned anyway, so the nonces are read alongside the scan.
    let nonces_first = !mem.is_empty() && !fresh;
    let mut nonces: HashMap<i64, Option<u64>> = if nonces_first { fetch_nonces().await } else { HashMap::new() };
    let mut plan: Vec<(i64, Vec<Candidate>, bool)> = Vec::new();
    let mut lists: HashMap<i64, u64> = HashMap::new();
    let mut skipped = Vec::new();
    for (chain, cands) in by_chain {
        if crate::txstatus::rpc_for(chain).is_none() {
            continue;
        }
        // A chain that gained a lending market is read in full again.
        let list = list_hash(&cands).wrapping_add(pools.iter().filter(|(c, ..)| *c == chain).count() as u64 + crate::outside::has_loans(chain) as u64);
        let known = mem.get(&chain).filter(|m| {
            !fresh && !crate::walletcheck::stale(&wallet, chain, m.scanned_at * 1000) && m.list == list && now - m.scanned_at < FULL_EVERY_SECS && nonces.get(&chain).copied().flatten() == Some(m.nonce)
        });
        match known {
            None => {
                lists.insert(chain, list);
                plan.push((chain, cands, true))
            }
            Some(m) => {
                let held: Vec<Candidate> = cands.into_iter().filter(|c| m.held.contains(&c.address)).collect();
                if held.is_empty() {
                    skipped.push(chain);
                } else {
                    plan.push((chain, held, false));
                }
            }
        }
    }
    let full_chains: HashSet<i64> = plan.iter().filter(|p| p.2).map(|p| p.0).collect();
    let scans = join_all(plan.into_iter().map(|(chain, cands, full)| {
        let wallet = wallet.clone();
        async move { (chain, full, tokio::time::timeout(Duration::from_secs(25), scan_chain(http, chain, &wallet, cands)).await) }
    }));
    let loans = join_all(
        pools
            .iter()
            .filter(|(c, ..)| full_chains.contains(c) || !live.contains(c) || mem.get(c).map(|m| m.aave).unwrap_or(false))
            .map(|(c, p, l)| {
                let w = wallet.clone();
                async move { (*c, p.clone(), *l, loan_account(http, *c, p, *l, &w).await) }
            }),
    );
    // EigenLayer is one cheap read on Ethereum (getDeposits), so it always runs.
    // Locked positions, every Yield Basis market, and tokens no registry entry names (pairs, vaults): src/extra.rs.
    // Loans and deposits that no token shows (Compound V3, Morpho), Pendle and the Hyperliquid account: src/outside.rs.
    let hidden_loans = join_all(
        live.iter().copied().filter(|c| crate::outside::has_loans(*c) && (full_chains.contains(c) || mem.get(c).map(|m| m.aave).unwrap_or(false))).map(|c| {
            let (w, known) = (wallet.clone(), nonces.get(&c).copied().flatten());
            async move {
                let n = match known { Some(n) => Some(n), None => nonce(http, c, &w).await };
                (c, crate::outside::loans(http, c, &w, n).await)
            }
        }),
    );
    let pendle = crate::outside::pendle(http, &wallet, only.as_ref());
    let hyper = async { if only.is_none() { crate::outside::hyperliquid(http, &wallet).await } else { Default::default() } };
    let options = crate::options::held(http, &wallet, only.as_ref());
    let (hidden_loans, pendle, hyper, options, (scans, loans, late, eigen, extra)) = futures::join!(hidden_loans, pendle, hyper, options, async { futures::join!(scans, loans, async { if nonces_first { HashMap::new() } else { fetch_nonces().await } }, eigenlayer(http, &wallet), crate::extra::read(http, &wallet, &extra_chains, &known)) });
    nonces.extend(late);
    let loan_on: HashSet<i64> = loans.iter().filter(|(.., x)| x.is_some()).map(|(c, ..)| *c).chain(hidden_loans.iter().filter(|(_, f)| !f.groups.is_empty() || !f.not_counted.is_empty()).map(|(c, _)| *c)).collect();

    let mut holdings = Vec::new();
    let mut scanned = Vec::new();
    let mut failed = Vec::new();
    let mut quick = Vec::new();
    let mut updates = Vec::new();
    for (chain, full, r) in scans {
        match r {
            Ok(Ok(h)) => {
                if full {
                    scanned.push(chain);
                    let held: HashSet<String> = h.iter().map(|x| x.c.address.clone()).collect();
                    if let Some(n) = nonces.get(&chain).copied().flatten() {
                        updates.push((chain, ChainMemory { nonce: n, held, aave: loan_on.contains(&chain), scanned_at: now, list: lists.get(&chain).copied().unwrap_or(0) }));
                    }
                } else {
                    quick.push(chain);
                }
                holdings.extend(h);
            }
            _ => failed.push(chain),
        }
    }
    // What a wallet holds is only remembered from a whole read: the next reads look at nothing else for a day.
    // A token index that failed has no part in that memory, which only has registry tokens.
    let missed: HashSet<i64> = crate::missed::so_far().into_iter().filter(|m| !crate::extra::index_gap(&m.1)).map(|m| m.0).collect();
    updates.retain(|(c, _)| !missed.contains(c));
    save_memory(ctx, &wallet, updates).await;
    holdings.retain(|h| !extra.counted.contains(&(h.c.chain, h.c.address.clone())));
    let mode = if full_chains.is_empty() { "quick" } else if quick.is_empty() && skipped.is_empty() { "full" } else { "mixed" };
    // aTokens and vTokens are counted through the account totals, not as loose tokens.
    let receipts: HashSet<(i64, &str)> = loans.iter().filter_map(|(c, _, _, acct)| acct.as_ref().map(|a| (*c, a))).flat_map(|(c, a)| a.3.iter().filter_map(move |r| Some((c, r["address"].as_str()?)))).collect();
    holdings.retain(|h| !receipts.contains(&(h.c.chain, h.c.address.as_str())));
    let mut keys: Vec<(i64, String)> = Vec::new();
    for h in &holdings {
        keys.push((h.c.chain, h.c.address.clone()));
        if let Some(u) = &h.underlying {
            keys.push((h.c.chain, u.1.clone()));
        }
    }
    let px = prices(http, &keys).await;

    let mut groups: BTreeMap<String, (String, String, f64, Vec<Value>)> = BTreeMap::new();
    let mut by_kind: BTreeMap<&str, f64> = BTreeMap::new();
    let mut total = 0.0;
    for h in &holdings {
        let amount = as_f64(&h.raw, h.decimals);
        let under = h.underlying.as_ref().map(|u| (as_f64(&u.0, u.2), u));
        // Vault shares are valued from the underlying they convert to; other tokens from their own price.
        let usd = under.and_then(|(amt, u)| px.get(&(h.c.chain, u.1.clone())).map(|p| p * amt)).or_else(|| px.get(&(h.c.chain, h.c.address.clone())).map(|p| p * amount));
        // A token worth less than a cent is dust, and unpriced spam is hidden too.
        if usd.map(|u| u < 0.01).unwrap_or(h.c.from_index) {
            continue;
        }
        let kind = kind_of(h);
        if let Some(u) = usd {
            total += u;
            *by_kind.entry(kind).or_default() += u;
        }
        let mut pos = json!({
            "chainId": h.c.chain, "chain": chain_label(h.c.chain), "kind": kind, "name": h.c.name, "symbol": h.symbol,
            "address": h.c.address, "amount": amount_text(amount), "usd": usd.map(r2),
        });
        if let Some((amt, u)) = under && !u.3.is_empty() && !u.3.eq_ignore_ascii_case(&h.symbol) {
            pos["underlying"] = json!({ "symbol": u.3, "amount": amount_text(amt), "address": u.1 });
        }
        let g = groups.entry(h.c.protocol.clone()).or_insert_with(|| (h.c.slug.clone(), h.c.category.clone(), 0.0, vec![]));
        g.2 += usd.unwrap_or(0.0);
        g.3.push(pos);
    }
    let mut debt = 0.0;
    for (chain, pool, lender, acct) in loans {
        let Some((sup, bor, hf, receipts)) = acct else { continue };
        total += sup;
        debt += bor;
        *by_kind.entry("lent").or_default() += sup;
        let g = groups.entry(lender.name.into()).or_insert_with(|| (lender.slug.into(), "Lending".into(), 0.0, vec![]));
        g.2 += sup - bor;
        g.3.push(json!({
            "chainId": chain, "chain": chain_label(chain), "kind": "lent", "name": format!("{} account", lender.name), "pool": pool, "suppliedUsd": r2(sup), "borrowedUsd": r2(bor),
            "healthFactor": hf.map(|h| r2(h.min(1e6))), "usd": r2(sup - bor),
        }));
        g.3.extend(receipts);
    }
    if !eigen.is_empty() {
        let usd: f64 = eigen.iter().filter_map(|r| r["usd"].as_f64()).sum();
        total += usd;
        *by_kind.entry("restaked").or_default() += usd;
        let g = groups.entry("EigenLayer (EigenCloud)".into()).or_insert_with(|| ("eigencloud".into(), "Restaking".into(), 0.0, vec![]));
        g.2 += usd;
        g.3.extend(eigen);
    }
    let mut not_counted: Vec<Value> = Vec::new();
    for f in hidden_loans.into_iter().map(|(_, f)| f).chain([pendle, hyper, options]) {
        debt += f.debt;
        total += f.debt; // the rows below are net of what is owed; the total is what is held
        not_counted.extend(f.not_counted);
        for g in f.groups {
            total += g.usd;
            let e = groups.entry(g.protocol).or_insert_with(|| (g.slug, g.category, 0.0, vec![]));
            e.2 += g.usd;
            for p in &g.positions {
                let kind = match p["kind"].as_str() { Some("fixed") => "fixed", Some("yield") => "yield", Some("lp") => "lp", Some("perps") => "perps", Some("spot") => "spot", Some("staked") => "staked", Some("vault") => "vault", Some("option") => "option", _ => "lent" };
                *by_kind.entry(kind).or_default() += p["suppliedUsd"].as_f64().or(p["usd"].as_f64()).unwrap_or(0.0).max(0.0);
            }
            e.3.extend(g.positions);
        }
    }
    for g in extra.groups {
        for p in &g.positions {
            let u = p["usd"].as_f64().unwrap_or(0.0);
            total += u;
            *by_kind.entry(match p["kind"].as_str() { Some("locked") => "locked", Some("lp") => "lp", Some("rewards") => "rewards", _ => "vault" }).or_default() += u;
        }
        let e = groups.entry(g.protocol.clone()).or_insert_with(|| (g.slug.clone(), g.category.clone(), 0.0, vec![]));
        e.2 += g.usd;
        e.3.extend(g.positions);
    }
    let mut protocols: Vec<Value> = groups
        .into_iter()
        .map(|(name, (slug, category, usd, mut positions))| {
            positions.sort_by(|a, b| b["usd"].as_f64().unwrap_or(0.0).total_cmp(&a["usd"].as_f64().unwrap_or(0.0)));
            json!({ "protocol": name, "slug": slug, "category": category, "usd": r2(usd), "positions": positions })
        })
        .collect();
    protocols.sort_by(|a, b| b["usd"].as_f64().unwrap_or(0.0).total_cmp(&a["usd"].as_f64().unwrap_or(0.0)));

    let all: Vec<&Value> = crate::registry::protocols().iter().collect();
    let non_evm: Vec<&str> = all
        .iter()
        .filter(|p| !p["contracts"].as_array().into_iter().flatten().any(|c| c["chainId"].as_i64().is_some()))
        .filter_map(|p| p["name"].as_str())
        .collect();
    let pending: Vec<Value> = NOT_YET.iter().map(|(s, why)| json!({ "protocol": all.iter().find(|p| p["slug"].as_str() == Some(s)).and_then(|p| p["name"].as_str()).unwrap_or(s), "status": why })).collect();
    scanned.sort();
    // Every chain with a read that got no answer, and what it was when only part of the chain is missing.
    let mut parts: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for (c, what) in crate::missed::so_far() {
        parts.entry(c).or_default().push(what);
    }
    for c in &failed {
        parts.insert(*c, vec!["the whole chain".into()]);
    }
    let r = json!({
        "wallet": wallet,
        "totalUsd": r2(total), "debtUsd": r2(debt), "netUsd": r2(total - debt),
        "byKind": by_kind.into_iter().map(|(k, v)| (k.to_string(), r2(v))).collect::<Map<String, Value>>(),
        "protocols": protocols,
        "coverage": {
            "mode": mode,
            "chainsScanned": scanned.iter().map(|c| json!({ "chainId": c, "chain": chain_label(*c) })).collect::<Vec<_>>(),
            "chainsRechecked": quick.iter().map(|c| json!({ "chainId": c, "chain": chain_label(*c) })).collect::<Vec<_>>(),
            "chainsSkipped": skipped.len(),
            "howItWorks": "First look: every protocol on every chain. After that, only what the wallet held, re-scanning a chain fully when the wallet sends a transaction there, and everything once a day. Pass fresh=true to scan everything now.",
            "chainsFailed": parts.iter().map(|(c, what)| json!({ "chainId": c, "chain": chain_label(*c), "notRead": what })).collect::<Vec<_>>(),
            "chainsNotCovered": unavailable.iter().map(|c| json!({ "chainId": c, "chain": chain_label(*c) })).collect::<Vec<_>>(),
            "protocolsChecked": checked_protocols.iter().map(String::as_str).chain(pools.iter().map(|(.., l)| l.slug)).collect::<HashSet<_>>().len(),
            "vaultsChecked": markets.iter().filter(|m| m.kind != "lend" && m.address.as_deref().map(|a| a.len() == 42).unwrap_or(false)).count(),
            "otherBlockchains": non_evm,
            "notReadHereYet": pending,
            "notCounted": not_counted,
        },
        "kinds": { "fixed": "Pendle PT: a fixed yield until its date, at today's value", "yield": "Pendle YT: the yield until its date", "perps": "a Hyperliquid perps account, with its open positions", "spot": "coins on Hyperliquid", "option": "options sold (collateral locked, less what the option is worth) or held, on Greek", "locked": "locked or vote escrowed (sAERO with its votes, veYB)", "rewards": "coins earned and ready to claim (sAERO voting rewards), with the tool that claims them", "lp": "liquidity pool tokens (Uniswap V2 style), worth their share of the reserves", "lent": "supplied to a lending market (Aave, SparkLend, HyperLend, Venus: net of borrowing in usd)", "vault": "shares of a vault, worth the underlying shown", "staked": "liquid staking or restaking tokens", "deposit": "a protocol's yield or savings token", "stablecoin": "stablecoins held", "token": "a coin held in the wallet: the protocol's own token, or a wrapped coin like WBTC" },
        "notes": ["Public on-chain data, read-only. Values from DefiLlama prices; unpriced dust is hidden.", "LP positions are in wallet_positions."],
    });
    if let Ok(mut m) = cache.lock() {
        m.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(CACHE_SECS));
        m.insert(key, (Instant::now(), r.clone()));
    }
    Ok(r)
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "wallet_portfolio",
        "title": "Everything a wallet holds in DeFi",
        "description": "What a wallet holds across the protocols BTB supports, on every EVM chain they run on (about 36), or on Solana for a Solana address (SOL, tokens, Jupiter, Meteora, STKESOL, Pump coins and Pump creator fees to claim): Aave, SparkLend, HyperLend and Venus supplied and borrowed with the health factor, Compound V3 and Morpho loans and deposits, Pendle PT, YT and LP, a Hyperliquid account (perps, spot, staked HYPE, vaults), Morpho and other vault shares with the underlying, liquid staking and restaking (Lido, Rocket Pool, Renzo, Origin, StakeStone), staked AERO with its votes, daily earnings and every coin to claim, Ethena, Sky, Usual, Maple, Falcon, Inverse, Olympus and more, stablecoins and protocol tokens. Grouped by protocol with USD values, totals by kind, and which chains were scanned. LP positions are in wallet_positions. Remembers which protocols each wallet uses, so later looks are fast. Public on-chain data, read-only; cached a minute.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "An EVM address (0x...) or a Solana address." },
            "fresh": { "type": "boolean", "description": "Scan every protocol on every chain now instead of only what the wallet used (default false)." },
            "chains": { "type": "string", "description": "Optional comma-separated chains to limit the scan, e.g. \"base,ethereum\". Default: every chain." }
        }, "required": ["wallet"] },
        "annotations": read,
    })]
}

// ---- what each wallet uses, remembered ----

const FULL_EVERY_SECS: i64 = 86_400;

#[derive(Clone)]
pub struct ChainMemory {
    nonce: u64,
    /// Candidate token addresses the wallet held at the last full scan.
    held: HashSet<String>,
    aave: bool,
    scanned_at: i64,
    /// Which candidate list the full scan used: new vaults or registry tokens on the chain mean a new full scan.
    list: u64,
}

fn list_hash(cands: &[Candidate]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut v: Vec<&str> = cands.iter().map(|c| c.address.as_str()).collect();
    v.sort_unstable();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

fn flag(a: &Map<String, Value>, k: &str) -> bool {
    match a.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "true" || s == "1",
        _ => false,
    }
}

static MEMORY: OnceLock<Mutex<HashMap<String, HashMap<i64, ChainMemory>>>> = OnceLock::new();

pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS wallet_chains (
  wallet text NOT NULL, chain_id bigint NOT NULL, nonce bigint NOT NULL, held jsonb NOT NULL, aave boolean NOT NULL,
  scanned_at bigint NOT NULL, list bigint NOT NULL DEFAULT 0, PRIMARY KEY (wallet, chain_id))";

/// Drops the remembered chains of wallets nobody asked for lately (see retention.rs).
pub fn forget(keep: impl Fn(&str) -> bool) {
    if let Some(m) = MEMORY.get() && let Ok(mut m) = m.lock() {
        m.retain(|w, _| keep(w));
    }
}

async fn load_memory(ctx: &Ctx<'_>, wallet: &str) -> HashMap<i64, ChainMemory> {
    let map = MEMORY.get_or_init(Default::default);
    if let Some(m) = map.lock().ok().and_then(|m| m.get(wallet).cloned()) {
        return m;
    }
    let mut out = HashMap::new();
    if let Some(db) = &ctx.index.db {
        static READY: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
        READY.get_or_init(|| async { let _ = sqlx::query(SCHEMA).execute(db).await; }).await;
        let rows: Vec<(i64, i64, serde_json::Value, bool, i64, i64)> =
            sqlx::query_as("SELECT chain_id, nonce, held, aave, scanned_at, list FROM wallet_chains WHERE wallet = $1").bind(wallet).fetch_all(db).await.unwrap_or_default();
        for (chain, nonce, held, aave, scanned_at, list) in rows {
            let held = held.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
            out.insert(chain, ChainMemory { nonce: nonce as u64, held, aave, scanned_at, list: list as u64 });
        }
    }
    if let Ok(mut m) = map.lock() {
        m.insert(wallet.to_string(), out.clone());
    }
    out
}

async fn save_memory(ctx: &Ctx<'_>, wallet: &str, updates: Vec<(i64, ChainMemory)>) {
    if updates.is_empty() {
        return;
    }
    if let Ok(mut m) = MEMORY.get_or_init(Default::default).lock() {
        let w = m.entry(wallet.to_string()).or_default();
        for (c, mem) in &updates {
            w.insert(*c, mem.clone());
        }
    }
    if let Some(db) = ctx.index.db.clone() {
        let wallet = wallet.to_string();
        tokio::spawn(async move {
            static INIT: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
            let _ = INIT.get_or_init(|| async { let _ = sqlx::query(SCHEMA).execute(&db).await; }).await;
            let n = updates.len();
            let wallets: Vec<&str> = vec![wallet.as_str(); n];
            let chains: Vec<i64> = updates.iter().map(|(c, _)| *c).collect();
            let nonces: Vec<i64> = updates.iter().map(|(_, m)| m.nonce as i64).collect();
            let helds: Vec<Value> = updates.iter().map(|(_, m)| json!(m.held.iter().collect::<Vec<_>>())).collect();
            let aaves: Vec<bool> = updates.iter().map(|(_, m)| m.aave).collect();
            let scanned: Vec<i64> = updates.iter().map(|(_, m)| m.scanned_at).collect();
            let lists: Vec<i64> = updates.iter().map(|(_, m)| m.list as i64).collect();
            let _ = sqlx::query(
                "INSERT INTO wallet_chains (wallet, chain_id, nonce, held, aave, scanned_at, list)
                 SELECT * FROM UNNEST($1::text[], $2::bigint[], $3::bigint[], $4::jsonb[], $5::boolean[], $6::bigint[], $7::bigint[])
                 ON CONFLICT (wallet, chain_id) DO UPDATE SET nonce = EXCLUDED.nonce, held = EXCLUDED.held, aave = EXCLUDED.aave, scanned_at = EXCLUDED.scanned_at, list = EXCLUDED.list",
            )
            .bind(&wallets)
            .bind(&chains)
            .bind(&nonces)
            .bind(&helds)
            .bind(&aaves)
            .bind(&scanned)
            .bind(&lists)
            .execute(&db)
            .await;
        });
    }
}

async fn nonce(http: &reqwest::Client, chain: i64, wallet: &str) -> Option<u64> {
    let v = crate::rpcpool::post(
        http,
        chain,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getTransactionCount", "params": [wallet, "latest"] }),
        Duration::from_secs(4),
    )
    .await
    .ok()?;
    u64::from_str_radix(v["result"].as_str()?.trim_prefix("0x"), 16).ok()
}

/// For /health: portfolio answers from the last minute, and the per-wallet chain memory.
pub fn mem_stats() -> Vec<(&'static str, Value)> {
    let c = CACHE.get_or_init(Default::default).lock().map(|m| (m.len(), m.iter().map(|(k, (_, v))| k.capacity() + crate::memreport::value_bytes(v)).sum::<usize>())).unwrap_or((0, 0));
    let m = MEMORY.get_or_init(Default::default).lock().map(|m| {
        let n = m.values().map(|c| c.len()).sum::<usize>();
        (m.len(), m.values().flat_map(|c| c.values()).map(|x| 64 + x.held.iter().map(|h| h.capacity() + 32).sum::<usize>()).sum::<usize>() + n * 16)
    }).unwrap_or((0, 0));
    vec![("portfolioAnswers", crate::memreport::line(c.0, c.1)), ("walletChainMemory", crate::memreport::line(m.0, m.1))]
}

#[cfg(test)]
mod missed_reads {
    use super::*;
    use std::future::Future;

    const W: &str = "0xd8da6bf26964af9d7eed9e03e53415d37aa96045";

    /// Every request goes to a closed port: nothing answers.
    fn dead() -> reqwest::Client {
        reqwest::Client::builder().proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap()).build().unwrap()
    }

    async fn missed_in<F: Future>(f: F) -> (F::Output, Vec<(i64, String)>) {
        crate::missed::collect(async { (f.await, crate::missed::so_far()) }).await
    }

    /// AAVE_WALLET=0x... cargo test aave_everywhere -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn aave_everywhere() {
        let http = reqwest::Client::new();
        let w = std::env::var("AAVE_WALLET").unwrap().to_lowercase();
        for (c, p) in MORE_AAVE {
            let at = std::time::Instant::now();
            let (r, m) = crate::missed::trial(aave_account(&http, *c, p, "Aave V3", &w)).await;
            println!("{} reserves {} account {:?} missed {m:?} {:?}", chain_label(*c), aave_reserves(&http, *c, p, "Aave V3").await.len(), r.map(|x| (x.0, x.1, x.2)), at.elapsed());
        }
    }

    #[test]
    fn lenders_are_known_to_the_registry() {
        for (c, a, l) in OTHER_LENDERS {
            assert_eq!(*a, a.to_lowercase());
            assert!(crate::registry::protocols().iter().any(|p| p["slug"] == l.slug), "{} on {c}", l.name);
        }
    }

    #[tokio::test]
    async fn a_debt_that_cannot_be_read_is_reported() {
        let http = dead();
        for (c, pool, l) in OTHER_LENDERS {
            let (acct, m) = missed_in(loan_account(&http, *c, pool, *l, W)).await;
            assert!(acct.is_none() && m.contains(&(*c, l.name.into())), "{m:?}");
        }
        let (acct, m) = missed_in(aave_account(&http, 1, "0x87870bca3f3fd6335c3f4ce8392d69350b4fa4e2", "Aave V3", W)).await;
        assert!(acct.is_none());
        assert!(m.contains(&(1, "Aave V3".into())), "{m:?}");
        let (rows, m) = missed_in(eigenlayer(&http, W)).await;
        assert!(rows.is_empty() && m.contains(&(1, "EigenLayer".into())), "{m:?}");
    }

    #[tokio::test]
    async fn prices_and_balances_that_cannot_be_read_are_reported() {
        let http = dead();
        let (px, m) = missed_in(prices(&http, &[(42161, "0x00000000000000000000000000000000000000aa".into())])).await;
        assert!(px.is_empty() && m == vec![(42161, "prices".to_string())], "{m:?}");
        assert!(calls(&http, 10, &[("0x00000000000000000000000000000000000000aa".into(), "0x".into())]).await.is_err());
        let (_, m) = missed_in(crate::positions::mc(&http, 8453, &[("0x00000000000000000000000000000000000000aa".into(), vec![1, 2, 3, 4])])).await;
        assert_eq!(m, vec![(8453, "on-chain reads".to_string())]);
    }

    /// Registry tokens of real wallets, both ways: who holds what, and what the contracts say of themselves.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn new_and_usual_reads_agree_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let mut by: BTreeMap<i64, Vec<String>> = BTreeMap::new();
        for p in crate::registry::protocols() {
            for c in p["contracts"].as_array().into_iter().flatten() {
                if let (Some(id), Some(a)) = (c["chainId"].as_i64(), c["address"].as_str()) && a.len() == 42 && matches!(c["role"].as_str(), Some("token" | "vault" | "staking")) {
                    by.entry(id).or_default().push(a.to_lowercase());
                }
            }
        }
        let mut bad = 0;
        for c in [1, 8453, 42161, 10, 56, 137, 999, 43114] {
            let l = by.remove(&c).unwrap_or_default();
            let (mut held, mut same, mut new_ms, mut old_ms) = (0, 0, 0, 0);
            for w in [W, "0xd8da6bf26964af9d7eed9e03e53415d37aa96045", "0x28c6c06298d514db089934071355e5743bf21d60"] {
                let t = Instant::now();
                let Ok(new) = balances(&http, c, w, l.clone()).await else { println!("{c}: new gave nothing"); continue };
                new_ms += t.elapsed().as_millis();
                let data = format!("0x70a08231{}", pad_addr(w));
                let t = Instant::now();
                let (old, m) = missed_in(calls_usual(&http, c, &l.iter().map(|a| (a.clone(), data.clone())).collect::<Vec<_>>())).await;
                old_ms += t.elapsed().as_millis();
                let Some(old) = old.ok().filter(|_| m.is_empty()) else { println!("{c}: the usual way gave nothing whole"); continue };
                for (a, (n, o)) in l.iter().zip(new.iter().zip(old)) {
                    let o = o.filter(|b| b.len() == 66).map(|b| hex_u128(&b)).unwrap_or(0);
                    held += n.is_some() as usize;
                    // Balances that earn interest move between the two reads.
                    if n.is_some() == (o > 0) { same += 1 } else { bad += 1; println!("{c} {a}: {n:?} and {o}") }
                }
            }
            let q: Vec<(String, String)> = l.iter().take(150).flat_map(|a| ["0x313ce567", "0x95d89b41", "0x38d52e0f"].map(|d| (a.clone(), d.to_string()))).collect();
            let t = Instant::now();
            let new = calls(&http, c, &q).await.unwrap_or_default();
            let n_ms = t.elapsed().as_millis();
            let t = Instant::now();
            let (old, m) = missed_in(calls_usual(&http, c, &q)).await;
            let o_ms = t.elapsed().as_millis();
            let old = old.unwrap_or_default();
            let diff = if m.is_empty() && old.len() == new.len() { new.iter().zip(&old).filter(|(a, b)| a != b).count() } else { println!("{c}: usual way not whole {m:?}"); 0 };
            bad += diff;
            println!("{c}: {} tokens x 3 wallets, held {held}, equal {same}, new {} ms, usual {} ms | {} questions about the tokens: different {diff}, new {n_ms} ms, usual {o_ms} ms", l.len(), new_ms / 3, old_ms / 3, q.len());
        }
        assert_eq!(bad, 0);
    }

    #[tokio::test]
    async fn a_chain_that_does_not_answer_is_not_a_chain_never_used() {
        let http = dead();
        assert_eq!(crate::tokens::used(&http, 137, W).await, (None, 0));
        let v = crate::tokens::wallet_tokens_on(&http, W, vec![137], None, 0.0).await;
        let c = &v["chainsRead"][0];
        assert!(c["skipped"].is_null() && c["partial"].is_string(), "{c}");
    }

    fn held(category: &str, name: &str, symbol: &str, from_index: bool) -> Holding {
        let c = Candidate { chain: 1, address: String::new(), protocol: String::new(), slug: String::new(), category: category.into(), name: name.into(), asset: None, from_index };
        Holding { c, raw: "1".into(), decimals: 18, symbol: symbol.into(), underlying: None }
    }

    #[test]
    fn a_coin_in_the_wallet_is_not_a_deposit() {
        for (category, name, symbol, kind) in [
            ("CDP", "DAI (MCD_DAI)", "DAI", "stablecoin"),
            ("Lending", "GHO stablecoin (Base, CCIP-bridged) - standard ERC-20", "GHO", "stablecoin"),
            ("Basis Trading", "USDe (LayerZero OFT)", "USDe", "stablecoin"),
            ("Bridge", "BTCB", "BTCB", "token"),
            ("Dexs", "AERO token (since the 2026-10-22 launch)", "AERO", "token"),
            ("Bridge", "WBTC (ERC-20, 8 decimals)", "WBTC", "token"),
            ("Basis Trading", "sUSDe (LayerZero OFT, not a vault)", "sUSDe", "deposit"),
            ("CDP", "sUSDS (bridged, plain ERC-20, no ERC-4626)", "sUSDS", "deposit"),
            ("Lending", "vUSDC (Core Pool)", "vUSDC", "deposit"),
            ("Liquid Staking", "wstETH", "wstETH", "staked"),
        ] {
            assert_eq!(kind_of(&held(category, name, symbol, false)), kind, "{name}");
        }
        // A market from the index can carry any name, so its name decides nothing.
        assert_eq!(kind_of(&held("Yield", "DAI market", "yDAI", true)), "deposit");
    }

    /// Every token of the registry still called a deposit, so that a coin added later is not one by accident.
    #[test]
    fn registry_tokens_called_deposits_are_known() {
        const EARNING: &[&str] = &[
            "3Crv", "JAAA", "JTRSY", "LBTC", "USD3", "USD3l", "bUSD0", "cvxCRV", "deJAAA", "deJTRSY", "gOHM", "rt-bUSD0", "sOHM", "sUSDS", "sUSDat", "sUSDe", "syrupUSDC", "syrupUSDG", "syrupUSDT", "vBNB", "vBTC", "vETH", "vUSDC",
            "vUSDT", "xSWAP",
            // Private credit: what the loans pay is for the holder, though the worth is not known on chain.
            "townAIROBO", "townBATT", "townREIT",
        ];
        // Not coins: names, troves and outcome shares are NFTs or ERC-1155.
        const NOT_COINS: &[&str] = &["BaseRegistrar", "Conditional", "PositionManager", "TroveNFT"];
        for p in crate::registry::protocols() {
            for c in p["contracts"].as_array().into_iter().flatten().filter(|c| c["role"] == "token" && c["chainId"].is_i64()) {
                let name = c["name"].as_str().unwrap_or("");
                let t = ticker(name);
                // `candidates` leaves these to their issuers.
                if name.starts_with("USDC") || name.starts_with("USDT") {
                    continue;
                }
                if kind_of(&held(p["category"].as_str().unwrap_or(""), name, t, false)) == "deposit" {
                    assert!(EARNING.contains(&t) || NOT_COINS.contains(&t), "{} ({name}): a coin (DOLLARS, COINS or GOV) or a token that earns (EARNING)?", p["name"]);
                }
            }
        }
    }
}
