//! Sui, from the ground up: the nodes, coins and wallets, and transactions built here and dry run before anyone signs.
//!
//! How it talks to Sui: gRPC. Sui's JSON-RPC was switched off on the public nodes in July 2026 and its code was removed
//! in October 2026 (docs.sui.io, JSON-RPC Migration Guide). gRPC is served by every full node, so there are several free
//! public ones to fall back on; GraphQL has one free public host only and is not used here. The bytes are written in
//! `pb.rs` (requests and answers) and `bcs.rs` (transactions).
//!
//! Lending is in `suilend.rs` and `navi.rs`, Cetus pools in `cetus.rs`.

pub mod bcs;
pub mod cetus;
pub mod lend;
pub mod link;
pub mod navi;
pub mod pb;
pub mod pyth;
pub mod suilend;
pub mod tools;
pub mod wallet;

use crate::sui::bcs::{addr, Arg, Ptb, Ref, Type};
use crate::sui::pb::{M, W};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const CHAIN: &str = "Sui";
/// Sui has no EVM chain id: this number stands for it in BTB's own lists (Solana is -1).
pub const CHAIN_ID: i64 = -2;
pub const SUI: &str = "0x2::sui::SUI";
pub const CLOCK: &str = "0x6";
pub const EXPLORER: &str = "https://suiscan.xyz/mainnet";

// ---- names ----

/// A Sui wallet or object: 0x and all 64 digits, in small letters. A short form is never taken for a wallet: 40 digits
/// are an EVM address, and Solana's have no 0x.
pub fn address(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 66 && s.starts_with("0x") && s[2..].bytes().all(|c| c.is_ascii_hexdigit())).then(|| s.to_lowercase())
}

pub fn is_address(s: &str) -> bool {
    address(s).is_some()
}

/// A coin's type in its one spelling, or None when it is not a type such as 0x2::sui::SUI.
pub fn coin_type(s: &str) -> Option<String> {
    match Type::parse(s)? {
        t @ Type::Struct { .. } => Some(t.to_string()),
        _ => None,
    }
}

/// Where BTB serves a coin's picture (nothing there for a coin it does not know).
pub fn logo(kind: &str) -> String {
    format!("/logo/token/sui/{kind}")
}

pub fn is_sui(chain: &str) -> bool {
    matches!(chain.trim().to_lowercase().as_str(), "sui" | "-2" | "sui:mainnet")
}

// ---- nodes ----

/// Free public full nodes that need no key, each tried on 2026-12-29 for every call used here.
const NODES: [&str; 3] = ["https://fullnode.mainnet.sui.io", "https://sui-grpc.publicnode.com", "https://sui.api.onfinality.io"];
/// A node this far behind is passed over.
const LATE: Duration = Duration::from_secs(90);
static REST: Mutex<[Option<Instant>; NODES.len()]> = Mutex::new([None; NODES.len()]);

/// The messages in a gRPC answer: each has one byte (0, not packed) and its length in four.
fn frames(b: &[u8]) -> Option<Vec<&[u8]>> {
    let (mut at, mut out) = (0, Vec::new());
    while at < b.len() {
        let n = u32::from_be_bytes(b.get(at + 1..at + 5)?.try_into().ok()?) as usize;
        if b[at] != 0 {
            return None;
        }
        out.push(b.get(at + 5..at + 5 + n)?);
        at += 5 + n;
    }
    Some(out)
}

