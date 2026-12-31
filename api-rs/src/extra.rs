//! Holdings the registry scan in portfolio.rs cannot see, because they are not plain tokens of a listed contract:
//! - locked positions held as NFTs or escrow balances (Aero sAERO, Yield Basis veYB),
//! - every Yield Basis market (read from its factory, not only the ones the registry lists), staked or not,
//! - tokens the wallet holds that no registry entry names: Uniswap V2 style pair tokens (valued from reserves) and
//!   ERC-4626 vault shares (valued from the asset they convert to). Found with Blockscout's token list, or Alchemy's
//!   on chains Blockscout does not cover.

use futures::future::join_all;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub struct Group {
    pub protocol: String,
    pub slug: String,
    pub category: String,
    pub positions: Vec<Value>,
    pub usd: f64,
}

/// What `read` found, and the token addresses it valued (the registry scan skips them, so nothing counts twice).
pub struct Found {
    pub groups: Vec<Group>,
    pub counted: HashSet<(i64, String)>,
}

fn sel(sig: &str) -> Vec<u8> {
    crate::launchpads::unhex(&crate::launchpads::selector(sig))
}
fn addr_arg(a: &str) -> Vec<u8> {
    let mut w = vec![0u8; 12];
    w.extend(crate::launchpads::unhex(a));
    w
}
fn u_arg(x: u128) -> Vec<u8> {
    let mut w = vec![0u8; 16];
    w.extend(x.to_be_bytes());
    w
}
fn call(to: &str, sig: &str, args: &[Vec<u8>]) -> (String, Vec<u8>) {
    let mut d = sel(sig);
    for a in args {
        d.extend(a);
    }
    (to.to_string(), d)
}
/// Word `i` as an f64 (exact enough for valuing).
fn word(b: &[u8], i: usize) -> Option<f64> {
    b.get(i * 32..i * 32 + 32).map(|w| w.iter().fold(0f64, |a, x| a * 256.0 + *x as f64))
}
fn word_u128(b: &[u8], i: usize) -> Option<u128> {
    b.get(i * 32 + 16..i * 32 + 32).map(|w| u128::from_be_bytes(w.try_into().unwrap()))
}
fn word_addr(b: &[u8], i: usize) -> Option<String> {
    let w = b.get(i * 32..i * 32 + 32)?;
    if w[..12].iter().any(|x| *x != 0) {
        return None;
    }
    Some(format!("0x{}", w[12..].iter().map(|x| format!("{x:02x}")).collect::<String>()))
}
fn text(b: &[u8]) -> Option<String> {
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    crate::swap::decode_string(&format!("0x{hex}"))
        .or_else(|| (b.len() == 32).then(|| String::from_utf8_lossy(b).trim_end_matches('\0').to_string()))
        .filter(|s| !s.is_empty())
}
fn r2(x: f64) -> Value {
    crate::pools::num((x * 100.0).round() / 100.0)
}
fn amount_text(x: f64) -> String {
    if x >= 1000.0 { format!("{x:.2}") } else if x >= 1.0 { format!("{x:.4}") } else { format!("{x:.6}") }
}

/// BTB's token shows as BTB and its pool token as BTB-POOL (1 BTB = 1,000,000 BTB-POOL), whatever their contracts
/// call themselves.
fn display_symbol(addr: &str, sym: &str) -> String {
    match addr {
        "0x88888888c90cd71b35830dabfd24743dbc135b51" => "BTB".into(),
        "0x88888805e7e3d5c7fb002ad98f08250e79c298dc" => "BTB-POOL".into(),
        _ => sym.to_string(),
    }
}

/// Uniswap V2 factories (registry/protocols/uniswap.json) and other known V2 forks, by chain.
fn v2_dex(chain: i64, factory: &str) -> Option<(&'static str, &'static str)> {
    let f = factory.to_lowercase();
    let uni = match chain {
        1 => "0x5c69bee701ef814a2b6a3edd4b1652cb9cc5aa6f",
        8453 | 56 => "0x8909dc15e40173ff4699343b6eb8132c65e18ec6",
        42161 => "0xf1d7cc64fb4452f05c498126312ebe29f30fbcf9",
        10 => "0x0c3c1c532f1e39edf36be9fe0be1410313e074bf",
        130 => "0x1f98400000000000000000000000000000000002",
        137 | 43114 => "0x9e5a52f57b3038f1b8eee45f28b3c1967e22799c",
        _ => "",
    };
    if f == uni {
        return Some(("Uniswap V2", "uniswap"));
    }
    match f.as_str() {
        "0xc0aee478e3658e2610c5f7a4a2e1777ce9e4f2ac" | "0xc35dadb65012ec5796536bd9864ed8773abc74c4" => Some(("SushiSwap", "sushi")),
        "0xca143ce32fe78f1f7019d7d551a6402fc5350c73" => Some(("Pancake", "pancakeswap")),
        _ => None,
    }
}

