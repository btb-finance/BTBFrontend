//! EVM token launchpads: launch a coin from the creator's wallet with BTB's share of fees built in, and claim the
//! creator's fees. Nothing here signs or sends; every build returns transactions, a dry run and a sign link.

use crate::signlink::with_sign_link;
use crate::swap;
use serde_json::{json, Value};
use sha3::{Digest, Keccak256};
use std::time::Duration;

/// BTB's EVM wallet for its share of launchpad fees (override with BTB_EVM_TREASURY).
pub const BTB_EVM_TREASURY: &str = "0xfed2Ff614E0289D41937139730B49Ee158D02299";

pub fn treasury() -> String {
    std::env::var("BTB_EVM_TREASURY").ok().map(|s| s.trim().to_string()).filter(|s| is_addr(s)).unwrap_or_else(|| BTB_EVM_TREASURY.to_string())
}

/// BTB's share in basis points of what the creator would otherwise get (BTB_LAUNCH_SHARE_BPS, default 10%).
pub fn share_bps() -> u32 {
    std::env::var("BTB_LAUNCH_SHARE_BPS").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(1000).min(5000)
}

pub fn is_addr(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn keccak(b: &[u8]) -> [u8; 32] {
    Keccak256::digest(b).into()
}

pub fn selector(sig: &str) -> String {
    hex(&keccak(sig.as_bytes())[..4])
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Vec<u8> {
    let s = s.trim_prefix("0x");
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect()
}

// ---- a small ABI encoder ----

#[derive(Clone)]
pub enum T {
    Addr(String),
    U(u128),
    Bool(bool),
    B32([u8; 32]),
    Str(String),
    Bytes(Vec<u8>),
    Arr(Vec<T>),
    Tup(Vec<T>),
}

impl T {
    fn dynamic(&self) -> bool {
        match self {
            T::Str(_) | T::Bytes(_) | T::Arr(_) => true,
            T::Tup(v) => v.iter().any(T::dynamic),
            _ => false,
        }
    }
}

fn word_u(x: u128) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[16..].copy_from_slice(&x.to_be_bytes());
    w
}

fn enc_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = word_u(b.len() as u128).to_vec();
    out.extend_from_slice(b);
    out.resize(32 + b.len().div_ceil(32) * 32, 0);
    out
}

/// abi.encode of a list of values (a tuple's fields).
pub fn encode(items: &[T]) -> Vec<u8> {
    let head_len: usize = items.iter().map(|t| if t.dynamic() { 32 } else { static_len(t) }).sum();
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    for t in items {
        if t.dynamic() {
            head.extend_from_slice(&word_u((head_len + tail.len()) as u128));
            tail.extend(enc_one(t));
        } else {
            head.extend(enc_one(t));
        }
    }
    head.extend(tail);
    head
}

fn static_len(t: &T) -> usize {
    match t {
        T::Tup(v) => v.iter().map(static_len).sum(),
        _ => 32,
    }
}

fn enc_one(t: &T) -> Vec<u8> {
    match t {
        T::Addr(a) => {
            let mut w = [0u8; 32];
            let b = unhex(a);
            w[32 - b.len().min(20)..].copy_from_slice(&b[..b.len().min(20)]);
            w.to_vec()
        }
        T::U(x) => word_u(*x).to_vec(),
        T::Bool(b) => word_u(*b as u128).to_vec(),
        T::B32(b) => b.to_vec(),
        T::Str(s) => enc_bytes(s.as_bytes()),
        T::Bytes(b) => enc_bytes(b),
        T::Arr(v) => {
            let mut out = word_u(v.len() as u128).to_vec();
            out.extend(encode(v));
            out
        }
        T::Tup(v) => encode(v),
    }
}

pub fn calldata(sig: &str, args: &[T]) -> String {
    format!("0x{}{}", selector(sig), hex(&encode(args)))
}

// ---- chain reads ----

pub(crate) async fn call(http: &reqwest::Client, chain: i64, to: &str, data: &str) -> Result<Vec<u8>, String> {
    swap::eth_call(http, chain, to, data, None).await.map(|h| unhex(&h))
}

pub(crate) fn word(b: &[u8], i: usize) -> u128 {
    b.get(i * 32 + 16..i * 32 + 32).map(|s| u128::from_be_bytes(s.try_into().unwrap())).unwrap_or(0)
}

pub(crate) fn word_addr(b: &[u8], i: usize) -> String {
    b.get(i * 32 + 12..i * 32 + 32).map(|s| format!("0x{}", hex(s))).unwrap_or_default()
}

pub(crate) fn eth(wei: u128) -> String {
    crate::lite::format_units(&wei.to_string(), 18)
}

/// A dry run from the wallet: "passed", or "reverted" with the revert data so a custom error can be read.
pub(crate) async fn simulate(http: &reqwest::Client, chain: i64, from: &str, to: &str, data: &str, value: u128) -> Value {
    let mut c = json!({ "from": from, "to": to, "data": data });
    if value > 0 {
        c["value"] = json!(format!("0x{value:x}"));
    }
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [c, "latest"] }), Duration::from_secs(20)).await;
    match r {
        Ok(v) if v.get("error").is_none() => json!({ "status": "passed", "result": v["result"] }),
        Ok(v) => {
            let msg = v["error"]["message"].as_str().unwrap_or("reverted");
            let reason = if msg.contains("insufficient funds") || msg.contains("OutOfFunds") { "The wallet does not hold enough ETH (or BNB) for this and gas.".to_string() } else { msg.chars().take(200).collect() };
            json!({ "status": "reverted", "reason": reason, "data": v["error"]["data"] })
        }
        Err(e) => json!({ "status": "reverted", "reason": e }),
    }
}

pub(crate) fn tx(chain: i64, from: &str, to: &str, data: &str, value: u128, label: &str) -> Value {
    json!({ "step": 1, "label": label, "chainId": chain, "from": from, "to": to, "data": data, "value": format!("0x{value:x}") })
}

// ---- Clanker v5 ----

struct ClankerChain {
    id: i64,
    name: &'static str,
    factory: &'static str,
    escrow: &'static str,
    native: &'static str,
}