/// %20 and the like in a gRPC error text.
fn plain(s: &str) -> String {
    let b = s.as_bytes();
    let (mut i, mut out) = (0, Vec::with_capacity(b.len()));
    while i < b.len() {
        if b[i] == b'%' && let Some(x) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            out.push(x);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

enum Fail {
    /// The node understood and says no: another node would say the same.
    Said(String),
    Node(String),
}

async fn ask(http: &reqwest::Client, node: &str, method: &str, body: &[u8]) -> Result<Vec<u8>, Fail> {
    let node_err = |e: reqwest::Error| Fail::Node(e.without_url().to_string());
    let mut framed = Vec::with_capacity(body.len() + 5);
    framed.push(0);
    framed.extend_from_slice(&(body.len() as u32).to_be_bytes());
    framed.extend_from_slice(body);
    let r = http.post(format!("{node}/sui.rpc.v2.{method}")).header("content-type", "application/grpc").header("te", "trailers").timeout(Duration::from_secs(15)).body(framed).send().await.map_err(node_err)?;
    if !r.status().is_success() {
        return Err(Fail::Node(format!("the node answered {}", r.status().as_u16())));
    }
    let head = |k: &str| r.headers().get(k).and_then(|v| v.to_str().ok()).map(String::from);
    let (status, message, at) = (head("grpc-status"), head("grpc-message"), head("x-sui-timestamp-ms").and_then(|t| t.parse::<i64>().ok()));
    if let Some(s) = status.filter(|s| s != "0") {
        let m = plain(&message.unwrap_or_default());
        // 3 a wrong request, 5 not found, 9 not possible now, 11 out of range.
        return Err(if matches!(s.as_str(), "3" | "5" | "9" | "11") { Fail::Said(m) } else { Fail::Node(format!("{m} ({s})")) });
    }
    if at.is_some_and(|t| chrono::Utc::now().timestamp_millis() - t > LATE.as_millis() as i64) {
        return Err(Fail::Node("the node is behind".into()));
    }
    r.bytes().await.map(|b| b.to_vec()).map_err(node_err)
}

/// One call on the first node that answers; a node that fails rests for a minute.
async fn call(http: &reqwest::Client, method: &str, body: W) -> Result<Vec<u8>, String> {
    let now = Instant::now();
    let mut order: Vec<usize> = (0..NODES.len()).collect();
    order.sort_by_key(|i| REST.lock().unwrap()[*i].is_some_and(|t| t > now));
    let mut last = String::new();
    for i in order {
        match ask(http, NODES[i], method, &body.0).await {
            Ok(b) => match frames(&b).and_then(|f| f.first().map(|x| x.to_vec())) {
                Some(m) => return Ok(m),
                None => last = "an empty answer".into(),
            },
            Err(Fail::Said(m)) => return Err(m),
            Err(Fail::Node(m)) => last = m,
        }
        REST.lock().unwrap()[i] = Some(Instant::now() + Duration::from_mins(1));
    }
    Err(format!("No Sui node answered ({last}). Try again in a moment."))
}

// ---- objects ----

#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    Wallet(String),
    /// Held inside another object.
    Object(String),
    /// Shared since this version.
    Shared(u64),
    Fixed,
}

#[derive(Clone, Debug)]
pub struct Obj {
    pub id: String,
    pub version: u64,
    pub digest: [u8; 32],
    pub owner: Owner,
    pub kind: String,
    /// The Move fields: large numbers are text, an object's id is text.
    pub json: Value,
}

impl Obj {
    pub fn read(m: &M) -> Option<Obj> {
        let digest: [u8; 32] = bs58::decode(m.str(4)?).into_vec().ok()?.try_into().ok()?;
        let owner = m.msg(5).and_then(|o| {
            let who = || o.str(2).and_then(address);
            Some(match o.u64(1)? {
                1 => Owner::Wallet(who()?),
                2 => Owner::Object(who()?),
                3 => Owner::Shared(o.u64(3)?),
                4 => Owner::Fixed,
                _ => return None,
            })
        })?;
        Some(Obj { id: address(m.str(2)?)?, version: m.u64(3)?, digest, owner, kind: m.str(6).unwrap_or("").to_string(), json: m.msg(100).map_or(Value::Null, |v| pb::value(&v, 0)) })
    }
    pub fn reference(&self) -> Option<Ref> {
        Some(Ref { id: addr(&self.id)?, version: self.version, digest: self.digest })
    }
    /// Adds the object to a transaction in the way its owner asks for.
    pub fn input(&self, t: &mut Ptb, change: bool) -> Result<Arg, String> {
        let id = addr(&self.id).ok_or("a wrong object id")?;
        match self.owner {
            Owner::Shared(since) => Ok(t.shared(id, since, change)),
            Owner::Object(_) => Err(format!("{} is held inside another object", self.id)),
            _ => Ok(t.owned(self.reference().ok_or("a wrong object id")?)),
        }
    }
}

const OBJECT: [&str; 6] = ["object_id", "version", "digest", "owner", "object_type", "json"];

/// Objects by id, 50 a request. One that does not exist is left out; a request that fails is an error, so nothing that
/// could not be read passes for nothing there.
pub async fn objects(http: &reqwest::Client, ids: &[String]) -> Result<HashMap<String, Obj>, String> {
    let mut want: Vec<String> = ids.iter().filter_map(|i| addr(i).map(|a| bcs::hex(&a))).collect();
    want.sort();
    want.dedup();
    let pages = futures::future::join_all(want.chunks(50).map(|c| async move {
        let body = c.iter().fold(W::default(), |w, id| w.msg(1, W::default().str(1, id))).mask(2, &OBJECT);
        let b = call(http, "LedgerService/BatchGetObjects", body).await?;
        let m = M::read(&b).ok_or("an answer that cannot be read")?;
        Ok::<_, String>(m.msgs(1).iter().filter_map(|r| Obj::read(&r.msg(1)?)).collect::<Vec<_>>())
    }))
    .await;
    let mut out = HashMap::new();
    for p in pages {
        out.extend(p?.into_iter().map(|o| (o.id.clone(), o)));
    }
    Ok(out)
}

pub async fn object(http: &reqwest::Client, id: &str) -> Result<Obj, String> {
    let full = addr(id).map(|a| bcs::hex(&a)).ok_or("not a Sui object id")?;
    objects(http, std::slice::from_ref(&full)).await?.remove(&full).ok_or_else(|| format!("{full} does not exist on Sui."))
}

/// A wallet's objects of one type (a type without its < > part means every kind of it), up to `most`.
pub async fn owned(http: &reqwest::Client, wallet: &str, kind: &str, most: usize) -> Result<Vec<Obj>, String> {
    let (mut out, mut next): (Vec<Obj>, Option<Vec<u8>>) = (Vec::new(), None);
    loop {
        let mut w = W::default().str(1, wallet).u64(2, 200).mask(4, &OBJECT).str(5, kind);
        if let Some(n) = &next {
            w = w.bytes(3, n);
        }
        let b = call(http, "StateService/ListOwnedObjects", w).await?;
        let m = M::read(&b).ok_or("an answer that cannot be read")?;
        out.extend(m.msgs(1).iter().filter_map(Obj::read));
        next = m.bytes(2).filter(|n| !n.is_empty()).map(<[u8]>::to_vec);
        if next.is_none() || out.len() >= most {
            out.truncate(most);
            return Ok(out);
        }
    }
}

/// The objects kept under a table or bag: the field objects themselves, with `name` and `value` in their fields.
pub async fn fields(http: &reqwest::Client, parent: &str, most: usize) -> Result<Vec<Obj>, String> {
    let (mut ids, mut next): (Vec<String>, Option<Vec<u8>>) = (Vec::new(), None);
    loop {
        let mut w = W::default().str(1, parent).u64(2, 1000).mask(4, &["field_id"]);
        if let Some(n) = &next {
            w = w.bytes(3, n);
        }
        let b = call(http, "StateService/ListDynamicFields", w).await?;
        let m = M::read(&b).ok_or("an answer that cannot be read")?;
        ids.extend(m.msgs(1).iter().filter_map(|f| f.str(3).map(String::from)));
        next = m.bytes(2).filter(|n| !n.is_empty()).map(<[u8]>::to_vec);
        if next.is_none() || ids.len() >= most {
            break;
        }
    }
    ids.truncate(most);
    Ok(objects(http, &ids).await?.into_values().collect())
}

/// A project's newest package, by the id of its first one. Sui packages never change: an upgrade is a new package with a
/// new id, and the chain itself keeps the list of versions, which only the project's upgrade cap can add to. Read once
/// an hour.
pub async fn package(http: &reqwest::Client, first: &str) -> Result<[u8; 32], String> {
    static KNOWN: Mutex<Option<HashMap<String, (Instant, [u8; 32])>>> = Mutex::new(None);
    if let Some((at, p)) = KNOWN.lock().unwrap().get_or_insert_default().get(first) && at.elapsed() < Duration::from_hours(1) {
        return Ok(*p);
    }
    // Newest first, one row.
    let b = call(http, "MovePackageService/ListPackageVersions", W::default().str(1, first).msg(5, W::default().u64(1, 1).u64(4, 1))).await?;
    let m = M::read(&b).ok_or("an answer that cannot be read")?;
    let newest = m.msgs(1).into_iter().max_by_key(|v| v.u64(2)).filter(|v| v.str(5).and_then(addr) == addr(first));
    let p = newest.and_then(|v| addr(v.str(1)?)).ok_or("The project's contract was not found on Sui.")?;
    KNOWN.lock().unwrap().get_or_insert_default().insert(first.into(), (Instant::now(), p));
    Ok(p)
}

// ---- coins ----

#[derive(Clone, Debug, PartialEq)]
pub struct Coin {
    pub kind: String,
    pub symbol: String,
    pub name: String,
    pub decimals: u32,
    pub icon: Option<String>,
}

/// Names on Sui are written by whoever made the coin: kept short and to plain signs.
fn tidy(s: &str, most: usize) -> String {
    s.chars().filter(|c| c.is_alphanumeric() || " .-_+$/()".contains(*c)).take(most).collect::<String>().trim().to_string()
}

/// A coin's name, symbol and decimals from the chain, remembered (10,000 coins at most). None for a coin without them.
pub async fn coin(http: &reqwest::Client, kind: &str) -> Result<Option<Coin>, String> {
    static KNOWN: Mutex<Option<HashMap<String, Option<Coin>>>> = Mutex::new(None);
    let kind = coin_type(kind).ok_or("not a coin type")?;
    if let Some(c) = KNOWN.lock().unwrap().get_or_insert_default().get(&kind) {
        return Ok(c.clone());
    }
    let read = match call(http, "StateService/GetCoinInfo", W::default().str(1, &kind)).await {
        Ok(b) => M::read(&b).and_then(|m| m.msg(2)).and_then(|m| {
            let last = kind.split('<').next().unwrap_or("").rsplit("::").next().unwrap_or("").to_string();
            let or = |s: String, d: &str| if s.is_empty() { d.to_string() } else { s };
            Some(Coin { kind: kind.clone(), decimals: m.u64(2).unwrap_or(0).try_into().ok().filter(|d| *d <= 36)?, symbol: or(tidy(m.str(4).unwrap_or(""), 24), &last), name: or(tidy(m.str(3).unwrap_or(""), 60), &last), icon: m.str(6).filter(|u| u.starts_with("https://") && u.len() < 400).map(String::from) })
        }),
        Err(e) if e.to_lowercase().contains("not found") => None,
        Err(e) => return Err(e),
    };
    let mut g = KNOWN.lock().unwrap();
    let k = g.get_or_insert_default();
    if k.len() >= 10_000 {
        k.clear();
    }
    k.insert(kind, read.clone());
    Ok(read)
}

/// Many coins at once; one that could not be read or has no name is left out.
pub async fn coins(http: &reqwest::Client, kinds: &[String]) -> HashMap<String, Coin> {
    use futures::StreamExt;
    let mut each = futures::stream::iter(kinds.to_vec()).map(|k| async move { coin(http, &k).await }).buffer_unordered(12);
    let mut out = HashMap::new();
    while let Some(c) = each.next().await {
        if let Ok(Some(c)) = c {
            out.insert(c.kind.clone(), c);
        }
    }
    out
}

/// Dollar prices from DefiLlama; a price of the last ten minutes when it does not answer. A coin without one is left out.
pub async fn prices(http: &reqwest::Client, kinds: &[String]) -> HashMap<String, f64> {
    static LAST: Mutex<Option<HashMap<String, (Instant, f64)>>> = Mutex::new(None);
    const FRESH: Duration = Duration::from_secs(45);
    const KEEP: Duration = Duration::from_mins(10);
    let known = |age: Duration| -> HashMap<String, f64> {
        let g = LAST.lock().unwrap();
        kinds.iter().filter_map(|k| g.as_ref()?.get(k).filter(|x| x.0.elapsed() < age).map(|x| (k.clone(), x.1))).collect()
    };
    let have = known(FRESH);
    let ask: Vec<String> = kinds.iter().filter(|k| !have.contains_key(*k)).cloned().collect();
    // A type with < > in it does not fit in the address of the request.
    let ask: Vec<&String> = ask.iter().filter(|k| !k.contains('<')).collect();
    let pages = futures::future::join_all(ask.chunks(40).map(|c| async move {
        let url = format!("https://coins.llama.fi/prices/current/{}", c.iter().map(|k| format!("sui:{k}")).collect::<Vec<_>>().join(","));
        http.get(url).timeout(Duration::from_secs(10)).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok()
    }))
    .await;
    {
        let mut g = LAST.lock().unwrap();
        let m = g.get_or_insert_default();
        if m.len() > 10_000 {
            m.retain(|_, x| x.0.elapsed() < KEEP);
        }
        for (k, v) in pages.iter().flatten().filter_map(|p| p["coins"].as_object()).flatten() {
            if let (Some(k), Some(p)) = (k.strip_prefix("sui:").and_then(coin_type), v["price"].as_f64().filter(|p| p.is_finite() && *p > 0.0)) {
                m.insert(k, (Instant::now(), p));
            }
        }
    }
    known(KEEP)
}

/// What a wallet holds of each coin, in the coin's smallest unit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub kind: String,
    pub total: u64,
    /// The part kept as an address balance (since 2026), not as coin objects.
    pub direct: u64,
}