// ---- locked positions ----

const SAERO: &str = "0xbf7977e1521e9a3032bf7243ee4712f311f13915";
const AERO: &str = "0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee";
const VEYB: &str = "0x8235c179e9e84688fbd8b12295efc26834dac211";
const YB: &str = "0x01791f726b4103694969820be083196cc7c045ff";
const YB_FACTORY: &str = "0x370a449febb9411c95bf897021377fe0b7d100c0";

/// sAERO: each NFT the wallet holds and the AERO locked in it, with its votes and the coins it can claim when they
/// could be read.
async fn saero(http: &reqwest::Client, wallet: &str) -> Vec<(u128, f64, Option<(Value, Value)>)> {
    let n = crate::positions::mc(http, 8453, &[call(SAERO, "balanceOf(address)", &[addr_arg(wallet)])]).await;
    let count = n.first().cloned().flatten().and_then(|b| word_u128(&b, 0)).unwrap_or(0).min(25);
    if count == 0 {
        return vec![];
    }
    let ids: Vec<u128> = crate::positions::mc(http, 8453, &(0..count).map(|i| call(SAERO, "tokenOfOwnerByIndex(address,uint256)", &[addr_arg(wallet), u_arg(i)])).collect::<Vec<_>>())
        .await
        .into_iter()
        .filter_map(|b| b.and_then(|b| word_u128(&b, 0)))
        .collect();
    let calls: Vec<_> = ids.iter().map(|id| call(SAERO, "balanceOfNFT(uint256)", &[u_arg(*id)])).collect();
    let votes = async { tokio::time::timeout(Duration::from_secs(20), crate::aero::manage::in_wallet(http, wallet)).await.ok().flatten() };
    let (amounts, votes) = futures::join!(crate::positions::mc(http, 8453, &calls), votes);
    if votes.is_none() {
        crate::missed::note(8453, "sAERO votes and rewards");
    }
    let mut votes: HashMap<String, (Value, Value)> = votes.unwrap_or_default().into_iter().map(|x| (x.0["tokenId"].as_str().unwrap_or("").to_string(), x)).collect();
    ids.iter().zip(amounts).filter_map(|(id, b)| {
        let v = votes.remove(&id.to_string());
        // The AERO staked is what the position is worth; its voting power is less when the lock is not for good.
        let amount = match &v { Some((p, _)) => p["aeroStaked"].as_f64()?, None => word(b.as_ref()?, 0)? / 1e18 };
        Some((*id, amount, v))
    }).filter(|x| x.1 > 0.0).collect()
}

/// What a wallet's staked AERO adds to the portfolio: the position with its votes, and each coin waiting to be claimed.
fn saero_rows(wallet: &str, id: u128, amount: f64, aero_usd: Option<f64>, votes: Option<&(Value, Value)>) -> Vec<Value> {
    let name = format!("sAERO #{id}");
    let mut pos = json!({ "chainId": 8453, "chain": "Base", "kind": "locked", "name": name, "symbol": "AERO", "amount": amount_text(amount), "usd": aero_usd.map(|p| r2(p * amount)), "tokenId": id.to_string() });
    let Some((p, rewards)) = votes else { return vec![pos] };
    for k in ["permanent", "lockEnds", "expired", "canMoveInSeconds", "usdPerDay", "lastingUsdPerDay"] {
        pos[k] = p[k].clone();
    }
    pos["votes"] = p["votes"].as_array().into_iter().flatten().map(|v| json!({ "pair": v["pair"], "chain": v["chain"], "pool": v["pool"], "saero": v["saero"], "pct": v["pct"], "lastingUsdPerDay": v["lastingUsdPerDay"] })).collect();
    pos["toClaimUsd"] = rewards["usd"].clone();
    let mut out = vec![pos];
    let claim = json!({ "tool": "build_aero_claim", "arguments": { "wallet": wallet, "tokenId": id.to_string() } });
    out.extend(rewards["tokens"].as_array().into_iter().flatten().filter(|t| t["usd"].as_f64().is_some_and(|u| u >= 0.01)).map(|t| {
        let chain = t["chainId"].as_i64().unwrap_or(8453);
        json!({
            "chainId": chain, "chain": crate::portfolio::chain_label(chain), "kind": "rewards", "name": format!("{} to claim", t["symbol"].as_str().unwrap_or("?")), "symbol": t["symbol"], "address": t["token"],
            "amount": amount_text(t["amount"].as_f64().unwrap_or(0.0)), "usd": t["usd"], "from": name, "tokenId": id.to_string(), "claim": claim,
        })
    }));
    out
}

