//! What waits in a Safe, and the next owner's turn: every open transaction of a Safe (or of the Safes a wallet owns), who
//! signed it, what it does, and what this owner can do now: sign, or sign and execute in one transaction when theirs is the
//! last signature needed. What was made or signed here is kept here too, so the next owner sees it without a question to the
//! Safe service, which allows few of them (5,000 a month without a key). The hash of each transaction is worked out here again from its own fields, and the owners, the
//! threshold and the number that runs next come from the chain, so a wrong answer of the Safe service is never signed.

use crate::safe::{checksum, info, network, safe_tx_hash, service, typed_data, Info};
use crate::tools::{opt_str, ToolError};
use alloy_primitives::{keccak256, Signature, B256, U256};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const ZERO: &str = "0x0000000000000000000000000000000000000000";
/// The only contracts a Safe may hand control to here: MultiSendCallOnly, which just runs a list of calls.
const BATCHERS: [&str; 2] = [crate::safe::MULTISEND_141, crate::safe::MULTISEND_130];

struct Tx { to: String, value: U256, data: Vec<u8>, operation: u8, nonce: u64, signed: Vec<(String, Vec<u8>)>, at: String }

fn bytes(h: &str) -> Vec<u8> { crate::safe::hex_bytes(h) }

/// A transaction of the service, only when its hash is the one its fields give. With refund fields it is left to the Safe app.
fn read(chain: i64, safe: &str, t: &Value) -> Option<Tx> {
    let zero = |k: &str| match &t[k] { Value::Null => true, Value::Number(n) => n.as_u64() == Some(0), Value::String(s) => s == "0" || s == ZERO, _ => false };
    if !["safeTxGas", "baseGas", "gasPrice", "gasToken", "refundReceiver"].iter().all(|k| zero(k)) { return None; }
    let nonce = t["nonce"].as_u64().or_else(|| t["nonce"].as_str()?.parse().ok())?;
    let (to, value, data, operation) = (t["to"].as_str()?.to_string(), t["value"].as_str().unwrap_or("0").parse::<U256>().ok()?, bytes(t["data"].as_str().unwrap_or("0x")), u8::try_from(t["operation"].as_u64()?).ok()?);
    if operation > 1 || operation == 1 && !BATCHERS.iter().any(|b| b.eq_ignore_ascii_case(&to)) { return None; }
    let hash = safe_tx_hash(chain, safe, &to, value, &data, operation, nonce);
    if !t["safeTxHash"].as_str()?.eq_ignore_ascii_case(&hash.to_string()) { return None; }
    let signed = t["confirmations"].as_array().into_iter().flatten().filter_map(|c| {
        let (owner, sig) = (c["owner"].as_str()?.to_lowercase(), bytes(c["signature"].as_str()?));
        signer(&hash, &sig).is_some_and(|w| w == owner).then_some((owner, sig))
    }).collect();
    Some(Tx { to, value, data, operation, nonce, signed, at: t["submissionDate"].as_str().unwrap_or("").into() })
}

/// Who gave a 65 byte signature: a plain one, one over the wallet's message form (v + 4), or an approval on chain (v = 1).
fn signer(hash: &B256, sig: &[u8]) -> Option<String> {
    if sig.len() != 65 { return None; }
    let v = sig[64];
    if v == 1 { return Some(crate::safe::hex(&sig[12..32])); }
    let (h, v) = if v > 30 { (keccak256([b"\x19Ethereum Signed Message:\n32".as_slice(), hash.as_slice()].concat()), v - 4) } else { (*hash, v) };
    if !matches!(v, 27 | 28) { return None; }
    Signature::from_bytes_and_parity(&sig[..64], v == 28).recover_address_from_prehash(&h).ok().map(|a| a.to_string().to_lowercase())
}

/// The calls inside: the call itself, or each call of a batch. None when a batch cannot be read.
fn calls(t: &Tx) -> Option<Vec<(String, String, u128)>> {
    if t.operation == 0 { return Some(vec![(t.to.to_lowercase(), crate::safe::hex(&t.data), t.value.saturating_to())]); }
    let n = U256::from_be_slice(t.data.get(36..68)?).saturating_to::<usize>();
    let mut b = t.data.get(68..68usize.checked_add(n)?)?;
    let mut out = vec![];
    while !b.is_empty() {
        let len = U256::from_be_slice(b.get(53..85)?).saturating_to::<usize>();
        let end = 85usize.checked_add(len)?;
        if b[0] != 0 { return None; }
        out.push((crate::safe::hex(&b[1..21]), crate::safe::hex(b.get(85..end)?), U256::from_be_slice(&b[21..53]).saturating_to()));
        b = &b[end..];
    }
    (!out.is_empty()).then_some(out)
}

/// What `me` can do now with a transaction `signed` by these owners.
fn turn(i: &Info, nonce: u64, signed: &[String], me: Option<&str>) -> &'static str {
    let has = |w: &str, l: &[String]| l.iter().any(|x| x.eq_ignore_ascii_case(w));
    let have = signed.iter().filter(|s| has(s, &i.owners)).count() as u64;
    let next = nonce == i.nonce;
    if nonce < i.nonce { return "done"; }
    let Some(me) = me else { return "connect" };
    if have >= i.threshold { return if next { "execute" } else { "wait_turn" }; }
    if !has(me, &i.owners) { return "not_owner"; }
    if has(me, signed) { return "wait_others"; }
    if have + 1 >= i.threshold && next { "sign_and_execute" } else { "sign" }
}