fn held(m: &M) -> Option<Held> {
    Some(Held { kind: coin_type(m.str(1)?)?, total: m.u64(3).unwrap_or(0), direct: m.u64(4).unwrap_or(0) })
}

/// Every coin of a wallet. A wallet full of spam is read up to 2,000 coins.
pub async fn balances(http: &reqwest::Client, wallet: &str) -> Result<Vec<Held>, String> {
    let (mut out, mut next): (Vec<Held>, Option<Vec<u8>>) = (Vec::new(), None);
    loop {
        let mut w = W::default().str(1, wallet).u64(2, 1000);
        if let Some(n) = &next {
            w = w.bytes(3, n);
        }
        let b = call(http, "StateService/ListBalances", w).await?;
        let m = M::read(&b).ok_or("an answer that cannot be read")?;
        out.extend(m.msgs(1).iter().filter_map(held).filter(|h| h.total > 0));
        next = m.bytes(2).filter(|n| !n.is_empty()).map(<[u8]>::to_vec);
        if next.is_none() || out.len() >= 2_000 {
            return Ok(out);
        }
    }
}

// ---- transactions ----

/// Coin objects one transaction takes at most: Sui allows 256 for the fee and 2,048 inputs.
const MOST_COINS: usize = 250;
/// SUI that stays out of a deposit of all of it, for the fee (0.03; most cost under 0.01).
pub const SUI_KEEP: u64 = 30_000_000;
/// The budget of the first dry run, which finds the real fee.
const MOST_FEE: u64 = 1_000_000_000;