/// veYB: YB locked in the voting escrow (locked(address) answers amount and unlock time).
async fn veyb(http: &reqwest::Client, wallet: &str) -> Option<(f64, Option<i64>)> {
    let r = crate::positions::mc(http, 1, &[call(VEYB, "locked(address)", &[addr_arg(wallet)])]).await;
    let b = r.first().cloned().flatten()?;
    if b.first().is_some_and(|x| *x >= 0x80) {
        return None;
    }
    let amount = word(&b, 0)? / 1e18;
    let end = word_u128(&b, 1).filter(|e| *e < 1u128 << 40).map(|e| e as i64);
    (amount > 0.0).then_some((amount, end))
}

/// Yield Basis markets: (asset, LT share token, staker), read from the factory and kept for a day.
async fn yb_markets(http: &reqwest::Client) -> Vec<(String, String, String)> {
    static CACHE: LazyLock<Mutex<Option<(Instant, Vec<(String, String, String)>)>>> = LazyLock::new(|| Mutex::new(None));
    if let Some((at, m)) = CACHE.lock().unwrap().as_ref() && at.elapsed() < Duration::from_hours(24) {
        return m.clone();
    }
    let n = crate::positions::mc(http, 1, &[call(YB_FACTORY, "market_count()", &[])]).await;
    let count = n.first().cloned().flatten().and_then(|b| word_u128(&b, 0)).unwrap_or(0).min(100);
    if count == 0 {
        return vec![];
    }
    let rows = crate::positions::mc(http, 1, &(0..count).map(|i| call(YB_FACTORY, "markets(uint256)", &[u_arg(i)])).collect::<Vec<_>>()).await;
    // Market struct: asset, cryptopool, amm, lt, price oracle, virtual pool, staker.
    let m: Vec<(String, String, String)> = rows.into_iter().filter_map(|b| { let b = b?; Some((word_addr(&b, 0)?, word_addr(&b, 3)?, word_addr(&b, 6)?)) }).collect();
    if !m.is_empty() {
        *CACHE.lock().unwrap() = Some((Instant::now(), m.clone()));
    }
    m
}

// ---- unlisted tokens ----

/// The wallet's ERC-20s on one chain with raw balances: Blockscout PRO where it covers the chain, else Alchemy.
/// What is said of a gap that only comes from the token index: it did not answer now, or has not for a while.
const NO_ANSWER: &str = "token index did not answer";
const DOWN: &str = "token index down for a while";
/// An index failing this long is asked again with the hourly read, not every two minutes.
const LONG: Duration = Duration::from_mins(10);

/// Since when the index fails, by chain (empty wallet) and by wallet, and when it last did. At most 20,000.
static FAILING: LazyLock<Mutex<HashMap<(i64, String), (Instant, Instant)>>> = LazyLock::new(Default::default);

/// Notes that the index of a chain that has one did not answer, and returns the words for it.
pub fn index_failed(chain: i64, wallet: &str) -> &'static str {
    let mut m = FAILING.lock().unwrap();
    if m.len() > 20_000 {
        m.retain(|_, (_, last)| last.elapsed() < Duration::from_hours(2));
    }
    let now = Instant::now();
    let long = [String::new(), wallet.to_lowercase()].map(|w| {
        let e = m.entry((chain, w)).or_insert((now, now));
        if e.1.elapsed() > Duration::from_hours(2) {
            e.0 = now;
        }
        e.1 = now;
        e.0.elapsed() >= LONG
    });
    if long.contains(&true) { DOWN } else { NO_ANSWER }
}

fn index_answered(chain: i64, wallet: &str) {
    let mut m = FAILING.lock().unwrap();
    m.remove(&(chain, String::new()));
    m.remove(&(chain, wallet.to_lowercase()));
}

/// Every reason in this text is the token index. `mark` is what the reasons must say.
fn only(text: &str, mark: &[&str]) -> bool {
    // "Ethereum wallet tokens (a, b)" in the overview, "not read: a, b" elsewhere.
    let inner = text.split_once('(').and_then(|x| x.1.strip_suffix(')')).unwrap_or(text);
    !inner.is_empty() && inner.split(", ").all(|p| mark.iter().any(|m| p.contains(m)))
}

/// Whether a gap is only that the index has been down for long.
pub fn index_down_long(text: &str) -> bool {
    only(text, &[DOWN])
}

/// Whether a gap is only the index, however long.
pub fn index_gap(text: &str) -> bool {
    only(text, &[DOWN, NO_ANSWER])
}

/// Whether the chain has an index of every token a wallet holds.
pub fn has_index(chain: i64) -> bool {
    INDEXED.contains(&chain)
}

/// The list of tokens held could not be read, so pairs and vaults no registry entry names may be missing.
fn missed(chain: i64, wallet: &str) -> Vec<(String, f64, u32)> {
    crate::missed::note(chain, &format!("unlisted pairs and vaults: {}", index_failed(chain, wallet)));
    vec![]
}