/// execTransaction with the signatures the Safe needs, in owner order. The one who sends it needs no separate signature:
/// sending it is theirs (r = the owner, v = 1).
fn exec_data(t: &Tx, i: &Info, me: &str) -> String {
    let me = me.to_lowercase();
    let mut sigs: Vec<(String, Vec<u8>)> = t.signed.iter().filter(|(o, _)| i.owners.iter().any(|x| x.eq_ignore_ascii_case(o))).cloned().collect();
    sigs.dedup_by(|a, b| a.0 == b.0);
    if !sigs.iter().any(|(o, _)| *o == me) && (sigs.len() as u64) < i.threshold {
        let mut own = vec![0u8; 12];
        own.extend(bytes(&me));
        own.extend([0u8; 32]);
        own.push(1);
        sigs.push((me, own));
    }
    sigs.truncate(i.threshold as usize);
    sigs.sort_by(|a, b| a.0.cmp(&b.0));
    let sigs: Vec<u8> = sigs.into_iter().flat_map(|(_, s)| s).collect();
    let word = |n: usize| U256::from(n).to_be_bytes::<32>().to_vec();
    let tail = |b: &[u8]| { let mut x = word(b.len()); x.extend_from_slice(b); while x.len() % 32 != 0 { x.push(0) } x };
    let (data, sig) = (tail(&t.data), tail(&sigs));
    let mut out = bytes(&crate::launchpads::selector("execTransaction(address,uint256,bytes,uint8,uint256,uint256,uint256,address,address,bytes)"));
    out.extend([0u8; 12]);
    out.extend(bytes(&t.to));
    out.extend(t.value.to_be_bytes::<32>());
    out.extend(word(320));
    out.extend(word(t.operation as usize));
    for _ in 0..5 { out.extend(word(0)); }
    out.extend(word(320 + data.len()));
    out.extend(data);
    out.extend(sig);
    crate::safe::hex(&out)
}

/// "claimRewards" -> "Claim rewards".
fn plain_words(f: &str) -> String {
    let mut o = String::new();
    for c in f.trim_start_matches('_').chars().take(40) {
        if c.is_ascii_uppercase() && !o.is_empty() { o.push(' '); }
        o.push(if c == '_' { ' ' } else if o.is_empty() { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() });
    }
    if o.is_empty() { "Contract call".into() } else { o }
}

/// A short name for the list, from the service's reading of the call; the page of the transaction decodes it itself.
fn title(t: &Value) -> String {
    if let Some(n) = t["btbTitle"].as_str().filter(|n| !n.is_empty()) { return n.chars().take(80).collect(); }
    let d = &t["dataDecoded"];
    let inner = d["parameters"][0]["valueDecoded"].as_array().and_then(|a| a.iter().rev().find_map(|x| x["dataDecoded"]["method"].as_str()));
    match inner.or(d["method"].as_str()) {
        Some("transfer") => "Send tokens".into(),
        Some("multiSend") | None if t["data"].as_str().is_some_and(|x| x.len() > 2) => "Contract call".into(),
        None => "Send".into(),
        Some(m) => plain_words(m),
    }
}

/// Questions the Safe service still answers this month, as it said last. The last thousand are kept for signing.
static LEFT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MAX);
fn spare() -> bool { LEFT.load(std::sync::atomic::Ordering::Relaxed) > 1000 }

/// The Safe service allows only a few questions a second from one address, so they go one after another, and one that was
/// refused for that is asked once more.
async fn get(http: &reqwest::Client, url: String) -> Result<Option<Value>, ()> {
    static NEXT: LazyLock<Mutex<Instant>> = LazyLock::new(|| Mutex::new(Instant::now()));
    for last in [false, true] {
        let at = { let mut n = NEXT.lock().unwrap(); let at = (*n).max(Instant::now()); *n = at + Duration::from_millis(520); at };
        // A long line means the answer would come too late to be of use.
        if at.duration_since(Instant::now()) > Duration::from_secs(12) { return Err(()); }
        tokio::time::sleep_until(at.into()).await;
        let r = crate::safe::req(http, http.get(&url)).timeout(Duration::from_secs(10)).send().await.map_err(|_| ())?;
        if let Some(n) = r.headers().get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()?.parse().ok()) { LEFT.store(n, std::sync::atomic::Ordering::Relaxed); }
        match r.status().as_u16() {
            404 => return Ok(None),
            429 if !last => tokio::time::sleep(Duration::from_millis(1100)).await,
            200..=299 => return r.json().await.map(Some).map_err(|_| ()),
            _ => return Err(()),
        }
    }
    Err(())
}

type Kept<T> = LazyLock<Mutex<HashMap<String, (Instant, T)>>>;
fn kept<T: Clone>(m: &Kept<T>, k: &str, secs: u64) -> Option<T> { m.lock().unwrap().get(k).filter(|(at, _)| at.elapsed().as_secs() < secs).map(|(_, v)| v.clone()) }
fn keep<T>(m: &Kept<T>, k: String, v: T) { let mut m = m.lock().unwrap(); if m.len() > 3000 { m.clear() } m.insert(k, (Instant::now(), v)); }