/// The coins of one type a wallet can spend.
#[derive(Clone, Debug, Default)]
pub struct Purse {
    pub kind: String,
    objects: Vec<(Ref, u64)>,
    pub direct: u64,
    pub total: u64,
}

pub async fn purse(http: &reqwest::Client, wallet: &str, kind: &str) -> Result<Purse, String> {
    let kind = coin_type(kind).ok_or("not a coin type")?;
    let want = format!("0x2::coin::Coin<{kind}>");
    let ask = W::default().str(1, wallet).str(2, &kind);
    let (objects, all) = futures::join!(owned(http, wallet, &want, 1_000), call(http, "StateService/GetBalance", ask));
    let mut objects: Vec<(Ref, u64)> = objects?.iter().filter_map(|o| Some((o.reference()?, o.json["balance"].as_str()?.parse().ok()?))).collect();
    objects.sort_by_key(|o| std::cmp::Reverse(o.1));
    objects.truncate(MOST_COINS);
    let all = all?;
    let direct = M::read(&all).and_then(|m| m.msg(1)).and_then(|m| held(&m)).map_or(0, |h| h.direct);
    Ok(Purse { total: objects.iter().map(|o| o.1).sum::<u64>().saturating_add(direct), kind, objects, direct })
}

/// The dollar prices of two coins, zero where not known (the Add LP page then shows no dollars).
pub async fn usd_of(http: &reqwest::Client, kinds: [&str; 2]) -> [f64; 2] {
    let px = prices(http, &kinds.map(String::from)).await;
    kinds.map(|k| px.get(k).copied().unwrap_or(0.0))
}

