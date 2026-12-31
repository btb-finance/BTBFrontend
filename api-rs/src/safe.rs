//! Safe (multisig) wallets on the sign page: what the Safe is (owners, threshold, nonce), what already waits
//! in its queue, all steps of a link bundled into one Safe transaction (MultiSendCallOnly), the EIP-712 Safe
//! transaction an owner signs, proposing it to the Safe Transaction Service so it shows in every owner's queue, and
//! following it until it runs (queued, ready to execute, executed).
//!
//! Transaction Service: api.safe.global/tx-service/{network}/api/v1 (SAFE_API_KEY, when set, is sent as a bearer).

use alloy_primitives::{keccak256, Address, B256, U256};
use serde_json::{json, Value};
use std::time::Duration;

pub(crate) const MULTISEND_141: &str = "0x9641d764fc13c8B624c04430C7356C1C7C8102e2";
pub(crate) const MULTISEND_130: &str = "0x40A2aCCbd92BCA938b02010E17A5b8929b49130D";

/// Every chain of the Safe service.
pub(crate) const CHAINS: [i64; 9] = [8453, 1, 42161, 10, 137, 56, 43114, 59144, 130];

pub(crate) fn is_address(a: &str) -> bool {
    a.len() == 42 && a.starts_with("0x") && a[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The Safe Transaction Service's name for a chain.
pub fn network(chain: i64) -> Option<&'static str> {
    Some(match chain {
        1 => "eth",
        8453 => "base",
        42161 => "arb1",
        10 => "oeth",
        137 => "pol",
        56 => "bnb",
        43114 => "avax",
        59144 => "linea",
        130 => "unichain",
        _ => return None,
    })
}

pub fn app_link(chain: i64, safe: &str, safe_tx_hash: &str) -> Option<String> {
    let n = network(chain)?;
    Some(format!("https://app.safe.global/transactions/tx?safe={n}:{safe}&id=multisig_{safe}_{safe_tx_hash}"))
}

/// Opens a page inside the Safe app as a Safe App, in that Safe. Not Safe's "share" page: for an app outside Safe's own list
/// that one never reads the app's name or networks and only offers to make a new Safe.
pub fn open_in_safe(chain: i64, safe: &str, page_url: &str) -> Option<String> {
    let n = network(chain)?;
    let enc: String = page_url.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    Some(format!("https://app.safe.global/apps/open?safe={n}:{}&appUrl={enc}", checksum(safe)))
}

pub(crate) fn service(chain: i64) -> Option<String> {
    Some(format!("https://api.safe.global/tx-service/{}/api/v1", network(chain)?))
}

pub(crate) fn req(http: &reqwest::Client, r: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    let _ = http;
    match std::env::var("SAFE_API_KEY").ok().filter(|k| !k.trim().is_empty()) {
        Some(k) => r.bearer_auth(k.trim()),
        None => r,
    }
}

#[derive(Clone)]
pub struct Info {
    pub owners: Vec<String>,
    pub threshold: u64,
    pub nonce: u64,
}

/// The Safe at `addr`, or None when it is not one (no code, or no Safe functions).
pub async fn info(http: &reqwest::Client, chain: i64, addr: &str) -> Option<Info> {
    let code = crate::contracts::code_at(http, chain, addr).await.ok()?;
    if code.is_empty() {
        return None;
    }
    let sel = |s: &str| crate::launchpads::selector(s);
    let hex = |s: String| (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect::<Vec<u8>>();
    let calls: Vec<(String, Vec<u8>)> = ["getThreshold()", "getOwners()", "nonce()"].iter().map(|f| (addr.to_string(), hex(sel(f)))).collect();
    let r = crate::positions::mc(http, chain, &calls).await;
    let word = |b: &[u8], i: usize| b.get(i * 32..i * 32 + 32).map(U256::from_be_slice);
    let threshold = word(r[0].as_ref()?, 0)?.saturating_to::<u64>();
    let owners_raw = r[1].as_ref()?;
    let off = word(owners_raw, 0)?.saturating_to::<usize>() / 32;
    let n = word(owners_raw, off)?.saturating_to::<usize>().min(50);
    let owners: Vec<String> = (0..n).filter_map(|i| owners_raw.get((off + 1 + i) * 32 + 12..(off + 2 + i) * 32).map(|b| format!("0x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()))).collect();
    let nonce = word(r[2].as_ref()?, 0)?.saturating_to::<u64>();
    (threshold > 0 && !owners.is_empty()).then_some(Info { owners, threshold, nonce })
}

/// Whether a wallet is a Safe, remembered for ten minutes: asked before every transaction the site prepares.
pub async fn is_safe(http: &reqwest::Client, chain: i64, addr: &str) -> bool {
    type Known = std::collections::HashMap<(i64, String), (std::time::Instant, bool)>;
    static KNOWN: std::sync::LazyLock<std::sync::Mutex<Known>> = std::sync::LazyLock::new(Default::default);
    let key = (chain, addr.to_lowercase());
    if let Some((at, yes)) = KNOWN.lock().unwrap().get(&key)
        && at.elapsed().as_secs() < 600
    {
        return *yes;
    }
    let yes = info(http, chain, addr).await.is_some();
    let mut m = KNOWN.lock().unwrap();
    if m.len() > 5000 {
        m.clear();
    }
    m.insert(key, (std::time::Instant::now(), yes));
    yes
}

/// Transactions already waiting in the Safe's queue (not executed, at or after the current nonce).
pub async fn queued(http: &reqwest::Client, chain: i64, safe: &str, nonce: u64) -> Vec<Value> {
    let Some(base) = service(chain) else { return vec![] };
    let url = format!("{base}/safes/{}/multisig-transactions/?executed=false&nonce__gte={nonce}&limit=20", checksum(safe));
    let Ok(r) = req(http, http.get(url)).timeout(Duration::from_secs(10)).send().await else { return vec![] };
    let Ok(v) = r.json::<Value>().await else { return vec![] };
    v["results"].as_array().cloned().unwrap_or_default().iter().map(|t| json!({ "nonce": t["nonce"], "safeTxHash": t["safeTxHash"], "confirmations": t["confirmations"].as_array().map(|c| c.len()).unwrap_or(0), "required": t["confirmationsRequired"] })).collect()
}

pub fn checksum(a: &str) -> String {
    a.parse::<Address>().map(|x| x.to_checksum(None)).unwrap_or_else(|_| a.to_string())
}

pub(crate) fn hex_bytes(h: &str) -> Vec<u8> {
    let h = h.trim_start_matches("0x");
    (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect()
}
pub(crate) fn hex(b: &[u8]) -> String {
    format!("0x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}
fn parse_value(v: &Value) -> U256 {
    let s = v.as_str().unwrap_or("0");
    match s.strip_prefix("0x") {
        Some(h) if !h.is_empty() => U256::from_str_radix(h, 16).unwrap_or(U256::ZERO),
        Some(_) => U256::ZERO,
        None => s.parse().unwrap_or(U256::ZERO),
    }
}

/// One Safe transaction for all `steps` ({to, data, value}): the step itself, or a MultiSendCallOnly batch (a
/// delegatecall, operation 1) that runs them in order and all-or-nothing.
pub async fn bundle(http: &reqwest::Client, chain: i64, steps: &[Value]) -> (String, U256, Vec<u8>, u8) {
    let ms = if steps.len() == 1 || crate::contracts::code_at(http, chain, MULTISEND_141).await.map(|c| !c.is_empty()).unwrap_or(false) { MULTISEND_141 } else { MULTISEND_130 };
    bundle_with(ms, steps)
}

pub(crate) fn bundle_with(ms: &str, steps: &[Value]) -> (String, U256, Vec<u8>, u8) {
    if steps.len() == 1 {
        let s = &steps[0];
        return (s["to"].as_str().unwrap_or("").to_string(), parse_value(&s["value"]), hex_bytes(s["data"].as_str().unwrap_or("0x")), 0);
    }
    let mut packed = Vec::new();
    for s in steps {
        let data = hex_bytes(s["data"].as_str().unwrap_or("0x"));
        packed.push(0u8);
        packed.extend_from_slice(&hex_bytes(s["to"].as_str().unwrap_or("")));
        packed.extend_from_slice(&parse_value(&s["value"]).to_be_bytes::<32>());
        packed.extend_from_slice(&U256::from(data.len()).to_be_bytes::<32>());
        packed.extend_from_slice(&data);
    }
    let mut call = hex_bytes(&crate::launchpads::selector("multiSend(bytes)"));
    call.extend_from_slice(&U256::from(32).to_be_bytes::<32>());
    call.extend_from_slice(&U256::from(packed.len()).to_be_bytes::<32>());
    call.extend_from_slice(&packed);
    while call.len() % 32 != 4 {
        call.push(0);
    }
    (ms.to_string(), U256::ZERO, call, 1)
}

/// The EIP-712 domain of a Safe (1.3 and later).
pub fn domain(chain: i64, safe: &str) -> B256 {
    let mut d = keccak256("EIP712Domain(uint256 chainId,address verifyingContract)").to_vec();
    d.extend_from_slice(&U256::from(chain as u64).to_be_bytes::<32>());
    d.extend_from_slice(&[0u8; 12]);
    d.extend_from_slice(&hex_bytes(safe));
    keccak256(&d)
}

/// Where the owners of a Safe confirm a message.
pub fn messages_link(chain: i64, safe: &str) -> Option<String> {
    Some(format!("https://app.safe.global/transactions/messages?safe={}:{}", network(chain)?, checksum(safe)))
}

/// Puts an owner's signature on a message in the Safe's list, making the message when it is new.
pub async fn send_message(http: &reqwest::Client, chain: i64, safe: &str, hash: &str, text: &str, signature: &str) -> Result<(), String> {
    let base = service(chain).ok_or("the Safe service does not cover this chain")?;
    let post = async |url: String, body: Value| {
        let r = req(http, http.post(url)).json(&body).timeout(Duration::from_secs(15)).send().await.map_err(|e| e.without_url().to_string())?;
        if r.status().is_success() { return Ok(()); }
        Err(format!("{}: {}", r.status(), r.text().await.unwrap_or_default().chars().take(300).collect::<String>()))
    };
    let first: Result<(), String> = post(format!("{base}/safes/{}/messages/", checksum(safe)), json!({ "message": text, "signature": signature, "origin": "BTB Finance" })).await;
    match first {
        Ok(()) => Ok(()),
        Err(e) => post(format!("{base}/messages/{hash}/signatures/"), json!({ "signature": signature })).await.map_err(|e2| format!("{e}; {e2}")),
    }
}

/// The signatures owners gave a message so far. Nothing when the service does not answer.
pub async fn message_signatures(http: &reqwest::Client, chain: i64, hash: &str) -> Vec<String> {
    let Some(base) = service(chain) else { return vec![] };
    let Ok(r) = req(http, http.get(format!("{base}/messages/{hash}/"))).timeout(Duration::from_secs(10)).send().await else { return vec![] };
    let Ok(v) = r.json::<Value>().await else { return vec![] };
    v["confirmations"].as_array().into_iter().flatten().filter_map(|c| c["signature"].as_str().map(str::to_string)).collect()
}

/// The Safes a wallet is an owner of, as (chain, address), on the chains of the Safe service.
pub async fn owned(http: &reqwest::Client, owner: &str) -> Vec<(i64, String)> {
    futures::future::join_all(CHAINS.map(|c| async move {
        let Some(base) = service(c) else { return vec![] };
        let Ok(r) = req(http, http.get(format!("{base}/owners/{}/safes/", checksum(owner)))).timeout(Duration::from_secs(10)).send().await else { return vec![] };
        let Ok(v) = r.json::<Value>().await else { return vec![] };
        v["safes"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(|s| (c, s.to_string()))).take(50).collect()
    })).await.concat()
}

/// The EIP-712 hash of a Safe transaction (Safe 1.3 and later), with no refund fields.
pub fn safe_tx_hash(chain: i64, safe: &str, to: &str, value: U256, data: &[u8], operation: u8, nonce: u64) -> B256 {
    let w = |b: &[u8]| {
        let mut x = [0u8; 32];
        x[32 - b.len()..].copy_from_slice(b);
        x
    };
    let addr = |a: &str| w(&hex_bytes(a));
    let domain = domain(chain, safe);
    let tx_type = keccak256("SafeTx(address to,uint256 value,bytes data,uint8 operation,uint256 safeTxGas,uint256 baseGas,uint256 gasPrice,address gasToken,address refundReceiver,uint256 nonce)");
    let mut s = Vec::new();
    s.extend_from_slice(tx_type.as_slice());
    s.extend_from_slice(&addr(to));
    s.extend_from_slice(&value.to_be_bytes::<32>());
    s.extend_from_slice(keccak256(data).as_slice());
    s.extend_from_slice(&w(&[operation]));
    for _ in 0..3 {
        s.extend_from_slice(&[0u8; 32]);
    }
    s.extend_from_slice(&[0u8; 32]);
    s.extend_from_slice(&[0u8; 32]);
    s.extend_from_slice(&U256::from(nonce).to_be_bytes::<32>());
    let st = keccak256(&s);
    let mut m = vec![0x19, 0x01];
    m.extend_from_slice(domain.as_slice());
    m.extend_from_slice(st.as_slice());
    keccak256(&m)
}

/// What an owner signs (eth_signTypedData_v4) for this transaction.
pub fn typed_data(chain: i64, safe: &str, to: &str, value: U256, data: &[u8], operation: u8, nonce: u64) -> Value {
    json!({
        "types": {
            "EIP712Domain": [{ "name": "chainId", "type": "uint256" }, { "name": "verifyingContract", "type": "address" }],
            "SafeTx": [
                { "name": "to", "type": "address" }, { "name": "value", "type": "uint256" }, { "name": "data", "type": "bytes" },
                { "name": "operation", "type": "uint8" }, { "name": "safeTxGas", "type": "uint256" }, { "name": "baseGas", "type": "uint256" },
                { "name": "gasPrice", "type": "uint256" }, { "name": "gasToken", "type": "address" }, { "name": "refundReceiver", "type": "address" },
                { "name": "nonce", "type": "uint256" }
            ]
        },
        "primaryType": "SafeTx",
        "domain": { "chainId": chain, "verifyingContract": checksum(safe) },
        "message": {
            "to": checksum(to), "value": value.to_string(), "data": hex(data), "operation": operation, "safeTxGas": "0", "baseGas": "0", "gasPrice": "0",
            "gasToken": "0x0000000000000000000000000000000000000000", "refundReceiver": "0x0000000000000000000000000000000000000000", "nonce": nonce.to_string()
        }
    })
}

/// Checks the owner's signature, then proposes the transaction to the Safe Transaction Service. Ok(safeTxHash).
#[allow(clippy::too_many_arguments)]
pub async fn propose(http: &reqwest::Client, chain: i64, safe: &str, to: &str, value: U256, data: &[u8], operation: u8, nonce: u64, sender: &str, signature: &str, owners: &[String]) -> Result<String, String> {
    let hash = safe_tx_hash(chain, safe, to, value, data, operation, nonce);
    let sig: alloy_primitives::Signature = signature.trim().parse().map_err(|_| "not a valid signature".to_string())?;
    let signer = sig.recover_address_from_prehash(&hash).map_err(|_| "could not read the signature".to_string())?;
    if signer.to_string().to_lowercase() != sender.to_lowercase() {
        return Err("the signature is from another wallet".into());
    }
    if !owners.iter().any(|o| o.eq_ignore_ascii_case(sender)) {
        return Err("this wallet is not an owner of the Safe".into());
    }
    let base = service(chain).ok_or("the Safe Transaction Service does not cover this chain")?;
    let body = json!({
        "to": checksum(to), "value": value.to_string(), "data": hex(data), "operation": operation,
        "safeTxGas": "0", "baseGas": "0", "gasPrice": "0", "gasToken": "0x0000000000000000000000000000000000000000",
        "refundReceiver": "0x0000000000000000000000000000000000000000", "nonce": nonce, "contractTransactionHash": hash.to_string(),
        "sender": checksum(sender), "signature": signature.trim(), "origin": "BTB Finance",
    });
    let r = req(http, http.post(format!("{base}/safes/{}/multisig-transactions/", checksum(safe)))).json(&body).timeout(Duration::from_secs(20)).send().await.map_err(|e| e.without_url().to_string())?;
    let code = r.status();
    if !code.is_success() {
        let text = r.text().await.unwrap_or_default();
        return Err(format!("the Safe service refused it ({code}): {}", text.chars().take(300).collect::<String>()));
    }
    Ok(hash.to_string())
}

/// Where a Safe transaction stands: queued (k of n), ready to execute, executed (with its hash), or failed.
pub async fn status(http: &reqwest::Client, chain: i64, safe_tx_hash: &str) -> Value {
    let Some(base) = service(chain) else { return json!({ "status": "unknown", "note": "the Safe Transaction Service does not cover this chain" }) };
    let Ok(r) = req(http, http.get(format!("{base}/multisig-transactions/{safe_tx_hash}/"))).timeout(Duration::from_secs(10)).send().await else { return json!({ "status": "unknown" }) };
    if r.status().as_u16() == 404 {
        return json!({ "status": "queued", "note": "Not visible in the Safe queue yet (it can take a moment)." });
    }
    let Ok(t) = r.json::<Value>().await else { return json!({ "status": "unknown" }) };
    let have = t["confirmations"].as_array().map(|c| c.len()).unwrap_or(0);
    let need = t["confirmationsRequired"].as_u64().unwrap_or(0) as usize;
    let executed = t["isExecuted"] == true;
    let status = if executed { if t["isSuccessful"] == false { "failed" } else { "executed" } } else if need > 0 && have >= need { "ready_to_execute" } else { "queued" };
    let safe = t["safe"].as_str().unwrap_or("");
    json!({
        "status": status, "signatures": have, "required": need, "nonce": t["nonce"],
        "transactionHash": t["transactionHash"], "safeTxHash": safe_tx_hash,
        "link": app_link(chain, safe, safe_tx_hash),
        "note": match status {
            "queued" => format!("{have} of {need} owners signed; waiting for the others."),
            "ready_to_execute" => "Enough owners signed: any owner can execute it in the Safe app.".to_string(),
            "executed" => "Executed on chain.".to_string(),
            _ => "Executed but reverted on chain.".to_string(),
        },
    })
}

// ---- HTTP for the sign page ----

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

pub(crate) fn reply(code: StatusCode, v: Value) -> Response {
    (code, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// The link's steps still to send, as one Safe transaction, and the Safe it is for.
async fn prepared(app: &crate::App, token: &str) -> Result<(i64, String, Info, String, U256, Vec<u8>, u8, Vec<usize>), String> {
    let plan = match crate::signlink::open(token) {
        crate::signlink::Opened::Ok(p) => p,
        _ => return Err("not a valid sign link".into()),
    };
    let chain = plan["chainId"].as_i64().unwrap_or(0);
    let safe = plan["wallet"].as_str().unwrap_or("").to_string();
    let info = info(&app.http, chain, &safe).await.ok_or("this link's wallet is not a Safe")?;
    // What was signed already stays out, and so does what needs the number of a position opened here.
    let signed = |n: usize| plan["reports"].as_array().into_iter().flatten().any(|r| r["step"].as_u64() == Some(n as u64));
    let mut steps: Vec<(usize, Value)> = plan["steps"].as_array().cloned().unwrap_or_default().into_iter().enumerate().map(|(i, s)| (i + 1, s)).filter(|(n, _)| !signed(*n)).collect();
    if let Some(cut) = steps.iter().skip(1).position(|(_, s)| s["waits"] == true) { steps.truncate(cut + 1); }
    if steps.is_empty() { return Err("every step of this link was already sent".into()); }
    let (numbers, calls): (Vec<usize>, Vec<Value>) = steps.into_iter().unzip();
    let (to, value, data, op) = bundle(&app.http, chain, &calls).await;
    Ok((chain, safe, info, to, value, data, op, numbers))
}

/// GET /api/v1/safe/prepare/{token}: the Safe transaction an owner signs for this link (all steps in one).
pub async fn http_prepare(State(app): State<crate::App>, Path(token): Path<String>) -> Response {
    match prepared(&app, &token).await {
        Ok((chain, safe, info, to, value, data, op, numbers)) => {
            // The next free nonce: after anything already queued.
            let q = queued(&app.http, chain, &safe, info.nonce).await;
            let nonce = q.iter().filter_map(|t| t["nonce"].as_u64()).max().map(|n| n + 1).unwrap_or(info.nonce).max(info.nonce);
            reply(StatusCode::OK, json!({ "safe": safe, "chainId": chain, "nonce": nonce, "steps": numbers, "threshold": info.threshold, "owners": info.owners, "typedData": typed_data(chain, &safe, &to, value, &data, op, nonce), "safeTxHash": safe_tx_hash(chain, &safe, &to, value, &data, op, nonce).to_string() }))
        }
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

/// POST /api/v1/safe/propose {token, sender, signature, nonce}: proposes it to the Safe, so it shows in every owner's queue.
pub async fn http_propose(State(app): State<crate::App>, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let token = v["token"].as_str().unwrap_or("");
    let (chain, safe, info, to, value, data, op, _) = match prepared(&app, token).await {
        Ok(x) => x,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    let nonce = v["nonce"].as_u64().unwrap_or(info.nonce).max(info.nonce);
    match propose(&app.http, chain, &safe, &to, value, &data, op, nonce, v["sender"].as_str().unwrap_or(""), v["signature"].as_str().unwrap_or(""), &info.owners).await {
        Ok(h) => {
            let name = match crate::signlink::open(token) { crate::signlink::Opened::Ok(p) => p["title"].as_str().unwrap_or("").to_string(), _ => String::new() };
            crate::safequeue::proposed(chain, &safe, &to, value, &data, op, nonce, &h, v["sender"].as_str().unwrap_or(""), v["signature"].as_str().unwrap_or(""), &name);
            reply(StatusCode::OK, json!({ "ok": true, "safeTxHash": h, "link": app_link(chain, &safe, &h) })) }
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}