/// A Safe's owners, threshold and next number, from the chain. Kept 20 seconds.
async fn state(http: &reqwest::Client, chain: i64, safe: &str) -> Option<Info> {
    static K: Kept<Info> = LazyLock::new(Default::default);
    let key = format!("{chain}:{}", safe.to_lowercase());
    if let Some(i) = kept(&K, &key, 20) { return Some(i); }
    let i = info(http, chain, safe).await?;
    keep(&K, key, i.clone());
    Some(i)
}

/// The networks where a wallet is itself a Safe, read from the chain and kept an hour; then the networks that did not answer.
async fn safe_on(http: &reqwest::Client, wallet: &str) -> (Vec<i64>, Vec<i64>) {
    static K: Kept<Vec<i64>> = LazyLock::new(Default::default);
    let key = wallet.to_lowercase();
    if let Some(v) = kept(&K, &key, 3600) { return (v, vec![]); }
    let own = futures::future::join_all(crate::safe::CHAINS.map(|c| { let key = &key; async move {
        // No code, or code that only points to another contract: not a Safe there.
        match crate::contracts::code_at(http, c, key).await { Err(_) => (c, None), Ok(x) if x.is_empty() || x.starts_with(&[0xef, 0x01, 0x00]) => (c, Some(false)), Ok(_) => (c, info(http, c, key).await.map(|_| true)) }
    } })).await;
    let on: Vec<i64> = own.iter().filter(|x| x.1 == Some(true)).map(|x| x.0).collect();
    let missed: Vec<i64> = own.iter().filter(|x| x.1.is_none()).map(|x| x.0).collect();
    if missed.is_empty() { keep(&K, key, on.clone()); }
    (on, missed)
}

// ---- what was made or signed here ----

/// Service answers of the transactions made or signed on BTB, by chain and hash, with the time they were last touched.
/// Written to disk; gone once they ran, or after 30 days.
type Records = HashMap<String, (i64, i64, Value)>;
static RECORDS: LazyLock<Mutex<Records>> = LazyLock::new(|| Mutex::new(crate::persist::load("safe-queue").unwrap_or_default()));

fn record(chain: i64, t: &Value) {
    let Some(hash) = t["safeTxHash"].as_str() else { return };
    let now = chrono::Utc::now().timestamp();
    let mut m = RECORDS.lock().unwrap();
    m.retain(|_, r| now - r.1 < 30 * 86400);
    if m.len() > 20_000 { return; }
    let key = format!("{chain}:{}", hash.to_lowercase());
    let known = m.get(&key).map(|r| r.2.clone());
    m.insert(key, (chain, now, joined(t, known.as_ref())));
    let copy = m.clone();
    drop(m);
    tokio::task::spawn_blocking(move || crate::persist::save("safe-queue", &copy));
}
fn recorded(chain: i64, hash: &str) -> Option<Value> { RECORDS.lock().unwrap().get(&format!("{chain}:{}", hash.to_lowercase())).map(|r| r.2.clone()) }
fn drop_record(chain: i64, hash: &str) { RECORDS.lock().unwrap().remove(&format!("{chain}:{}", hash.to_lowercase())); }

/// One answer with the signatures of both.
fn joined(t: &Value, more: Option<&Value>) -> Value {
    let mut out = t.clone();
    let mut all = t["confirmations"].as_array().cloned().unwrap_or_default();
    for c in more.and_then(|m| m["confirmations"].as_array()).into_iter().flatten() {
        if !all.iter().any(|x| x["owner"].as_str().unwrap_or("").eq_ignore_ascii_case(c["owner"].as_str().unwrap_or("-"))) { all.push(c.clone()); }
    }
    out["confirmations"] = json!(all);
    out
}

/// A transaction just proposed from BTB, with its first signature.
#[allow(clippy::too_many_arguments)]
pub fn proposed(chain: i64, safe: &str, to: &str, value: U256, data: &[u8], operation: u8, nonce: u64, hash: &str, sender: &str, signature: &str, name: &str) {
    forget(chain, safe);
    record(chain, &json!({ "safe": checksum(safe), "to": checksum(to), "value": value.to_string(), "data": crate::safe::hex(data), "operation": operation, "nonce": nonce, "safeTxHash": hash, "btbTitle": name,
        "submissionDate": chrono::Utc::now().to_rfc3339(), "isExecuted": false, "confirmations": [{ "owner": checksum(sender), "signature": signature.trim() }] }));
}

fn number(t: &Value) -> Option<u64> { t["nonce"].as_u64().or_else(|| t["nonce"].as_str()?.parse().ok()) }

/// One line of a list. None once its number has passed.
fn line(chain: i64, safe: &str, i: &Info, t: &Value) -> Option<Value> {
    let (hash, nonce) = (t["safeTxHash"].as_str()?, number(t)?);
    if nonce < i.nonce { return None; }
    let r = read(chain, safe, t);
    let signed: Vec<String> = match &r { Some(r) => r.signed.iter().map(|x| x.0.clone()).collect(), None => t["confirmations"].as_array().into_iter().flatten().filter_map(|c| c["owner"].as_str().map(str::to_lowercase)).collect() };
    Some(json!({
        "chainId": chain, "chain": crate::portfolio::chain_label(chain), "safe": checksum(safe), "safeTxHash": hash, "nonce": nonce, "runsNext": nonce == i.nonce,
        "title": title(t), "signedBy": signed, "signatures": signed.len(), "required": i.threshold, "submittedAt": t["submissionDate"],
        "url": r.map(|_| format!("{}/safe/tx/{chain}/{hash}", crate::signlink::public_url())), "safeAppLink": crate::safe::app_link(chain, &checksum(safe), hash),
    }))
}