const CLANKER: &[ClankerChain] = &[
    ClankerChain { id: 8453, name: "base", factory: "0x572e88D3cD7f23E4241EB6ceDD96667271bF09A0", escrow: "0x5dd237d1f716C65426CCd2FAe82B95109825FA61", native: "ETH" },
    ClankerChain { id: 56, name: "bsc", factory: "0xcA111dcdd2cE924c3378d6514fDCbC46217bcA16", escrow: "0xFBB6e837A2eA96d6b4beb4788c2749Cf34A997e7", native: "BNB" },
    ClankerChain { id: 4663, name: "robinhood", factory: "0xcA111dcdd2cE924c3378d6514fDCbC46217bcA16", escrow: "0xFBB6e837A2eA96d6b4beb4788c2749Cf34A997e7", native: "ETH" },
    ClankerChain { id: 143, name: "monad", factory: "0xcA111dcdd2cE924c3378d6514fDCbC46217bcA16", escrow: "0xFBB6e837A2eA96d6b4beb4788c2749Cf34A997e7", native: "MON" },
];

const CLANKER_PARAMS: &str = "(address,(address,address,uint16,bool)[],string,string,string,bytes32,address,uint64,uint64,bool,string[],string[],(uint32,uint32,uint32,uint32,uint32,uint32,uint256),address,address,bool)";

pub struct Launch {
    pub wallet: String,
    pub chain: String,
    pub name: String,
    pub symbol: String,
    pub uri: String,
    pub image: String,
    pub description: String,
    pub tax_pct: f64,
}

fn clanker_chain(chain: &str) -> Option<&'static ClankerChain> {
    let id = crate::lite::token_chain_id(chain)?;
    CLANKER.iter().find(|c| c.id == id)
}

#[allow(clippy::too_many_arguments)]
fn clanker_params(l: &Launch, salt: [u8; 32], version: u128, deadline: u128, tax: u128, btb_share: u128, btb: &str) -> T {
    let mut keys = Vec::new();
    let mut vals = Vec::new();
    for (k, v) in [("image", &l.image), ("description", &l.description)] {
        if !v.is_empty() {
            keys.push(T::Str(k.into()));
            vals.push(T::Str(v.clone()));
        }
    }
    T::Tup(vec![
        T::Addr(l.wallet.clone()),
        T::Arr(vec![]),
        T::Str(l.name.clone()),
        T::Str(l.symbol.clone()),
        T::Str(l.uri.clone()),
        T::B32(salt),
        T::Addr("0x0000000000000000000000000000000000000000".into()),
        T::U(version),
        T::U(deadline),
        T::Bool(true),
        T::Arr(keys),
        T::Arr(vals),
        T::Tup(vec![T::U(tax), T::U(tax), T::U(100_000_000 - btb_share), T::U(0), T::U(0), T::U(btb_share), T::U(0)]),
        T::Addr(l.wallet.clone()),
        T::Addr(if btb_share > 0 { btb.to_string() } else { "0x0000000000000000000000000000000000000000".into() }),
        T::Bool(true),
    ])
}

/// Finds a creatorSalt whose token address ends in cccc: CREATE2(deployer, keccak(abi.encode(creator, salt)), initCodeHash).
fn mine_salt(creator: &str, deployer: &str, init_hash: &[u8]) -> Option<([u8; 32], String)> {
    let mut seed = [0u8; 16];
    getrandom::fill(&mut seed).ok()?;
    let dep = unhex(deployer);
    let mut pre = vec![0xffu8];
    pre.extend_from_slice(&dep);
    for i in 0u64..4_000_000 {
        let mut salt = [0u8; 32];
        salt[..16].copy_from_slice(&seed);
        salt[24..].copy_from_slice(&i.to_be_bytes());
        let scoped = keccak(&encode(&[T::Addr(creator.into()), T::B32(salt)]));
        let mut buf = pre.clone();
        buf.extend_from_slice(&scoped);
        buf.extend_from_slice(init_hash);
        let h = keccak(&buf);
        if h[30] == 0xcc && h[31] == 0xcc {
            return Some((salt, format!("0x{}", hex(&h[12..]))));
        }
    }
    None
}

pub async fn build_clanker_launch(http: &reqwest::Client, l: Launch) -> Result<Value, String> {
    let c = clanker_chain(&l.chain).ok_or("Clanker launches are available on base, bsc, robinhood and monad.")?;
    let f = c.factory;
    let q: Vec<String> = ["configVersion()", "nativeLaunchFee()", "launchCreationEnabled()", "tokenDeployer()"].iter().map(|s| format!("0x{}", selector(s))).collect();
    let (version, fee, enabled, deployer) = futures::join!(call(http, c.id, f, &q[0]), call(http, c.id, f, &q[1]), call(http, c.id, f, &q[2]), call(http, c.id, f, &q[3]));
    let (version, fee, deployer) = (word(&version?, 0), word(&fee?, 0), word_addr(&deployer?, 0));
    if word(&enabled?, 0) == 0 {
        return Err("Clanker has paused new launches on this chain right now.".into());
    }
    let tax_pct = l.tax_pct.clamp(1.0, 10.0);
    let tax = (tax_pct * 1_000_000.0).round() as u128;
    let bps = share_bps() as u128;
    let btb_share = bps * 10_000;
    let btb = treasury();
    let deadline = (chrono::Utc::now().timestamp() + 1800) as u128;
    let probe = clanker_params(&l, [0u8; 32], version, deadline, tax, btb_share, &btb);
    let h = call(http, c.id, f, &calldata(&format!("launchTokenInitCodeHash({CLANKER_PARAMS})"), &[probe])).await?;
    let init_hash = h.get(..32).ok_or("Clanker did not return the token init code hash.")?.to_vec();
    let (salt, token) = tokio::task::spawn_blocking({
        let (w, d) = (l.wallet.clone(), deployer.clone());
        move || mine_salt(&w, &d, &init_hash)
    })
    .await
    .map_err(|e| e.to_string())?
    .ok_or("Could not find a token address ending in cccc; try again.")?;
    let params = clanker_params(&l, salt, version, deadline, tax, btb_share, &btb);
    let data = calldata(&format!("createLaunch({CLANKER_PARAMS})"), &[params]);
    let sim = simulate(http, c.id, &l.wallet, f, &data, fee).await;
    let sim_out = json!({ "status": sim["status"], "reason": sim.get("reason") });
    let label = format!("Launch {} on Clanker ({})", l.symbol, c.name);
    let r = json!({
        "launchpad": "clanker", "chain": c.name, "chainId": c.id, "factory": f,
        "coin": { "address": token, "name": l.name, "symbol": l.symbol, "metadataUri": l.uri, "image": l.image, "link": format!("https://www.clanker.world/clanker/{token}") },
        "tax": { "buyPct": tax_pct, "sellPct": tax_pct, "note": "Every buy and sell pays this tax. Clanker keeps its protocol cut (10% of the tax, at least 0.5% of the trade); the rest goes to the creator and BTB." },
        "creatorFees": { "creator": l.wallet, "creatorPct": 100.0 - bps as f64 / 100.0, "btb": btb, "btbPct": bps as f64 / 100.0, "claim": "build_launch_claim with launchpad clanker" },
        "launchFee": format!("{} {}", eth(fee), c.native), "deadline": deadline as u64,
        "simulation": sim_out, "transactions": [tx(c.id, &l.wallet, f, &data, fee, &label)],
        "warnings": ["Send within 30 minutes (the launch has a deadline).", "Most new coins lose almost all their value."],
    });
    let sims = vec![Some(r["simulation"].clone())];
    Ok(with_sign_link(r, &format!("Launch {} on Clanker", l.symbol), &l.wallet, &sims, None))
}