/// How much of one coin a wallet has, in its smallest unit.
pub async fn purse_total(http: &reqwest::Client, wallet: &str, kind: &str) -> Result<u64, String> {
    let b = call(http, "StateService/GetBalance", W::default().str(1, wallet).str(2, kind)).await?;
    Ok(M::read(&b).and_then(|m| m.msg(1)).and_then(|m| held(&m)).map_or(0, |h| h.total))
}

impl Purse {
    fn in_objects(&self) -> u64 {
        self.objects.iter().map(|o| o.1).sum()
    }
    /// Whether the fee comes from the wallet's address balance: only when its SUI coins cannot pay it.
    fn fee_direct(&self) -> bool {
        self.in_objects() < SUI_KEEP && self.direct > 0
    }
    /// Turns part of the address balance into a coin.
    fn redeem(&self, t: &mut Ptb, kind: &Type, much: u64) -> Arg {
        let f = t.funds(much, kind.clone());
        t.call(&FRAMEWORK, "coin", "redeem_funds", vec![kind.clone()], vec![f])
    }
    /// Exactly this much of the coin, as one coin in the transaction. SUI comes out of the coin that pays the fee.
    pub fn take(&self, t: &mut Ptb, amount: u64) -> Result<Arg, String> {
        if amount == 0 || amount > self.total {
            return Err("The wallet does not hold this much.".into());
        }
        let kind = Type::parse(&self.kind).ok_or("not a coin type")?;
        if self.kind == SUI && !self.fee_direct() {
            // The first dry run sets up to MOST_FEE aside in the coin that pays: that much must be there beside the amount.
            let short = amount.saturating_add(MOST_FEE).saturating_sub(self.in_objects()).min(self.direct);
            if short > 0 {
                let d = self.redeem(t, &kind, short);
                t.merge(Arg::Gas, vec![d]);
            }
            let n = t.u64(amount);
            return Ok(t.split(Arg::Gas, vec![n]).nth(0));
        }
        let (mut sum, mut use_) = (0u64, Vec::new());
        for (r, v) in &self.objects {
            if sum >= amount {
                break;
            }
            sum += v;
            use_.push(t.owned(r.clone()));
        }
        if sum < amount {
            let d = self.redeem(t, &kind, amount - sum);
            if use_.is_empty() {
                return Ok(d);
            }
            use_.push(d);
        }
        let first = use_[0];
        if use_.len() > 1 {
            t.merge(first, use_[1..].to_vec());
        }
        let n = t.u64(amount);
        Ok(t.split(first, vec![n]).nth(0))
    }
}