/// The open transactions made or signed on BTB, of this Safe or of the Safes this wallet owns. Asks only the chain.
async fn known(http: &reqwest::Client, wallet: &str) -> Vec<Value> {
    let all: Vec<(i64, i64, Value)> = RECORDS.lock().unwrap().values().cloned().collect();
    let mut safes: Vec<(i64, String)> = all.iter().filter_map(|r| Some((r.0, r.2["safe"].as_str()?.to_lowercase()))).collect();
    safes.sort();
    safes.dedup();
    let states: HashMap<(i64, String), Info> = futures::stream::StreamExt::collect::<Vec<_>>(futures::stream::StreamExt::buffer_unordered(futures::stream::iter(safes.into_iter().filter(|(c, s)| s.eq_ignore_ascii_case(wallet) || owner_of(*c, s, wallet)).map(|(c, s)| async move { state(http, c, &s).await.map(|i| ((c, s), i)) })), 6)).await.into_iter().flatten().collect();
    let mut out = vec![];
    for (c, _, t) in &all {
        let safe = t["safe"].as_str().unwrap_or("").to_lowercase();
        let Some(i) = states.get(&(*c, safe.clone())) else { continue };
        keep(&OWNERS, format!("{c}:{safe}"), i.owners.clone());
        if !safe.eq_ignore_ascii_case(wallet) && !i.owners.iter().any(|o| o.eq_ignore_ascii_case(wallet)) { continue; }
        match line(*c, &safe, i, t) { Some(l) => out.push(l), None => drop_record(*c, t["safeTxHash"].as_str().unwrap_or("")) }
    }
    out
}

/// The owners of the Safes with a record, noted when it was made, so a wallet's look does not read every Safe.
static OWNERS: Kept<Vec<String>> = LazyLock::new(Default::default);
/// Not known (after a restart) counts as yes: the chain then says.
fn owner_of(chain: i64, safe: &str, wallet: &str) -> bool { kept(&OWNERS, &format!("{chain}:{safe}"), 86400).is_none_or(|o| o.iter().any(|x| x.eq_ignore_ascii_case(wallet))) }

/// The Safes a wallet owns, from the service. Kept a day.
async fn owned(http: &reqwest::Client, wallet: &str) -> (Vec<(i64, String)>, Vec<i64>) {
    static K: Kept<Vec<(i64, String)>> = LazyLock::new(Default::default);
    let key = wallet.to_lowercase();
    if let Some(v) = kept(&K, &key, 86400) { return (v, vec![]); }
    if !spare() { return (vec![], crate::safe::CHAINS.to_vec()); }
    let found = futures::future::join_all(crate::safe::CHAINS.map(|c| async move { (c, get(http, format!("{}/owners/{}/safes/", service(c).unwrap_or_default(), checksum(wallet))).await) })).await;
    let (mut list, mut missed) = (vec![], vec![]);
    for (c, r) in found {
        match r { Ok(v) => list.extend(v.unwrap_or_default()["safes"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(|s| (c, s.to_lowercase()))).take(10)), Err(()) => missed.push(c) }
    }
    list.truncate(24);
    if missed.is_empty() { keep(&K, key, list.clone()); }
    (list, missed)
}

static OPEN: Kept<Vec<Value>> = LazyLock::new(Default::default);
pub(crate) fn forget(chain: i64, safe: &str) { OPEN.lock().unwrap().remove(&format!("{chain}:{}", safe.to_lowercase())); }

/// The open transactions of one Safe on one network, from the service. Kept ten minutes, and forgotten when an owner signs here.
async fn open_of(http: &reqwest::Client, chain: i64, safe: &str) -> Result<Vec<Value>, ()> {
    let key = format!("{chain}:{safe}");
    if let Some(v) = kept(&OPEN, &key, 600) { return Ok(v); }
    if !spare() { return Err(()); }
    let base = service(chain).ok_or(())?;
    let i = state(http, chain, safe).await.ok_or(())?;
    let v = get(http, format!("{base}/safes/{}/multisig-transactions/?executed=false&trusted=true&nonce__gte={}&limit=40&ordering=nonce", checksum(safe), i.nonce)).await?.unwrap_or_default();
    let out: Vec<Value> = v["results"].as_array().into_iter().flatten().filter_map(|t| line(chain, safe, &i, t)).collect();
    keep(&OPEN, key, out.clone());
    Ok(out)
}

fn answer(w: &str, is_safe: bool, mut txs: Vec<Value>) -> Value {
    let me = w.to_lowercase();
    txs.sort_by_key(|t| (t["chainId"].as_i64(), t["nonce"].as_u64()));
    for t in &mut txs {
        let mine = t["signedBy"].as_array().is_some_and(|s| s.iter().any(|x| x.as_str() == Some(&me)));
        t["yourTurn"] = if is_safe { Value::Null } else { json!(!mine && t["signatures"].as_u64() < t["required"].as_u64() || t["runsNext"] == true && t["signatures"].as_u64() >= t["required"].as_u64()) };
    }
    json!({ "wallet": w, "isSafe": is_safe, "count": txs.len(), "transactions": txs })
}