/// The wallet's unclaimed Clanker v5 rewards (native coin) on every supported chain, with claim transactions.
pub async fn clanker_claims(http: &reqwest::Client, wallet: &str) -> Vec<Value> {
    let reads = CLANKER.iter().map(|c| async move {
        let d = calldata("owed(address,address)", &[T::Addr(wallet.into()), T::Addr("0x0000000000000000000000000000000000000000".into())]);
        let owed = call(http, c.id, c.escrow, &d).await.map(|b| word(&b, 0)).unwrap_or(0);
        (c, owed)
    });
    let mut out = Vec::new();
    for (c, owed) in futures::future::join_all(reads).await {
        if owed == 0 {
            continue;
        }
        let data = calldata("claimTo(address,address)", &[T::Addr("0x0000000000000000000000000000000000000000".into()), T::Addr(wallet.into())]);
        let sim = simulate(http, c.id, wallet, c.escrow, &data, 0).await;
        out.push(json!({
            "launchpad": "clanker", "chain": c.name, "chainId": c.id, "unclaimed": format!("{} {}", eth(owed), c.native),
            "simulation": { "status": sim["status"], "reason": sim.get("reason") },
            "transaction": tx(c.id, wallet, c.escrow, &data, 0, &format!("Claim {} {} of Clanker rewards", eth(owed), c.native)),
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors() {
        assert_eq!(selector("configVersion()"), "dd64d24d");
        assert_eq!(selector("transfer(address,uint256)"), "a9059cbb");
    }

    #[test]
    fn encodes_dynamic() {
        // abi.encode("a", [1,2]) known layout
        let e = hex(&encode(&[T::Str("a".into()), T::Arr(vec![T::U(1), T::U(2)])]));
        assert_eq!(&e[..128], "00000000000000000000000000000000000000000000000000000000000000400000000000000000000000000000000000000000000000000000000000000080");
    }

    #[tokio::test]
    #[ignore]
    async fn clanker_live() {
        let http = reqwest::Client::new();
        let r = build_clanker_launch(&http, Launch { wallet: "0x7a2e54e3aa9c4d02f6c9b950dcd33054d2043829".into(), chain: "base".into(), name: "BTB Test".into(), symbol: "BTBT".into(), uri: "ipfs://QmU1B1PXU9cGmieZ96vRLKTwKCAhMTJPXKWvMNyok6AupF".into(), image: "https://ipfs.io/ipfs/Qmd8SeZuTzJ74N26w4rHhmc6ZyrtqUR6GxbxBXngM1WADJ".into(), description: "test".into(), tax_pct: 2.0 }).await.unwrap();
        println!("{}", serde_json::to_string_pretty(&r["simulation"]).unwrap());
        println!("{}", r["coin"]);
        assert_eq!(r["simulation"]["status"], "passed");
    }

    #[tokio::test]
    #[ignore]
    async fn zora_live() {
        let http = reqwest::Client::new();
        let r = build_zora_launch(&http, Launch { wallet: "0xfed2Ff614E0289D41937139730B49Ee158D02299".into(), chain: "base".into(), name: "BTB Test".into(), symbol: "BTBT".into(), uri: "ipfs://QmU1B1PXU9cGmieZ96vRLKTwKCAhMTJPXKWvMNyok6AupF".into(), image: String::new(), description: String::new(), tax_pct: 0.0 }).await.unwrap();
        println!("zora: {} coin {}", r["simulation"], r["coin"]["address"]);
        assert_eq!(r["simulation"]["status"], "passed");
    }
}

// ---- Pons (Robinhood Chain) ----

const PONS_CHAIN: i64 = 4663;
const PONS_FACTORY: &str = "0x7ed598bcef8bd9edd8c97a195c6d13f40801ec7e";
const PONS_ROUTER: &str = "0xe33e9e479df8802cb0866d5d05258bec4cf62948";
const PONS_ESCROW: &str = "0xd3afeb2a57f70ef218aa82451c51b2fb0416ac9e";
const PONS_PARAMS: &str = "(string,string,string,string,(string,string,string,string,string),address,uint16,bool,bytes32,bytes32)";

pub struct Socials {
    pub twitter: String,
    pub telegram: String,
    pub website: String,
}

fn random32() -> [u8; 32] {
    let mut s = [0u8; 32];
    let _ = getrandom::fill(&mut s);
    s
}

fn wei(amount: f64) -> u128 {
    (amount * 1e9).round() as u128 * 1_000_000_000
}

pub async fn build_pons_launch(http: &reqwest::Client, l: Launch, s: Socials, dev_buy: f64) -> Result<Value, String> {
    let q: Vec<String> = ["launchFee()", "launchEnabled()", "maxCreatorTaxBps()"].iter().map(|x| format!("0x{}", selector(x))).collect();
    let (fee, enabled, max_tax) = futures::join!(call(http, PONS_CHAIN, PONS_FACTORY, &q[0]), call(http, PONS_CHAIN, PONS_FACTORY, &q[1]), call(http, PONS_CHAIN, PONS_FACTORY, &q[2]));
    let (fee, max_tax) = (word(&fee?, 0), word(&max_tax?, 0));
    if word(&enabled?, 0) == 0 {
        return Err("Pons has paused public launches right now.".into());
    }
    let tax_bps = ((l.tax_pct * 100.0).round() as u128).min(max_tax);
    let params = T::Tup(vec![
        T::Str(l.name.clone()),
        T::Str(l.symbol.clone()),
        T::Str(l.image.clone()),
        T::Str(l.description.clone()),
        T::Tup(vec![T::Str(s.twitter.clone()), T::Str(s.telegram.clone()), T::Str(String::new()), T::Str(s.website.clone()), T::Str(String::new())]),
        T::Addr(l.wallet.clone()),
        T::U(tax_bps),
        T::Bool(true),
        T::B32([0u8; 32]),
        T::B32(random32()),
    ]);
    let buy = wei(dev_buy.max(0.0));
    let (to, data, value) = if buy > 0 {
        let d = calldata(&format!("launchAndBuy({PONS_PARAMS},uint256,address,uint256,uint256,address,address[])"), &[params, T::U(0), T::Addr(ZERO.into()), T::U(buy), T::U(0), T::Addr(l.wallet.clone()), T::Arr(vec![])]);
        (PONS_ROUTER, d, fee + buy)
    } else {
        (PONS_FACTORY, calldata(&format!("launchToken({PONS_PARAMS},uint256,address)"), &[params, T::U(0), T::Addr(ZERO.into())]), fee)
    };
    let sim = simulate(http, PONS_CHAIN, &l.wallet, to, &data, value).await;
    let coin = sim["result"].as_str().map(unhex).map(|b| word_addr(&b, 0)).filter(|a| a.len() == 42 && a != ZERO);
    let label = if buy > 0 { format!("Launch {} on Pons and buy {} ETH of it", l.symbol, eth(buy)) } else { format!("Launch {} on Pons", l.symbol) };
    let r = json!({
        "launchpad": "pons", "chain": "robinhood", "chainId": PONS_CHAIN, "factory": PONS_FACTORY,
        "coin": { "address": coin, "name": l.name, "symbol": l.symbol, "image": l.image, "explorer": coin.as_ref().map(|c| format!("https://robinhoodchain.blockscout.com/token/{c}")) },
        "creatorTax": { "pct": tax_bps as f64 / 100.0, "maxPct": max_tax as f64 / 100.0, "note": "Extra tax on every curve trade, on top of Pons's 1% fee, paid entirely to the creator." },
        "creatorFees": { "creator": l.wallet, "creatorPct": 100, "btbPct": 0, "note": "Pons pays creator fees to a single address, so BTB takes no share on Pons launches.", "claim": "build_launch_claim" },
        "launchFee": format!("{} ETH", eth(fee)), "firstBuy": if buy > 0 { json!(format!("{} ETH", eth(buy))) } else { Value::Null },
        "simulation": { "status": sim["status"], "reason": sim.get("reason") }, "transactions": [tx(PONS_CHAIN, &l.wallet, to, &data, value, &label)],
        "warnings": ["Most new coins lose almost all their value."],
    });
    let sims = vec![Some(r["simulation"].clone())];
    Ok(with_sign_link(r, &format!("Launch {} on Pons", l.symbol), &l.wallet, &sims, None))
}

async fn pons_claims(http: &reqwest::Client, wallet: &str) -> Vec<Value> {
    let owed = call(http, PONS_CHAIN, PONS_ESCROW, &calldata("balanceOf(address)", &[T::Addr(wallet.into())])).await.map(|b| word(&b, 0)).unwrap_or(0);
    if owed == 0 {
        return vec![];
    }
    let data = format!("0x{}", selector("claim()"));
    let sim = simulate(http, PONS_CHAIN, wallet, PONS_ESCROW, &data, 0).await;
    vec![json!({
        "launchpad": "pons", "chain": "robinhood", "chainId": PONS_CHAIN, "unclaimed": format!("{} ETH", eth(owed)),
        "simulation": { "status": sim["status"], "reason": sim.get("reason") },
        "transaction": tx(PONS_CHAIN, wallet, PONS_ESCROW, &data, 0, &format!("Claim {} ETH of Pons creator fees", eth(owed))),
    })]
}

// ---- flap.sh (BNB Chain) ----

const ZERO: &str = "0x0000000000000000000000000000000000000000";
const FLAP_CHAIN: i64 = 56;
const FLAP_PORTAL: &str = "0xe2cE6ab80874Fa9Fa2aAE65D277Dd6B8e65C9De0";
const FLAP_TAX_IMPL: &str = "0x024f18294970B5c76c0691b87f138A0317156422";
const FLAP_PARAMS: &str = "(string,string,string,uint8,bytes32,uint8,address,uint256,address,bytes,bytes32,bytes,uint8,uint8,uint16,uint16,uint64,uint64,uint16,uint16,uint16,uint16,uint256,address,address,uint8)";

/// Pins the picture and metadata with Flap's own upload API (its indexers read only Flap-pinned files). Returns the CID.
async fn flap_upload(http: &reqwest::Client, m: &crate::pumpmeta::Meta, wallet: &str) -> Result<String, String> {
    let (bytes, ct) = crate::pumpmeta::image_bytes(m).await?;
    let ops = json!({
        "query": "mutation Create($file: Upload!, $meta: MetadataInput!) { create(file: $file, meta: $meta) }",
        "variables": { "file": null, "meta": { "description": m.description, "website": m.website.clone().unwrap_or_default(), "twitter": m.twitter.clone().unwrap_or_default(), "telegram": m.telegram.clone().unwrap_or_default(), "creator": wallet } },
    });
    let part = reqwest::multipart::Part::bytes(bytes).file_name(format!("image.{}", ct.trim_prefix("image/"))).mime_str(ct).map_err(|e| e.to_string())?;
    let form = reqwest::multipart::Form::new().text("operations", ops.to_string()).text("map", r#"{"0":["variables.file"]}"#).part("0", part);
    let r = http.post("https://funcs.flap.sh/api/upload").multipart(form).timeout(Duration::from_secs(45)).send().await.map_err(|e| format!("Flap upload is not reachable: {}", e.without_url()))?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    v["data"]["create"].as_str().map(String::from).ok_or_else(|| format!("Flap did not store the coin picture ({status}): {}", v["errors"]))
}

fn flap_salt() -> ([u8; 32], String) {
    let mut init = unhex("3d602d80600a3d3981f3363d3d373d3d3d363d73");
    init.extend(unhex(FLAP_TAX_IMPL));
    init.extend(unhex("5af43d82803e903d91602b57fd5bf3"));
    let ih = keccak(&init);
    let mut pre = vec![0xffu8];
    pre.extend(unhex(FLAP_PORTAL));
    let mut salt = keccak(&random32());
    loop {
        let mut b = pre.clone();
        b.extend_from_slice(&salt);
        b.extend_from_slice(&ih);
        let h = keccak(&b);
        if h[30] == 0x77 && h[31] == 0x77 {
            return (salt, format!("0x{}", hex(&h[12..])));
        }
        salt = keccak(&salt);
    }
}

pub async fn build_flap_launch(http: &reqwest::Client, l: Launch, meta: crate::pumpmeta::Meta, dev_buy: f64) -> Result<Value, String> {
    let cid = flap_upload(http, &meta, &l.wallet).await?;
    let tax = ((l.tax_pct.clamp(1.0, 10.0)) * 100.0).round() as u128;
    let (salt, token) = tokio::task::spawn_blocking(flap_salt).await.map_err(|e| e.to_string())?;
    let buy = wei(dev_buy.max(0.0));
    let btb = treasury();
    let params = T::Tup(vec![
        T::Str(l.name.clone()), T::Str(l.symbol.clone()), T::Str(cid.clone()), T::U(1), T::B32(salt), T::U(1), T::Addr(ZERO.into()), T::U(buy),
        T::Addr(l.wallet.clone()), T::Bytes(vec![]), T::B32([0u8; 32]), T::Bytes(vec![]), T::U(0), T::U(0), T::U(tax), T::U(tax),
        T::U(365 * 86400 * 100), T::U(3600), T::U(10_000), T::U(0), T::U(0), T::U(0), T::U(0), T::Addr(ZERO.into()), T::Addr(btb.clone()), T::U(6),
    ]);
    let data = calldata(&format!("newTokenV6({FLAP_PARAMS})"), &[params]);
    let sim = simulate(http, FLAP_CHAIN, &l.wallet, FLAP_PORTAL, &data, buy).await;
    let commission_pct = if tax <= 100 { 6.0 } else { (60_000 / tax) as f64 / 100.0 };
    let label = if buy > 0 { format!("Launch {} on Flap and buy {} BNB of it", l.symbol, eth(buy)) } else { format!("Launch {} on Flap", l.symbol) };
    let r = json!({
        "launchpad": "flap", "chain": "bsc", "chainId": FLAP_CHAIN, "portal": FLAP_PORTAL,
        "coin": { "address": token, "name": l.name, "symbol": l.symbol, "metadataCid": cid, "explorer": format!("https://bscscan.com/token/{token}") },
        "tax": { "buyPct": tax as f64 / 100.0, "sellPct": tax as f64 / 100.0, "note": "Every buy and sell pays this tax, in BNB, to the creator's wallet (after Flap's protocol cut and BTB's commission)." },
        "creatorFees": { "creator": l.wallet, "btb": btb, "btbCommissionPctOfTax": commission_pct, "note": "BTB is the launch's commission receiver (Flap's integrator commission, set by Flap's formula). Tax is paid out to the wallet automatically." },
        "firstBuy": if buy > 0 { json!(format!("{} BNB", eth(buy))) } else { Value::Null },
        "simulation": { "status": sim["status"], "reason": sim.get("reason") }, "transactions": [tx(FLAP_CHAIN, &l.wallet, FLAP_PORTAL, &data, buy, &label)],
        "warnings": ["Most new coins lose almost all their value."],
    });
    let sims = vec![Some(r["simulation"].clone())];
    Ok(with_sign_link(r, &format!("Launch {} on Flap", l.symbol), &l.wallet, &sims, None))
}

// ---- Zora coins (Base) ----

const ZORA_FACTORY: &str = "0x777777751622c0d3258f214F9DF38E35BF45baF3";

/// Builds a Zora coin through Zora's own create API with BTB as platform referrer, then checks the calldata before
/// returning it: the factory, the selector deploy(...), the creator as payout recipient and BTB as platform referrer.
pub async fn build_zora_launch(http: &reqwest::Client, l: Launch) -> Result<Value, String> {
    let btb = treasury();
    let body = json!({ "currency": "ETH", "chainId": 8453, "metadata": { "type": "RAW_URI", "uri": l.uri }, "creator": l.wallet, "name": l.name, "symbol": l.symbol, "platformReferrer": btb });
    let r = http.post("https://api-sdk.zora.engineering/create/content").json(&body).timeout(Duration::from_secs(30)).send().await.map_err(|e| format!("Zora is not reachable: {}", e.without_url()))?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    let c = v["calls"].get(0).filter(|_| v["calls"].as_array().map(|a| a.len()) == Some(1)).ok_or_else(|| format!("Zora did not build the coin ({status}): {}", v.to_string().chars().take(200).collect::<String>()))?;
    let (to, data) = (c["to"].as_str().unwrap_or(""), c["data"].as_str().unwrap_or(""));
    let value: u128 = c["value"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0);
    let deploy_sel = selector("deploy(address,address[],string,string,string,bytes,address,address,bytes,bytes32)");
    let args = unhex(data.get(10..).unwrap_or(""));
    let ok = to.eq_ignore_ascii_case(ZORA_FACTORY)
        && data.get(2..10) == Some(deploy_sel.as_str())
        && word_addr(&args, 0).eq_ignore_ascii_case(&l.wallet)
        && word_addr(&args, 6).eq_ignore_ascii_case(&btb)
        && value == 0;
    if !ok {
        return Err("Zora returned a launch that does not match the request; not passing it on.".into());
    }
    let coin = v["predictedCoinAddress"].as_str().map(String::from);
    let sim = simulate(http, 8453, &l.wallet, ZORA_FACTORY, data, 0).await;
    let label = format!("Launch {} on Zora", l.symbol);
    let r = json!({
        "launchpad": "zora", "chain": "base", "chainId": 8453, "factory": ZORA_FACTORY,
        "coin": { "address": coin, "name": l.name, "symbol": l.symbol, "metadataUri": l.uri, "link": coin.as_ref().map(|c| format!("https://zora.co/coin/base:{c}")) },
        "creatorFees": { "creator": l.wallet, "btb": btb, "note": "Every trade pays a 1% pool fee. The creator gets 0.50% of each trade and BTB, as platform referrer, 0.20%; both are paid automatically on every trade, nothing to claim." },
        "launchFee": "0 ETH",
        "simulation": { "status": sim["status"], "reason": sim.get("reason") }, "transactions": [tx(8453, &l.wallet, ZORA_FACTORY, data, 0, &label)],
        "warnings": ["Most new coins lose almost all their value."],
    });
    let sims = vec![Some(r["simulation"].clone())];
    Ok(with_sign_link(r, &format!("Launch {} on Zora", l.symbol), &l.wallet, &sims, None))
}

/// Unclaimed launchpad fees for a wallet across Clanker and Pons, with claim transactions.
/// Puts the coin itself in the preview and on the sign page: what will be public under the creator's name for good.
pub fn show_coin(mut r: Value, description: &str, own_picture: bool) -> Value {
    let c = r["coin"].clone();
    let t = |v: &Value| v.as_str().unwrap_or("").to_string();
    let image = if t(&c["image"]).starts_with("ipfs://") { t(&c["image"]).replacen("ipfs://", "https://ipfs.io/ipfs/", 1) } else { t(&c["image"]) };
    let mut rows = vec![("Name", t(&c["name"])), ("Ticker", t(&c["symbol"])), ("Description", if description.is_empty() { "None given".into() } else { description.to_string() })];
    rows.push(("Picture", match (own_picture, image.is_empty()) {
        (true, true) => "The one you gave".into(),
        (true, false) => image.clone(),
        (false, true) => "None was given, so a default picture with the ticker is used".into(),
        (false, false) => format!("None was given, so a default picture with the ticker is used: {image}"),
    }));
    if let Some(p) = r["creatorTax"]["pct"].as_f64() { rows.push(("Creator tax", if p > 0.0 { format!("{}% of every trade", crate::pools::num_text(p)) } else { "None".into() })); }
    rows.push(("Token address", match c["address"].as_str() { Some(a) => format!("{a} (expected; final once the launch confirms)"), None => "Known once the launch confirms".into() }));
    for (k, f) in [("Launch fee", "launchFee"), ("First buy", "firstBuy")] { if let Some(v) = r[f].as_str() { rows.push((k, v.to_string())); } }
    if let Some(old) = r["preview"]["rows"].as_array_mut() {
        let mut new: Vec<Value> = rows.iter().map(|(k, v)| json!({ "label": k, "value": v })).collect();
        new.append(old);
        *old = new;
        r["preview"]["image"] = json!({ "url": (!image.is_empty()).then_some(&image), "isDefault": !own_picture });
    }
    if !own_picture {
        r["coin"]["imageIsDefault"] = json!(true);
        let l = r["warnings"].as_array().cloned().unwrap_or_default();
        r["warnings"] = json!(l.into_iter().chain([json!("No picture was given, so a default one with the ticker is used. Pass imageUrl or imageBase64 to use your own.")]).collect::<Vec<_>>());
    }
    if let Some(link) = r["signLink"].as_str() {
        crate::signlink::change(link, |p| p["launch"] = json!({ "rows": rows.iter().map(|x| json!([x.0, x.1])).collect::<Vec<_>>(), "image": image }));
    }
    r
}

/// A wallet's Pons launches: (token, its curve, block).
type Launched = Vec<(String, String, u64)>;

/// Robinhood Chain's own node answers logs of up to ten million blocks at once; the pool's other nodes answer far less.
async fn pons_logs(http: &reqwest::Client, address: &str, topics: Value, from: u64, to: u64) -> Option<Vec<Value>> {
    let spans: Vec<(u64, u64)> = (from..=to).step_by(9_000_000).map(|a| (a, (a + 8_999_999).min(to))).collect();
    let mut out = Vec::new();
    for group in spans.chunks(5) {
        for r in futures::future::join_all(group.iter().map(|(a, b)| {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getLogs", "params": [{ "address": address, "topics": topics, "fromBlock": format!("0x{a:x}"), "toBlock": format!("0x{b:x}") }] });
            async move {
                for wait in [600, 1500, 0] {
                    if let Ok(r) = http.post("https://rpc.mainnet.chain.robinhood.com").json(&body).timeout(Duration::from_secs(12)).send().await && let Ok(v) = r.json::<Value>().await && let Some(l) = v["result"].as_array() {
                        return Some(l.clone());
                    }
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                }
                None
            }
        })).await {
            out.extend(r?);
        }
    }
    Some(out)
}

/// Every coin the wallet launched on Pons with what its creator fees did, from the factory's and the escrow's own logs. None
/// when they could not be read.
async fn pons_launches(http: &reqwest::Client, wallet: &str) -> Option<Vec<Value>> {
    const LAUNCHED: &str = "0x8d4aad4953d0ca700d468f3753aa14432d1b35b43ec6409f051fb6aa43a89607";
    const CREDITED: &str = "0x4e45da441832cf53bdaa69235704fc0575e68210f459ee1562911024b12967d5";
    const CLAIMED: &str = "0xd8138f8a3f377c5259ca548e70e4c2de94f129f5a11036a15b69513cba2b426a";
    // The wallet's launches up to a block: only what came after is read again.
    static SEEN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (u64, Launched)>>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(crate::persist::load("pons_launches").unwrap_or_default()));
    let me = format!("0x{:0>64}", wallet.trim_start_matches("0x").to_lowercase());
    let who = wallet.to_lowercase();
    let head = crate::rpcpool::post(http, PONS_CHAIN, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] }), Duration::from_secs(8)).await.ok()?["result"].as_str().and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok())?;
    let (from, mut l) = SEEN.lock().unwrap().get(&who).cloned().map_or((0, vec![]), |(b, l)| (b + 1, l));
    let at = |v: &Value| u64::from_str_radix(v["blockNumber"].as_str().unwrap_or("0x0").trim_start_matches("0x"), 16).unwrap_or(0);
    let short = |v: &Value| v.as_str().filter(|t| t.len() == 66).map(|t| format!("0x{}", &t[26..].to_lowercase()));
    if from <= head {
        for x in pons_logs(http, PONS_FACTORY, json!([LAUNCHED, null, null, me]), from, head).await? {
            if let (Some(t), Some(c)) = (short(&x["topics"][1]), short(&x["topics"][2])) { l.push((t, c, at(&x))); }
        }
        let mut s = SEEN.lock().unwrap();
        if s.len() > 5_000 { s.clear(); }
        // A few blocks are read twice, in case the node was behind.
        let done = head.saturating_sub(100);
        s.insert(who, (done, l.iter().filter(|x| x.2 <= done).cloned().collect()));
        crate::persist::save("pons_launches", &*s);
    }
    let Some(first) = l.iter().map(|x| x.2).min() else { return Some(vec![]) };
    let toks: Vec<String> = l.iter().map(|x| x.0.clone()).collect();
    let owed_call = calldata("balanceOf(address)", &[T::Addr(wallet.into())]);
    let (credits, claims, meta, owed) = futures::join!(
        pons_logs(http, PONS_ESCROW, json!([CREDITED, me]), first, head),
        pons_logs(http, PONS_ESCROW, json!([CLAIMED, me]), first, head),
        crate::positions::token_meta(http, PONS_CHAIN, &toks),
        call(http, PONS_CHAIN, PONS_ESCROW, &owed_call),
    );
    let sum = |l: &[Value]| l.iter().map(|x| crate::outcome::u(&x["data"])).sum::<u128>();
    let (credits, claims, owed) = (credits?, sum(&claims?), word(&owed.ok()?, 0));
    Some(pons_rows(&l, &credits.iter().filter_map(|c| Some((short(&c["topics"][2])?, crate::outcome::u(&c["data"])))).collect::<Vec<_>>(), claims, owed, |t| meta.get(t).map(|m| m.0.clone()).unwrap_or_else(|| "?".into())))
}