const FRAMEWORK: [u8; 32] = {
    let mut a = [0u8; 32];
    a[31] = 2;
    a
};

/// A coin worth nothing, for calls that want one when nothing of it is paid.
pub fn no_coin(t: &mut Ptb, kind: &Type) -> Arg {
    t.call(&FRAMEWORK, "coin", "zero", vec![kind.clone()], vec![])
}

pub fn from_balance(t: &mut Ptb, kind: &Type, balance: Arg) -> Arg {
    t.call(&FRAMEWORK, "coin", "from_balance", vec![kind.clone()], vec![balance])
}

pub fn into_balance(t: &mut Ptb, kind: &Type, coin: Arg) -> Arg {
    t.call(&FRAMEWORK, "coin", "into_balance", vec![kind.clone()], vec![coin])
}

/// What a dry run answered.
#[derive(Clone, Debug, Default)]
pub struct Sim {
    pub ok: bool,
    pub error: Option<String>,
    /// The fee before storage comes back: what the budget must cover.
    pub cost: u64,
    /// The fee after it.
    pub fee: i64,
    /// (who, coin type, change), the fee included in SUI.
    pub changes: Vec<(String, String, i128)>,
    /// The bytes each command gave back.
    pub outputs: Vec<Vec<Vec<u8>>>,
}

/// Why a step failed, from the node's own fields.
fn why(e: &M) -> String {
    let Some(a) = e.msg(4) else {
        return match e.u64(3) {
            Some(1) => "the fee is more than the SUI set aside for it".into(),
            Some(8 | 41) => "the wallet does not hold enough of a coin".into(),
            _ => tidy(e.str(1).unwrap_or("no reason given"), 300),
        };
    };
    let at = a.msg(2);
    let part = |n: u32| at.as_ref().and_then(|l| l.str(n)).unwrap_or("").to_string();
    let named = a.msg(3).and_then(|c| c.str(5).or(c.str(3)).map(|s| tidy(s, 120))).filter(|s| !s.is_empty());
    format!("the contract refused it in {}::{} ({})", part(2), part(5), named.unwrap_or_else(|| format!("code {}", a.u64(1).unwrap_or(0))))
}