/// For every page of the site: whether the wallet is a Safe, and what was made or signed on BTB and still waits.
pub async fn notices(http: &reqwest::Client, wallet: &str) -> Value {
    let ((on, _), txs) = futures::join!(safe_on(http, wallet), known(http, wallet));
    answer(wallet, !on.is_empty(), txs)
}

/// `safe_queue`: what waits for signatures, for a Safe or for the Safes of an owner, wherever it was made.
pub async fn safe_queue(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let w = opt_str(a, "wallet")?.filter(|w| crate::safe::is_address(w)).ok_or_else(|| ToolError("wallet must be the 0x address of a Safe or of one of its owners.".into()))?;
    let only = match opt_str(a, "chain")? { Some(c) => Some(crate::lite::token_chain_id(&c).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?), None => None };
    let ((on, mut missed), mut txs) = futures::join!(safe_on(http, &w), known(http, &w));
    let is_safe = !on.is_empty();
    let list = if is_safe { on.into_iter().map(|c| (c, w.to_lowercase())).collect() } else { let (l, m) = owned(http, &w).await; missed = m; l };
    let list: Vec<_> = list.into_iter().filter(|x| only.is_none_or(|c| c == x.0)).collect();
    let got = futures::future::join_all(list.iter().map(|(c, s)| open_of(http, *c, s))).await;
    txs.retain(|t| only.is_none_or(|c| t["chainId"] == c));
    for ((c, _), r) in list.iter().zip(got) {
        match r {
            Ok(v) => for t in v {
                match txs.iter_mut().find(|x| x["safeTxHash"] == t["safeTxHash"]) { Some(x) => if x["signatures"].as_u64() < t["signatures"].as_u64() { *x = t }, None => txs.push(t) }
            },
            Err(()) => missed.push(*c),
        }
    }
    missed.retain(|c| only.is_none_or(|o| o == *c));
    missed.sort_unstable();
    missed.dedup();
    let mut out = answer(&w, is_safe, txs);
    out["safes"] = json!(list.iter().map(|(c, s)| json!({ "chainId": c, "address": checksum(s) })).collect::<Vec<_>>());
    out["notRead"] = json!(missed.iter().map(|c| crate::portfolio::chain_label(*c)).collect::<Vec<_>>());
    Ok(out)
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "safe_queue", "title": "Transactions waiting in a Safe",
        "description": "Open transactions of a Safe multisig that still wait for owners: what each one is, who signed, how many signatures are missing, whether it runs next, and the page where an owner signs it or signs and executes it in one transaction. Give the Safe, or the wallet of an owner to see all of their Safes.",
        "inputSchema": { "type": "object", "properties": { "wallet": { "type": "string", "description": "0x address of the Safe or of an owner." }, "chain": { "type": "string", "description": "Only this chain (name or id)." } }, "required": ["wallet"] },
        "annotations": read })
}