/// Every ERC-20 a wallet holds on a chain with an indexer; empty on the other chains. Alchemy first: a list costs it 20 of
/// 30 million free units a month. Blockscout has 100,000 free credits a day for everything, so it is only the backup.
async fn token_list(http: &reqwest::Client, chain: i64, wallet: &str) -> Vec<(String, f64, u32)> {
    match indexed_tokens(http, chain, wallet).await {
        Some(l) => l,
        None if has_index(chain) => missed(chain, wallet),
        None => vec![],
    }
}

/// The chains with an index of every token a wallet holds.
const INDEXED: &[i64] = &[1, 10, 56, 130, 8453, 42161, 4663, 57073, 5042];

/// The same list, or None when the chain has no index or none answered.
pub async fn indexed_tokens(http: &reqwest::Client, chain: i64, wallet: &str) -> Option<Vec<(String, f64, u32)>> {
    let l = ask_index(http, chain, wallet).await;
    if l.is_some() {
        index_answered(chain, wallet);
    }
    l
}

async fn ask_index(http: &reqwest::Client, chain: i64, wallet: &str) -> Option<Vec<(String, f64, u32)>> {
    const BLOCKSCOUT: &[i64] = &[1, 10, 42161, 4663, 5042, 57073];
    // Arc: the only unlisted tokens that matter here are vaults (no known pair factory is there), and we know them all.
    if chain == crate::arcvaults::ARC && let Some(l) = crate::arcvaults::held(http, wallet).await {
        return Some(l);
    }
    let net = match chain {
        1 => "eth-mainnet",
        10 => "opt-mainnet",
        56 => "bnb-mainnet",
        130 => "unichain-mainnet",
        8453 => "base-mainnet",
        42161 => "arb-mainnet",
        4663 => "robinhood-mainnet",
        57073 => "ink-mainnet",
        // Its lists matched the balances on chain for every vault share checked (2026-12-24).
        5042 => "arc-mainnet",
        _ => return None,
    };
    if let Some(key) = crate::keys::get("ALCHEMY_KEY") && let Some(l) = alchemy_tokens(http, &format!("https://{net}.g.alchemy.com/v2/{key}"), wallet).await {
        return Some(l);
    }
    if BLOCKSCOUT.contains(&chain) && let Some(l) = blockscout_tokens(http, chain, wallet).await {
        return Some(l);
    }
    None
}

async fn blockscout_tokens(http: &reqwest::Client, chain: i64, wallet: &str) -> Option<Vec<(String, f64, u32)>> {
    let key = crate::keys::get("BLOCKSCOUT_API_KEY")?;
    let url = format!("https://api.blockscout.com/{chain}/api/v2/addresses/{wallet}/token-balances?apikey={key}");
    let v = crate::positions::blockscout_get(http, &url).await?;
    Some(v.as_array()?.iter().filter(|t| t["token"]["type"] == "ERC-20").filter_map(|t| {
        let a = t["token"]["address_hash"].as_str()?.to_lowercase();
        let raw: f64 = t["value"].as_str()?.parse().ok()?;
        let dec = t["token"]["decimals"].as_str().and_then(|d| d.parse().ok()).unwrap_or(18);
        (raw > 0.0).then_some((a, raw, dec))
    }).collect())
}

/// Alchemy lists 100 tokens a page. None when a page fails or the list does not end: half a list is not the list.
async fn alchemy_tokens(http: &reqwest::Client, url: &str, wallet: &str) -> Option<Vec<(String, f64, u32)>> {
    let mut out = Vec::new();
    let mut page: Option<String> = None;
    for _ in 0..60 {
        let mut params = vec![json!(wallet), json!("erc20")];
        params.extend(page.take().map(|k| json!({ "pageKey": k })));
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "alchemy_getTokenBalances", "params": params });
        let mut v = Value::Null;
        for wait in [400, 1200, 0] {
            if let Ok(r) = http.post(url).json(&body).timeout(Duration::from_secs(10)).send().await {
                v = r.json().await.unwrap_or(Value::Null);
            }
            if v["result"]["tokenBalances"].is_array() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(wait)).await;
        }
        out.extend(v["result"]["tokenBalances"].as_array()?.iter().filter_map(|t| {
            let a = t["contractAddress"].as_str()?.to_lowercase();
            let raw = u128::from_str_radix(t["tokenBalance"].as_str()?.trim_prefix("0x"), 16).ok()? as f64;
            (raw > 0.0).then_some((a, raw, 18))
        }));
        match v["result"]["pageKey"].as_str() {
            Some(k) if !k.is_empty() => page = Some(k.to_string()),
            _ => return Some(out),
        }
    }
    None
}

/// The first word of an answer as a number.
pub(crate) fn number(b: &[u8]) -> f64 {
    word(b, 0).unwrap_or(0.0)
}