/// One row per coin. While a coin trades on its own curve its fees name it; once it graduates, Pons pays from one place for
/// all coins, so with several coins that part is a row of its own.
fn pons_rows(l: &Launched, credits: &[(String, u128)], claimed: u128, owed: u128, name: impl Fn(&str) -> String) -> Vec<Value> {
    let all: u128 = credits.iter().map(|c| c.1).sum();
    let one = l.len() == 1;
    let mut out: Vec<Value> = l.iter().map(|(t, curve, _)| {
        let sym = name(t);
        let earned = if one { all } else { credits.iter().filter(|c| c.0 == *curve).map(|c| c.1).sum() };
        let mut r = json!({ "launchpad": "pons", "chain": "robinhood", "token": t, "symbol": sym, "earned": format!("{} ETH", eth(earned)) });
        r["text"] = json!(if earned == 0 { format!("{sym} on PONS: no fees yet.") } else if one {
            format!("{sym} on PONS: {} ETH earned, {} ETH claimed, {} ETH to claim now.", eth(earned), eth(claimed), eth(owed))
        } else { format!("{sym} on PONS: {} ETH earned.", eth(earned)) });
        if one { r["claimed"] = json!(format!("{} ETH", eth(claimed))); r["claimable"] = json!(format!("{} ETH", eth(owed))); }
        r
    }).collect();
    if !one {
        let own: u128 = credits.iter().filter(|c| l.iter().any(|x| x.1 == c.0)).map(|c| c.1).sum();
        out.push(json!({ "launchpad": "pons", "chain": "robinhood", "token": null, "symbol": "All coins together", "earned": format!("{} ETH", eth(all)), "afterGraduation": format!("{} ETH", eth(all - own)), "claimed": format!("{} ETH", eth(claimed)), "claimable": format!("{} ETH", eth(owed)),
            "text": format!("All {} coins on PONS: {} ETH earned, {} ETH claimed, {} ETH to claim now.", l.len(), eth(all), eth(claimed), eth(owed)) }));
    }
    out
}