/// One transaction with everything an owner needs before the press. `me` is the wallet that would sign.
pub async fn one(http: &reqwest::Client, chain: i64, hash: &str, me: Option<&str>) -> Result<Value, String> {
    if network(chain).is_none() || hash.len() != 66 || !hash[2..].chars().all(|c| c.is_ascii_hexdigit()) { return Err("This is not a Safe transaction BTB can read.".into()); }
    let base = service(chain).unwrap_or_default();
    // The service is asked once a minute at most; what was signed on BTB meanwhile is known here already.
    static SEEN: Kept<Value> = LazyLock::new(Default::default);
    let (key, own) = (format!("{chain}:{}", hash.to_lowercase()), recorded(chain, hash));
    let t = match kept(&SEEN, &key, 60) {
        Some(t) => t,
        None => match (get(http, format!("{base}/multisig-transactions/{hash}/")).await, &own) {
            (Ok(Some(t)), _) => { keep(&SEEN, key.clone(), t.clone()); t }
            (_, Some(t)) => t.clone(),
            (Ok(None), None) => return Err("The Safe service does not know this transaction. It may have been removed, or replaced by another one.".into()),
            (Err(()), None) => return Err("The Safe service did not answer. Try again in a moment.".into()),
        },
    };
    let mut t = joined(&t, own.as_ref());
    if let Some(n) = own.as_ref().and_then(|o| o["btbTitle"].as_str()).filter(|n| !n.is_empty()) { t["btbTitle"] = json!(n); }
    let safe = t["safe"].as_str().unwrap_or("").to_lowercase();
    let link = crate::safe::app_link(chain, &checksum(&safe), hash);
    let i = state(http, chain, &safe).await.ok_or("The network did not answer. Try again in a moment.")?;
    // It ran since the last question: the next look asks again for how it ended.
    if t["isExecuted"] != true && number(&t).is_some_and(|n| n < i.nonce) && let Ok(Some(now)) = get(http, format!("{base}/multisig-transactions/{hash}/")).await {
        if now["isExecuted"] == true { drop_record(chain, hash); }
        keep(&SEEN, key, now.clone());
        t = now;
    }
    if own.is_some() && t["isExecuted"] != true { keep(&OWNERS, format!("{chain}:{safe}"), i.owners.clone()); }
    let mut out = json!({ "chainId": chain, "chain": crate::portfolio::chain_label(chain), "safe": checksum(&safe), "safeTxHash": hash, "title": title(&t), "required": i.threshold, "owners": i.owners.iter().map(|o| checksum(o)).collect::<Vec<_>>(), "nonce": t["nonce"], "nextNonce": i.nonce, "safeAppLink": link, "transactionHash": t["transactionHash"] });
    if t["isExecuted"] == true {
        out["action"] = json!(if t["isSuccessful"] == false { "failed" } else { "done" });
        out["signedBy"] = json!(t["confirmations"].as_array().into_iter().flatten().filter_map(|c| c["owner"].as_str()).collect::<Vec<_>>());
        return Ok(out);
    }
    let Some(tx) = read(chain, &safe, &t) else {
        out["action"] = json!("safe_app");
        out["why"] = json!("BTB cannot check this transaction in full, so it is not signed here. Open it in the Safe app.");
        return Ok(out);
    };
    let signed: Vec<String> = tx.signed.iter().map(|x| x.0.clone()).collect();
    let mut act = turn(&i, tx.nonce, &signed, me);
    out["signedBy"] = json!(signed.iter().map(|o| checksum(o)).collect::<Vec<_>>());
    out["signatures"] = json!(signed.len());
    out["submittedAt"] = json!(tx.at);
    if act == "done" { out["action"] = json!("replaced"); return Ok(out); }
    let Some(inner) = calls(&tx) else { out["action"] = json!("safe_app"); out["why"] = json!("BTB cannot read what is inside this batch, so it is not signed here."); return Ok(out) };
    let steps: Vec<crate::sim::Step> = inner.iter().map(|(t, d, v)| crate::sim::Step { to: t, data: d, value: *v }).collect();
    let told = futures::future::join_all(inner.iter().take(8).map(|(to, data, value)| async move {
        let a = Map::from_iter([("chain".to_string(), json!(chain.to_string())), ("to".into(), json!(to)), ("data".into(), json!(data)), ("valueEth".into(), json!(crate::lite::format_units(&value.to_string(), 18)))]);
        crate::contracts::explain_tx(&a, http).await.ok()
    }));
    let run = matches!(act, "execute" | "sign_and_execute");
    let exec = me.filter(|_| run).map(|m| exec_data(&tx, &i, m));
    let whole = async { match (&exec, me) { (Some(d), Some(m)) => crate::sim::steps(http, chain, m, &[crate::sim::Step { to: &safe, data: d, value: 0 }]).await.first().cloned(), _ => None } };
    let (dry, told, whole) = futures::join!(crate::sim::run(http, chain, &safe, &steps), told, whole);
    let mut warn: Vec<String> = vec![];
    if inner.iter().any(|x| x.0 == safe && x.1.len() > 2) { warn.push("This changes the Safe itself: its owners, how many must sign, or what may control it. Sign only if you expect exactly that.".into()); }
    if inner.len() > 8 { warn.push(format!("It has {} calls; the first 8 are shown.", inner.len())); }
    let mut rows = vec![];
    for (e, (to, _, _)) in told.iter().zip(&inner) {
        let r = e.as_ref().map(|e| e["steps"][0].clone()).unwrap_or_default();
        for a in e.as_ref().and_then(|e| e["alerts"].as_array()).into_iter().flatten().filter_map(|a| a.as_str()) { warn.push(a.trim_start_matches("Step 1: ").to_string()); }
        rows.push(json!({ "to": checksum(to), "knownAs": r["knownAs"], "function": r["function"], "action": r["action"].as_str().map(str::to_string).or_else(|| r["function"].as_str().map(|f| plain_words(f.split('(').next().unwrap_or(f)))) }));
    }
    let mut reason = whole.as_ref().filter(|w| w["status"] == "reverted").map(|w| w["reason"].as_str().unwrap_or("it would fail").to_string());
    if let Some((res, moved)) = &dry {
        if let Some(bad) = res.iter().find(|r| r["status"] == "reverted") { reason = Some(bad["reason"].as_str().unwrap_or("it would fail").to_string()); }
        let coin = crate::swap::native_symbol(chain);
        let mut mv: Vec<(&String, &i128)> = moved.net.iter().collect();
        mv.sort_by_key(|x| x.1.signum());
        out["moves"] = json!(futures::future::join_all(mv.into_iter().take(12).map(|(a, n)| async move {
            let (sym, dec) = if a == crate::outcome::COIN { (coin.to_string(), Some(18)) } else { let (s, d) = futures::join!(crate::builders::symbol(http, chain, a), crate::builders::decimals(http, chain, a)); (s, d.ok()) };
            json!({ "way": if *n < 0 { "out" } else { "in" }, "token": a, "symbol": sym, "amount": dec.map(|d| crate::builders::units(n.unsigned_abs(), d)) })
        })).await);
    }
    // Later numbers are tested as the Safe is now; what runs before them can still change that.
    if reason.is_some() && tx.nonce == i.nonce { act = "would_fail"; }
    let unsure = run && !whole.as_ref().is_some_and(|w| matches!(w["status"].as_str(), Some("passed" | "reverted")));
    if unsure && act != "would_fail" { act = "unknown"; }
    out["dryRun"] = json!(match (&reason, &dry) { (Some(_), _) => "fails", (None, Some(_)) => "passes", _ => "unknown" });
    if let Some(r) = reason { out["dryRunReason"] = json!(r); }
    out["action"] = json!(act);
    out["steps"] = json!(rows);
    out["warnings"] = json!(warn);
    if matches!(act, "sign" | "sign_and_execute") { out["typedData"] = typed_data(chain, &safe, &tx.to, tx.value, &tx.data, tx.operation, tx.nonce); }
    if let Some(d) = exec.filter(|_| matches!(act, "execute" | "sign_and_execute")) { out["execute"] = json!({ "to": checksum(&safe), "data": d, "value": "0x0" }); }
    Ok(out)
}