struct Pair { lp: String, t0: String, t1: String, r0: f64, r1: f64, share: f64, dex: (&'static str, &'static str) }
struct Vault { share: String, name: String, symbol: String, asset: String, assets_raw: f64 }

/// What the shares of an unlisted vault are worth, never more than the vault says it holds. Anyone can deploy a "wUSDC"
/// that calls each share one USDC with nothing inside: a wallet holding 95 million of those was shown as 95 million dollars.
fn backed(shares_worth: f64, vault_holds: Option<f64>) -> Option<f64> {
    let worth = vault_holds.map_or(shares_worth, |h| shares_worth.min(h));
    (worth > 0.0).then_some(worth)
}

/// Which unlisted tokens are V2 pairs or ERC-4626 vaults, read on chain.
async fn classify(http: &reqwest::Client, chain: i64, tokens: &[(String, f64, u32)]) -> (Vec<Pair>, Vec<Vault>) {
    // One question to every token first: spam wallets hold thousands, and a pair or vault may be anywhere in the list.
    let probes: Vec<(String, Vec<u8>)> = tokens.iter().flat_map(|(a, _, _)| [call(a, "token0()", &[]), call(a, "asset()", &[])]).collect();
    let probed = crate::positions::mc(http, chain, &probes).await;
    let tokens: Vec<&(String, f64, u32)> = tokens.iter().zip(probed.chunks(2)).filter(|(_, r)| r.iter().any(Option::is_some)).map(|(t, _)| t).collect();
    let calls: Vec<(String, Vec<u8>)> = tokens.iter().flat_map(|(a, _, _)| {
        [call(a, "token0()", &[]), call(a, "token1()", &[]), call(a, "getReserves()", &[]), call(a, "totalSupply()", &[]), call(a, "factory()", &[]), call(a, "asset()", &[])]
    }).collect();
    let res = crate::positions::mc(http, chain, &calls).await;
    let mut pairs = Vec::new();
    let mut vault_probe = Vec::new();
    for (i, (a, raw, dec)) in tokens.iter().enumerate() {
        let g = |k: usize| res.get(i * 6 + k).cloned().flatten();
        if let (Some(t0), Some(t1), Some(rs), Some(ts)) = (g(0).and_then(|b| word_addr(&b, 0)), g(1).and_then(|b| word_addr(&b, 0)), g(2), g(3).and_then(|b| word(&b, 0))) {
            let factory = g(4).and_then(|b| word_addr(&b, 0)).unwrap_or_default();
            // Only pairs from factories we know: anyone can deploy a contract that answers token0().
            if let Some(dex) = v2_dex(chain, &factory) && ts > 0.0 {
                pairs.push(Pair { lp: a.clone(), t0, t1, r0: word(&rs, 0).unwrap_or(0.0), r1: word(&rs, 1).unwrap_or(0.0), share: raw / ts, dex });
            }
            continue;
        }
        if let Some(asset) = g(5).and_then(|b| word_addr(&b, 0)) {
            vault_probe.push((a.clone(), *raw, *dec, asset));
        }
    }
    let mut vaults = Vec::new();
    if !vault_probe.is_empty() {
        let calls: Vec<(String, Vec<u8>)> = vault_probe.iter().flat_map(|(a, raw, _, _)| [call(a, "convertToAssets(uint256)", &[u_arg(*raw as u128)]), call(a, "name()", &[]), call(a, "symbol()", &[]), call(a, "totalAssets()", &[])]).collect();
        let res = crate::positions::mc(http, chain, &calls).await;
        for (i, (a, _, _, asset)) in vault_probe.into_iter().enumerate() {
            let Some(assets_raw) = res.get(i * 4).cloned().flatten().and_then(|b| word(&b, 0)) else { continue };
            let Some(assets_raw) = backed(assets_raw, res.get(i * 4 + 3).cloned().flatten().and_then(|b| word(&b, 0))) else { continue };
            let name = res.get(i * 4 + 1).cloned().flatten().and_then(|b| text(&b)).unwrap_or_default();
            let symbol = res.get(i * 4 + 2).cloned().flatten().and_then(|b| text(&b)).unwrap_or_default();
            vaults.push(Vault { share: a, name, symbol, asset, assets_raw });
        }
    }
    (pairs, vaults)
}

/// Symbol and decimals for tokens, in one multicall.
pub async fn metas(http: &reqwest::Client, chain: i64, addrs: &[String]) -> HashMap<String, (String, u32)> {
    let calls: Vec<(String, Vec<u8>)> = addrs.iter().flat_map(|a| [call(a, "symbol()", &[]), call(a, "decimals()", &[])]).collect();
    let res = crate::positions::mc(http, chain, &calls).await;
    addrs.iter().enumerate().map(|(i, a)| {
        let sym = res.get(i * 2).cloned().flatten().and_then(|b| text(&b)).unwrap_or_else(|| "?".into());
        let dec = res.get(i * 2 + 1).cloned().flatten().and_then(|b| word_u128(&b, 0)).filter(|d| *d <= 36).unwrap_or(18) as u32;
        (a.clone(), (display_symbol(a, &sym), dec))
    }).collect()
}