/// The coins a wallet launched on Clanker, from Clanker's own list.
async fn clanker_launches(http: &reqwest::Client, wallet: &str, claims: &[Value]) -> Option<Vec<Value>> {
    let v: Value = http.get(format!("https://www.clanker.world/api/search-creator?q={wallet}")).header("user-agent", "curl/8.4.0").timeout(Duration::from_secs(10)).send().await.ok()?.json().await.ok()?;
    Some(v["tokens"].as_array()?.iter().map(|t| {
        let id = t["chain_id"].as_i64().or_else(|| t["chain_id"].as_str()?.parse().ok()).unwrap_or(0);
        let chain = CLANKER.iter().find(|c| c.id == id).map(|c| crate::portfolio::chain_label(c.id)).unwrap_or_else(|| crate::portfolio::chain_label(id));
        // Clanker keeps one balance per wallet and chain, not one per coin.
        let due = claims.iter().find(|c| c["chainId"].as_i64() == Some(id)).and_then(|c| c["unclaimed"].as_str());
        let sym = t["symbol"].as_str().unwrap_or("?");
        json!({ "launchpad": "clanker", "chain": chain, "token": t["contract_address"], "symbol": sym, "claimableOnChain": due.unwrap_or("0"),
            "text": match due { Some(d) => format!("{sym} on Clanker ({chain}): {d} to claim now, for all your Clanker coins on this chain together."), None => format!("{sym} on Clanker ({chain}): nothing to claim now.") } })
    }).collect())
}