/// GET /api/v1/safe/tx/{chain}/{hash}?owner=0x...
pub async fn http_one(State(app): State<crate::App>, Path((chain, hash)): Path<(i64, String)>, Query(q): Query<HashMap<String, String>>) -> Response {
    let me = q.get("owner").map(String::as_str).filter(|w| crate::safe::is_address(w));
    match one(&app.http, chain, &hash, me).await {
        Ok(v) => crate::safe::reply(StatusCode::OK, v),
        Err(e) => crate::safe::reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

/// POST /api/v1/safe/confirm {chain, safeTxHash, signature}: an owner's signature, checked, then put in the Safe's queue.
pub async fn http_confirm(State(app): State<crate::App>, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let done: Result<(), String> = async {
        let (chain, hash, sig) = (v["chain"].as_i64().unwrap_or(0), v["safeTxHash"].as_str().unwrap_or(""), v["signature"].as_str().unwrap_or("").trim());
        let base = service(chain).ok_or("The Safe service does not cover this chain.")?;
        let h: B256 = hash.parse().map_err(|_| "This is not a Safe transaction.")?;
        let who = signer(&h, &bytes(sig)).ok_or("This is not a valid signature.")?;
        let mut t = match recorded(chain, &h.to_string()) { Some(t) => t, None => get(&app.http, format!("{base}/multisig-transactions/{h}/")).await.ok().flatten().ok_or("The Safe service did not answer. Try again in a moment.")? };
        let i = info(&app.http, chain, t["safe"].as_str().unwrap_or("")).await.ok_or("The network did not answer. Try again in a moment.")?;
        if !i.owners.iter().any(|o| o.eq_ignore_ascii_case(&who)) { return Err("This wallet is not an owner of the Safe.".into()); }
        // Kept here first: the next owner can go on even when the service is slow.
        let safe = t["safe"].as_str().unwrap_or("").to_lowercase();
        t["confirmations"] = json!([{ "owner": who, "signature": sig }]);
        if read(chain, &safe, &t).is_none() { return Err("BTB cannot check this transaction in full. Sign it in the Safe app.".into()); }
        record(chain, &t);
        keep(&OWNERS, format!("{chain}:{safe}"), i.owners);
        forget(chain, &safe);
        let r = crate::safe::req(&app.http, app.http.post(format!("{base}/multisig-transactions/{h}/confirmations/"))).json(&json!({ "signature": sig })).timeout(Duration::from_secs(20)).send().await;
        if let Err(e) = r.map_err(|e| e.to_string()).and_then(|r| if r.status().is_success() { Ok(()) } else { Err(r.status().to_string()) }) { tracing::warn!("the Safe service did not take a signature: {e}"); }
        Ok(())
    }.await;
    match done { Ok(()) => crate::safe::reply(StatusCode::OK, json!({ "ok": true })), Err(e) => crate::safe::reply(StatusCode::BAD_REQUEST, json!({ "error": e })) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0xa6a1f137d07be21a0bf4d15b11d295a09df04d22";
    const B: &str = "0x8b2411bf30df42b09e22448c1fbe657ee6c6d39c";
    const C: &str = "0xfed2ff614e0289d41937139730b49ee158d02299";
    fn of(nonce: u64) -> Info { Info { owners: vec![A.into(), C.into(), B.into()], threshold: 2, nonce } }

    #[test]
    fn whose_turn_it_is() {
        let s = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(turn(&of(5), 5, &s(&[]), Some(A)), "sign");
        assert_eq!(turn(&of(5), 5, &s(&[B]), Some(A)), "sign_and_execute");
        assert_eq!(turn(&of(5), 6, &s(&[B]), Some(A)), "sign", "another one runs first");
        assert_eq!(turn(&of(5), 5, &s(&[A]), Some(&A.to_uppercase().replace("0X", "0x"))), "wait_others");
        assert_eq!(turn(&of(5), 5, &s(&[A, B]), Some(ZERO)), "execute", "anyone may send it once enough signed");
        assert_eq!(turn(&of(5), 6, &s(&[A, B]), Some(A)), "wait_turn");
        assert_eq!(turn(&of(5), 5, &s(&[A]), Some(ZERO)), "not_owner");
        assert_eq!(turn(&of(5), 5, &s(&[A, ZERO]), Some(B)), "sign_and_execute", "a former owner does not count");
        assert_eq!((turn(&of(5), 4, &s(&[A]), Some(B)), turn(&of(5), 5, &s(&[]), None)), ("done", "connect"));
    }

    #[test]
    fn the_last_owner_sends_it_without_a_second_signature() {
        let t = Tx { to: C.into(), value: U256::from(7), data: vec![1, 2, 3, 4, 5], operation: 0, nonce: 5, signed: vec![(A.into(), vec![9; 65])], at: String::new() };
        let d = bytes(&exec_data(&t, &of(5), B));
        assert_eq!(d[..4], [0x6a, 0x76, 0x12, 0x02]);
        let w = |i: usize| U256::from_be_slice(&d[4 + i * 32..36 + i * 32]).to::<usize>();
        assert_eq!((w(1), w(2), w(10), w(9)), (7, 320, 5, 384));
        assert_eq!(w(12), 130, "two signatures");
        let sigs = &d[4 + 13 * 32..][..130];
        // In owner order: 0x8b.. sends it (v = 1), then the signature of 0xa6...
        assert_eq!((crate::safe::hex(&sigs[12..32]), sigs[64], sigs[65]), (B.to_string(), 1, 9));
        assert_eq!((d.len() - 4) % 32, 0);
    }

    #[tokio::test]
    async fn a_batch_reads_back_and_a_changed_one_is_refused() {
        let steps = [json!({ "to": A, "data": "0x01020304", "value": "3" }), json!({ "to": B, "data": "0x", "value": "0x5" })];
        let (to, value, data, operation) = crate::safe::bundle_with(crate::safe::MULTISEND_141, &steps);
        let hash = safe_tx_hash(8453, C, &to, value, &data, operation, 9);
        let mut v = json!({ "to": to, "value": "0", "data": crate::safe::hex(&data), "operation": 1, "nonce": "9", "safeTxHash": hash.to_string(), "safeTxGas": "0", "baseGas": 0, "gasPrice": "0", "gasToken": ZERO, "refundReceiver": null, "confirmations": [{ "owner": A, "signature": format!("0x{}", "11".repeat(65)) }] });
        let t = read(8453, C, &v).unwrap();
        assert!(t.signed.is_empty(), "a signature that is not that owner's does not count");
        assert_eq!(calls(&t).unwrap(), [(A.to_string(), "0x01020304".to_string(), 3), (B.to_string(), "0x".to_string(), 5)]);
        v["value"] = json!("1");
        assert!(read(8453, C, &v).is_none(), "the hash no longer fits");
        v["value"] = json!("0");
        v["gasPrice"] = json!("1");
        assert!(read(8453, C, &v).is_none());
        v["gasPrice"] = json!("0");
        v["to"] = json!(A);
        assert!(read(8453, C, &v).is_none(), "control only to the known batch contracts");
    }

    /// A real transaction of a Safe on Base, as the chain was one block before it ran: the first owner's signature and the
    /// second owner as the sender are enough, and a stranger as the sender is not. Nothing is sent.
    #[tokio::test]
    #[ignore]
    async fn live_last_owner_runs_a_real_one() {
        let http = reqwest::Client::new();
        let t: Value = serde_json::from_str(&std::fs::read_to_string(std::env::var("SAFE_TX").unwrap()).unwrap()).unwrap();
        let safe = t["safe"].as_str().unwrap().to_lowercase();
        let mut tx = read(8453, &safe, &t).expect("the hash fits");
        assert_eq!(tx.signed.len(), 2, "both real signatures are recognised");
        let second = tx.signed.pop().unwrap().0;
        let i = Info { owners: vec![A.into(), C.into(), B.into()], threshold: 2, nonce: tx.nonce };
        let block = format!("0x{:x}", t["blockNumber"].as_u64().unwrap() - 1);
        let ask = |from: String, data: String| { let (http, safe, block) = (http.clone(), safe.clone(), block.clone()); async move {
            http.post("https://mainnet.base.org").json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "from": from, "to": safe, "data": data }, block] })).send().await.unwrap().json::<Value>().await.unwrap()
        } };
        let good = ask(second.clone(), exec_data(&tx, &i, &second)).await;
        println!("{good}");
        assert!(good["result"].as_str().unwrap().ends_with('1'));
        let bad = ask(C.into(), exec_data(&tx, &i, &second)).await;
        println!("{bad}");
        assert!(bad["error"].is_object());
    }

    #[test]
    fn signatures_of_both_places_count_once() {
        let c = |o: &str| json!({ "owner": o, "signature": "0x" });
        let t = joined(&json!({ "nonce": 1, "confirmations": [c(A)] }), Some(&json!({ "confirmations": [c(&A.to_uppercase().replace("0X", "0x")), c(B)] })));
        assert_eq!(t["confirmations"].as_array().unwrap().len(), 2);
        assert!(line(8453, C, &of(5), &json!({ "safeTxHash": "0x1", "nonce": "4" })).is_none(), "its number has passed");
        assert_eq!(line(8453, C, &of(5), &json!({ "safeTxHash": "0x1", "nonce": "5" })).unwrap()["runsNext"], true);
    }

    #[test]
    fn names_in_plain_words() {
        assert_eq!((plain_words("claimRewards").as_str(), plain_words("").as_str()), ("Claim rewards", "Contract call"));
        assert_eq!(title(&json!({ "data": "0x01", "dataDecoded": { "method": "multiSend", "parameters": [{ "valueDecoded": [{ "dataDecoded": { "method": "approve" } }, { "dataDecoded": { "method": "swap" } }] }] } })), "Swap");
        assert_eq!((title(&json!({ "data": null })).as_str(), title(&json!({ "data": "0x0102" })).as_str()), ("Send", "Contract call"));
    }
}