/// Which protocol a vault belongs to: Yearn's by name or asset, otherwise the vault's own name.
fn vault_protocol(v: &Vault, asset_sym: &str) -> (String, String, String) {
    let n = format!("{} {}", v.name, v.symbol).to_lowercase();
    if n.contains("yearn") || v.symbol.starts_with("yv") || (v.symbol.to_lowercase().starts_with("styfi")) || asset_sym == "YFI" {
        return ("Yearn".into(), "yearn".into(), "Yield Aggregator".into());
    }
    ("Other vaults".into(), String::new(), "Vault".into())
}

/// Everything above for one wallet. `known` are the token addresses the registry scan already reads.
pub async fn read(http: &reqwest::Client, wallet: &str, chains: &[i64], known: &HashSet<(i64, String)>) -> Found {
    let wallet = wallet.to_lowercase();
    let (locks, ve, markets, lists) = futures::join!(
        saero(http, &wallet),
        veyb(http, &wallet),
        yb_markets(http),
        join_all(chains.iter().map(|c| { let w = wallet.clone(); async move { (*c, token_list(http, *c, &w).await) } })),
    );

    let mut counted: HashSet<(i64, String)> = HashSet::new();
    let mut groups: HashMap<String, Group> = HashMap::new();
    let mut add = |protocol: &str, slug: &str, category: &str, pos: Value| {
        let g = groups.entry(protocol.to_string()).or_insert_with(|| Group { protocol: protocol.into(), slug: slug.into(), category: category.into(), positions: vec![], usd: 0.0 });
        g.usd += pos["usd"].as_f64().unwrap_or(0.0);
        g.positions.push(pos);
    };

    // Yield Basis shares, held or staked (the staker holds LT shares one for one).
    let yb_addrs: HashSet<String> = markets.iter().flat_map(|(_, lt, st)| [lt.clone(), st.clone()]).collect();
    let mut yb_calls = Vec::new();
    for (_, lt, st) in &markets {
        yb_calls.push(call(lt, "balanceOf(address)", &[addr_arg(&wallet)]));
        yb_calls.push(call(st, "balanceOf(address)", &[addr_arg(&wallet)]));
        yb_calls.push(call(lt, "pricePerShare()", &[]));
    }
    let yb_res = if markets.is_empty() { vec![] } else { crate::positions::mc(http, 1, &yb_calls).await };
    let mut yb_rows: Vec<(String, f64, String)> = Vec::new();
    for (i, (asset, lt, _)) in markets.iter().enumerate() {
        let held = yb_res.get(i * 3).cloned().flatten().and_then(|b| word(&b, 0)).unwrap_or(0.0) + yb_res.get(i * 3 + 1).cloned().flatten().and_then(|b| word(&b, 0)).unwrap_or(0.0);
        let pps = yb_res.get(i * 3 + 2).cloned().flatten().and_then(|b| word(&b, 0)).unwrap_or(0.0);
        if held > 0.0 && pps > 0.0 {
            yb_rows.push((lt.clone(), held / 1e18 * pps / 1e18, asset.clone()));
        }
    }

    // Unlisted tokens, across all chains in parallel.
    let yb_assets: Vec<String> = yb_rows.iter().map(|r| r.2.clone()).collect();
    let classified: Vec<_> = join_all(lists.into_iter().filter_map(|(chain, list)| {
        let fresh: Vec<(String, f64, u32)> = list.into_iter().filter(|(a, _, _)| !known.contains(&(chain, a.clone())) && !(chain == 1 && yb_addrs.contains(a)) && a != SAERO).collect();
        (!fresh.is_empty()).then_some((chain, fresh))
    }).map(|(chain, fresh)| {
        let yb_assets = yb_assets.clone();
        async move {
            let (pairs, vaults) = classify(http, chain, &fresh).await;
            let mut need: Vec<String> = pairs.iter().flat_map(|p| [p.t0.clone(), p.t1.clone()]).chain(vaults.iter().map(|v| v.asset.clone())).collect();
            if chain == 1 {
                need.extend(yb_assets);
            }
            need.sort();
            need.dedup();
            let meta = metas(http, chain, &need).await;
            (chain, pairs, vaults, meta)
        }
    }))
    .await;
    let yb_meta = if yb_rows.is_empty() {
        HashMap::new()
    } else if let Some((_, _, _, m)) = classified.iter().find(|(c, _, _, _)| *c == 1) {
        m.clone()
    } else {
        metas(http, 1, &yb_rows.iter().map(|r| r.2.clone()).collect::<Vec<_>>()).await
    };

    // Prices for everything, in one call.
    let mut keys: Vec<(i64, String)> = vec![(8453, AERO.into()), (1, YB.into())];
    keys.extend(yb_rows.iter().map(|r| (1, r.2.clone())));
    for (chain, pairs, vaults, _) in &classified {
        keys.extend(pairs.iter().flat_map(|p| [(*chain, p.t0.clone()), (*chain, p.t1.clone())]));
        keys.extend(vaults.iter().map(|v| (*chain, v.asset.clone())));
    }
    let px = crate::portfolio::prices(http, &keys).await;

    for (id, amount, votes) in &locks {
        for pos in saero_rows(&wallet, *id, *amount, px.get(&(8453, AERO.to_string())).copied(), votes.as_ref()) {
            add("Aero", "aero", "Dexs", pos);
        }
    }
    if !locks.is_empty() {
        counted.insert((8453, SAERO.to_string()));
    }
    if let Some((amount, end)) = ve {
        let usd = px.get(&(1, YB.to_string())).map(|p| p * amount);
        let mut pos = json!({ "chainId": 1, "chain": "Ethereum", "kind": "locked", "name": "veYB lock", "symbol": "YB", "amount": amount_text(amount), "usd": usd.map(r2) });
        pos["unlocks"] = match end { Some(e) => json!(chrono::DateTime::from_timestamp(e, 0).map(|d| d.format("%Y-%m-%d").to_string())), None => json!("permanent") };
        add("Yield Basis", "yield-basis", "Leveraged Farming", pos);
        counted.insert((1, VEYB.to_string()));
    }
    for (lt, amount_raw, asset) in &yb_rows {
        // pricePerShare is asset per share at 18 decimals whatever the asset's own decimals.
        let (sym, _) = yb_meta.get(asset).cloned().unwrap_or(("?".into(), 18));
        let amount = *amount_raw;
        let usd = px.get(&(1, asset.clone())).map(|p| p * amount);
        add("Yield Basis", "yield-basis", "Leveraged Farming", json!({ "chainId": 1, "chain": "Ethereum", "kind": "vault", "name": format!("yb-{sym}"), "symbol": format!("yb-{sym}"), "address": lt, "underlying": { "symbol": sym, "amount": amount_text(amount), "address": asset }, "amount": amount_text(amount), "usd": usd.map(r2) }));
        counted.insert((1, lt.clone()));
    }

    for (chain, pairs, vaults, meta) in classified {
        let label = crate::portfolio::chain_label(chain);
        for p in pairs {
            let (s0, d0) = meta.get(&p.t0).cloned().unwrap_or(("?".into(), 18));
            let (s1, d1) = meta.get(&p.t1).cloned().unwrap_or(("?".into(), 18));
            let a0 = p.r0 * p.share / 10f64.powi(d0 as i32);
            let a1 = p.r1 * p.share / 10f64.powi(d1 as i32);
            // A side with no market price counts as nothing: a thin pool's own price is not money anyone can get.
            let usd = match (px.get(&(chain, p.t0.clone())), px.get(&(chain, p.t1.clone()))) {
                (Some(x), Some(y)) => Some(a0 * x + a1 * y),
                (Some(x), None) => Some(a0 * x),
                (None, Some(y)) => Some(a1 * y),
                _ => None,
            };
            let Some(usd) = usd.filter(|u| *u >= 0.01) else { continue };
            add(p.dex.0, p.dex.1, "Dexs", json!({
                "chainId": chain, "chain": label, "kind": "lp", "name": format!("{s0}-{s1}"), "symbol": format!("{s0}-{s1}"), "address": p.lp,
                "tokens": [{ "symbol": s0, "amount": amount_text(a0) }, { "symbol": s1, "amount": amount_text(a1) }], "amount": format!("{} {s0} + {} {s1}", amount_text(a0), amount_text(a1)), "usd": r2(usd),
            }));
            counted.insert((chain, p.lp));
        }
        for v in vaults {
            let (asym, adec) = meta.get(&v.asset).cloned().unwrap_or(("?".into(), 18));
            let amount = v.assets_raw / 10f64.powi(adec as i32);
            let Some(usd) = px.get(&(chain, v.asset.clone())).map(|p| p * amount).filter(|u| *u >= 0.01) else { continue };
            let (protocol, slug, category) = vault_protocol(&v, &asym);
            add(&protocol, &slug, &category, json!({
                "chainId": chain, "chain": label, "kind": "vault", "name": if v.name.is_empty() { v.symbol.clone() } else { v.name.clone() }, "symbol": v.symbol, "address": v.share,
                "underlying": { "symbol": asym, "amount": amount_text(amount), "address": v.asset }, "amount": amount_text(amount), "usd": r2(usd),
            }));
            counted.insert((chain, v.share));
        }
    }

    let mut groups: Vec<Group> = groups.into_values().collect();
    for g in &mut groups {
        g.positions.sort_by(|a, b| b["usd"].as_f64().unwrap_or(0.0).total_cmp(&a["usd"].as_f64().unwrap_or(0.0)));
    }
    Found { groups, counted }
}