/// The coins a wallet launched on Zora. Fees there are paid out with every trade, so there is nothing to claim.
async fn zora_launches(http: &reqwest::Client, wallet: &str) -> Option<Vec<Value>> {
    let v: Value = http.get(format!("https://api-sdk.zora.engineering/profileCoins?identifier={wallet}&count=50")).header("user-agent", "curl/8.4.0").timeout(Duration::from_secs(10)).send().await.ok()?.json().await.ok()?;
    if v["profile"].is_null() { return Some(vec![]); }
    Some(v["profile"]["createdCoins"]["edges"].as_array()?.iter().map(|e| {
        let sym = e["node"]["symbol"].as_str().unwrap_or("?");
        json!({ "launchpad": "zora", "chain": "base", "token": e["node"]["address"], "symbol": sym, "text": format!("{sym} on Zora: fees are paid to your wallet with every trade, nothing to claim.") })
    }).collect())
}

pub async fn build_launch_claim(http: &reqwest::Client, wallet: &str) -> Value {
    let (mut a, b, pons, zora) = futures::join!(clanker_claims(http, wallet), pons_claims(http, wallet), pons_launches(http, wallet), zora_launches(http, wallet));
    let clanker = clanker_launches(http, wallet, &a).await;
    a.extend(b);
    let mut coins: Vec<Value> = Vec::new();
    let mut unread: Vec<&str> = vec![];
    for (name, l) in [("PONS", pons), ("Clanker", clanker), ("Zora", zora)] { match l { Some(l) => coins.extend(l), None => unread.push(name) } }
    let told: Vec<&str> = coins.iter().filter_map(|c| c["text"].as_str()).collect();
    let mut summary = match told.len() { 0 if unread.is_empty() => "This wallet has launched no coins on PONS, Clanker or Zora.".to_string(), 0 => "No launched coins found.".to_string(), n if n <= 5 => told.join(" "), n => format!("{} And {} more in launched.", told[..5].join(" "), n - 5) };
    if !unread.is_empty() { summary.push_str(&format!(" {} could not be read right now.", unread.join(" and "))); }
    json!({ "wallet": wallet, "summary": summary, "launched": coins, "notRead": unread, "claims": a,
        "note": format!("{} Flap coins are not listed here: Flap pays its tax to the creator's wallet on its own.", if a.is_empty() { "Nothing to claim right now." } else { "Each claim is its own transaction on its chain. Claiming through BTB is free." }) })
}