fn read_sim(b: &[u8]) -> Option<Sim> {
    let m = M::read(b)?;
    let t = m.msg(1)?;
    let e = t.msg(4)?;
    let status = e.msg(4)?;
    let gas = e.msg(6).unwrap_or_default();
    let g = |n: u32| gas.u64(n).unwrap_or(0);
    let ok = status.u64(1) == Some(1);
    Some(Sim {
        ok,
        error: (!ok).then(|| status.msg(2).map_or_else(|| "no reason given".into(), |e| why(&e))),
        cost: g(1) + g(2),
        fee: (g(1) + g(2)) as i64 - g(3) as i64,
        changes: t.msgs(8).iter().filter_map(|c| Some((address(c.str(1)?)?, coin_type(c.str(2)?)?, c.str(3)?.parse().ok()?))).collect(),
        outputs: m.msgs(2).iter().map(|c| c.msgs(1).iter().map(|o| o.msg(2).and_then(|b| b.bytes(2)).unwrap_or(&[]).to_vec()).collect()).collect(),
    })
}

/// Runs a transaction on a node without signing or sending it. With `real` every check of a sent transaction applies;
/// without it only the commands run, which is how a contract is asked something.
pub async fn simulate(http: &reqwest::Client, tx: &[u8], real: bool) -> Result<Sim, String> {
    let w = W::default().msg(1, W::default().msg(1, W::default().bytes(2, tx))).mask(2, &["transaction.effects.status", "transaction.effects.gas_used", "transaction.balance_changes", "command_outputs"]).u64(3, !real as u64);
    let b = call(http, "TransactionExecutionService/SimulateTransaction", w).await?;
    read_sim(&b).ok_or_else(|| "The dry run gave an answer that cannot be read.".into())
}

/// Asks contracts for values: the bytes each command gives back.
pub async fn view(http: &reqwest::Client, t: &Ptb) -> Result<Vec<Vec<Vec<u8>>>, String> {
    let s = simulate(http, &t.bytes(&[0u8; 32], &[], epoch(http).await?.1, 50_000_000_000, None), false).await?;
    if s.ok { Ok(s.outputs) } else { Err(s.error.unwrap_or_default()) }
}

/// The epoch now (a day long) and the network's own price for a unit of work in it.
pub async fn epoch(http: &reqwest::Client) -> Result<(u64, u64), String> {
    static SEEN: Mutex<Option<(Instant, (u64, u64))>> = Mutex::new(None);
    if let Some((at, p)) = *SEEN.lock().unwrap() && at.elapsed() < Duration::from_mins(2) {
        return Ok(p);
    }
    let b = call(http, "LedgerService/GetEpoch", W::default().mask(2, &["epoch", "reference_gas_price"])).await?;
    let e = M::read(&b).and_then(|m| m.msg(1)).and_then(|e| Some((e.u64(1)?, e.u64(8).filter(|p| *p > 0)?))).ok_or("The network fee could not be read.")?;
    *SEEN.lock().unwrap() = Some((Instant::now(), e));
    Ok(e)
}

/// A transaction ready for the wallet, with its dry run.
pub struct Built {
    pub tx: Vec<u8>,
    pub sim: Sim,
    pub budget: u64,
}

/// Sets the fee and dry runs the exact bytes the wallet will sign. `spent` is the SUI the commands take from the coin
/// that pays the fee.
pub async fn finish(http: &reqwest::Client, t: &Ptb, wallet: &str, sui: &Purse, spent: u64) -> Result<Built, String> {
    let from = addr(wallet).ok_or("not a Sui wallet")?;
    let direct = sui.fee_direct();
    let gas: Vec<Ref> = if direct { vec![] } else { sui.objects.iter().map(|o| o.0.clone()).collect() };
    let free = sui.total.saturating_sub(spent).min(if direct { sui.direct } else { sui.in_objects() });
    if free < 3_000_000 {
        return Err("Not enough SUI for the network fee: keep at least 0.03 SUI in the wallet besides what this uses.".into());
    }
    let (now, price) = epoch(http).await?;
    let mut any = [0u8; 4];
    getrandom::fill(&mut any).map_err(|e| e.to_string())?;
    let once = direct.then_some((now, u32::from_le_bytes(any)));
    let first = simulate(http, &t.bytes(&from, &gas, price, free.min(MOST_FEE), once), true).await?;
    if !first.ok {
        return Ok(Built { tx: vec![], budget: 0, sim: first });
    }
    // A quarter more than it cost here: prices and ticks move until the signature.
    let budget = (first.cost + first.cost / 4 + 2_000_000).min(free);
    let tx = t.bytes(&from, &gas, price, budget, once);
    let sim = simulate(http, &tx, true).await?;
    Ok(Built { tx, sim, budget })
}

#[cfg(test)]
#[path = "sui/live.rs"]
mod live;