#[cfg(test)]
mod token_list_tests {
    use super::*;

    #[test]
    fn an_empty_vault_is_worth_nothing() {
        assert_eq!(backed(95_144_743.0, Some(0.0)), None);
        assert_eq!(backed(100.0, Some(5_000.0)), Some(100.0));
        assert_eq!(backed(100.0, Some(40.0)), Some(40.0));
        // A vault that does not answer is left as it was.
        assert_eq!(backed(100.0, None), Some(100.0));
    }

    #[test]
    fn staked_aero_brings_its_votes_and_every_coin_to_claim() {
        let votes = (
            json!({ "tokenId": "40", "aeroStaked": 100.0, "permanent": true, "lastingUsdPerDay": 0.5, "votes": [{ "pair": "WETH-USDC", "chain": "base", "gauge": "0xab", "saero": 100.0 }] }),
            json!({ "usd": 5.0, "tokens": [{ "chainId": 8453, "token": "0xaa", "symbol": "USDC", "amount": 5.0, "usd": 5.0 }, { "chainId": 57073, "token": "0xbb", "symbol": "DUST", "amount": 1.0, "usd": 0.001 }, { "chainId": 8453, "token": "0xcc", "symbol": "NOPX", "amount": 1.0, "usd": null }] }),
        );
        let r = saero_rows("0xw", 40, 100.0, Some(0.5), Some(&votes));
        assert_eq!(r.len(), 2, "{r:?}");
        assert!(r[0]["usd"] == 50.0 && r[0]["toClaimUsd"] == 5.0 && r[0]["votes"][0]["pair"] == "WETH-USDC" && r[0]["lastingUsdPerDay"] == 0.5);
        assert!(r[1]["kind"] == "rewards" && r[1]["usd"] == 5.0 && r[1]["from"] == "sAERO #40" && r[1]["claim"]["arguments"]["tokenId"] == "40");
        // Votes not read: the position is still there, without them.
        let r = saero_rows("0xw", 40, 100.0, None, None);
        assert!(r.len() == 1 && r[0]["usd"].is_null() && r[0]["votes"].is_null());
    }