#[cfg(test)]
mod claim_tests {
    use super::*;

    #[test]
    fn every_launched_coin_is_named_also_without_fees() {
        let a = |t: &str, c: &str| (t.to_string(), c.to_string(), 5u64);
        let name = |t: &str| if t == "0x1" { "BTBTEST".to_string() } else { "OTHER".into() };
        let one = pons_rows(&vec![a("0x1", "0xc1")], &[], 0, 0, name);
        assert_eq!((one.len(), one[0]["text"].as_str().unwrap(), one[0]["claimable"].as_str().unwrap()), (1, "BTBTEST on PONS: no fees yet.", "0 ETH"));
        let e = 1_000_000_000_000_000u128;
        let one = pons_rows(&vec![a("0x1", "0xc1")], &[("0xc1".into(), 2 * e), ("0xlocker".into(), e)], e, 2 * e, name);
        assert_eq!(one[0]["text"], "BTBTEST on PONS: 0.003 ETH earned, 0.001 ETH claimed, 0.002 ETH to claim now.");
        let two = pons_rows(&vec![a("0x1", "0xc1"), a("0x2", "0xc2")], &[("0xc2".into(), 2 * e), ("0xlocker".into(), e)], 0, 3 * e, name);
        assert_eq!((two[0]["text"].as_str().unwrap(), two[1]["earned"].as_str().unwrap(), two[2]["afterGraduation"].as_str().unwrap()), ("BTBTEST on PONS: no fees yet.", "0.002 ETH", "0.001 ETH"));
    }
}