    #[test]
    fn a_failing_index_is_told_from_other_gaps() {
        const C: i64 = -7;
        assert_eq!(index_failed(C, "0xAA"), NO_ANSWER);
        // Ten minutes of failing, and one answer, set by hand.
        let ago = |m: u64| Instant::now().checked_sub(Duration::from_mins(m)).unwrap();
        FAILING.lock().unwrap().insert((C, String::new()), (ago(11), ago(1)));
        assert_eq!(index_failed(C, "0xbb"), DOWN);
        index_answered(C, "0xbb");
        assert_eq!(index_failed(C, "0xbb"), NO_ANSWER);
        assert!(index_down_long(&format!("Ethereum wallet tokens (not read: tokens on no list: {DOWN})")));
        assert!(!index_down_long(&format!("Base protocols (Aave V3, unlisted pairs and vaults: {DOWN})")));
        assert!(!index_down_long("chain timed out") && !index_down_long(&format!("x: {NO_ANSWER}")) && index_gap(&format!("x: {NO_ANSWER}")) && !index_gap(""));
        assert!(has_index(8453) && !has_index(137));
    }
    use axum::{routing::post, Json, Router};

    async fn serve(pages: usize, broken: Option<usize>) -> String {
        let app = Router::new().route("/", post(move |Json(b): Json<Value>| async move {
            let n: usize = b["params"][2]["pageKey"].as_str().and_then(|k| k.parse().ok()).unwrap_or(0);
            if broken == Some(n) {
                return Json(json!({ "error": { "message": "rate limited" } }));
            }
            let mut r = json!({ "tokenBalances": [{ "contractAddress": format!("0xAB{n}"), "tokenBalance": "0x5" }, { "contractAddress": "0xzero", "tokenBalance": "0x0" }] });
            if n + 1 < pages {
                r["pageKey"] = json!((n + 1).to_string());
            }
            Json(json!({ "result": r }))
        }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        url
    }

    #[tokio::test]
    async fn every_page_is_read_or_none_is_kept() {
        let http = reqwest::Client::new();
        let all = alchemy_tokens(&http, &serve(3, None).await, "0x1").await.unwrap();
        assert_eq!(all.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["0xab0", "0xab1", "0xab2"]);
        assert!(alchemy_tokens(&http, &serve(3, Some(1)).await, "0x1").await.is_none(), "a page that fails");
        assert!(alchemy_tokens(&http, &serve(1000, None).await, "0x1").await.is_none(), "a list that never ends");
    }
}