#[cfg(test)]
mod live2 {
    use super::*;

    fn l(wallet: &str, chain: &str) -> Launch {
        Launch { wallet: wallet.into(), chain: chain.into(), name: "BTB Test".into(), symbol: "BTBT".into(), uri: "ipfs://QmU1B1PXU9cGmieZ96vRLKTwKCAhMTJPXKWvMNyok6AupF".into(), image: "https://ipfs.io/ipfs/Qmd8SeZuTzJ74N26w4rHhmc6ZyrtqUR6GxbxBXngM1WADJ".into(), description: "test".into(), tax_pct: 3.0 }
    }

    #[tokio::test]
    #[ignore]
    async fn pons_live() {
        let http = reqwest::Client::new();
        let s = || Socials { twitter: String::new(), telegram: String::new(), website: "https://btb.finance".into() };
        for buy in [0.0, 0.001] {
            let r = build_pons_launch(&http, l("0xd3afeb2a57f70ef218aa82451c51b2fb0416ac9e", "robinhood"), s(), buy).await.unwrap();
            println!("pons buy {buy}: {} coin {}", r["simulation"], r["coin"]["address"]);
            assert_eq!(r["simulation"]["status"], "passed");
            // The fee shows as coin that leaves the wallet, although Robinhood Chain's node logs no coin transfers.
            let t = &r["transactions"][0];
            let value = u128::from_str_radix(t["value"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
            let steps = [crate::sim::Step { to: t["to"].as_str().unwrap(), data: t["data"].as_str().unwrap(), value }];
            let (_, moved) = crate::sim::run(&http, PONS_CHAIN, "0xd3afeb2a57f70ef218aa82451c51b2fb0416ac9e", &steps).await.unwrap();
            assert!(value > 0 && moved.net[crate::outcome::COIN] == -(value as i128), "{:?}", moved.net);
        }
    }

    #[tokio::test]
    #[ignore]
    async fn flap_live() {
        let http = reqwest::Client::new();
        let meta = crate::pumpmeta::Meta { name: "BTB Test".into(), symbol: "BTBT".into(), description: "test build, not sent".into(), image_url: Some("https://avatars.githubusercontent.com/u/9919?s=64".into()), image_base64: None, twitter: None, telegram: None, website: None };
        let r = build_flap_launch(&http, l("0xfed2Ff614E0289D41937139730B49Ee158D02299", "bsc"), meta, 0.0).await.unwrap();
        println!("flap: {} coin {} cid {}", r["simulation"], r["coin"]["address"], r["coin"]["metadataCid"]);
        assert_eq!(r["simulation"]["status"], "passed");
    }

    #[tokio::test]
    #[ignore]
    async fn zora_live() {
        let http = reqwest::Client::new();
        let r = build_zora_launch(&http, Launch { wallet: "0xfed2Ff614E0289D41937139730B49Ee158D02299".into(), chain: "base".into(), name: "BTB Test".into(), symbol: "BTBT".into(), uri: "ipfs://QmU1B1PXU9cGmieZ96vRLKTwKCAhMTJPXKWvMNyok6AupF".into(), image: String::new(), description: String::new(), tax_pct: 0.0 }).await.unwrap();
        println!("zora: {} coin {}", r["simulation"], r["coin"]["address"]);
        assert_eq!(r["simulation"]["status"], "passed");
    }
}
