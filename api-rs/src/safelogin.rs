//! Sign in for a Safe. The site has no way to connect as the Safe itself, so its owners prove it: an owner signs a Safe
//! message with their own wallet, and when the Safe needs more owners, the message goes to the Safe's own message list,
//! where the others confirm it. Only with as many owners as the Safe asks for is there a session.
//!
//! What keeps others out:
//! - A Safe message and its signatures are public in the Safe service. So the signed text carries only the hash of a
//!   secret the browser made; the session is given only to whoever sends that secret.
//! - A Safe can live at one address on several chains with other owners on each (an owner who was removed on one chain can
//!   set the old Safe up again on another). So those who sign must be enough on every chain the Safe is on, and every chain
//!   must answer.
//! - A sign in is used once, and is a day old at most.

use crate::safe::{self, Info};
use alloy_primitives::{eip191_hash_message, keccak256, Signature, B256};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Every chain the Safe service covers, and Robinhood Chain, where positions are managed too.
const CHAINS: [i64; 10] = [8453, 1, 42161, 10, 137, 56, 43114, 59144, 130, 4663];
const DAY: i64 = 86_400_000;

fn code_of(secret: &str) -> String {
    Sha256::digest(secret.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The text the owners sign. Built again from its parts when the signatures come in, so nothing in it can be swapped.
fn text(host: &str, safe: &str, code: &str, issued: i64) -> String {
    let at = chrono::DateTime::from_timestamp_millis(issued).map(|t| t.to_rfc3339()).unwrap_or_default();
    format!("{host} wants you to sign in to BTB Finance with your Safe:\n{}\n\nThis only proves you own this Safe. It is not a transaction and costs nothing.\n\nCode: {code}\nIssued At: {at}", safe.to_lowercase())
}

/// The hash the owners sign for a text (Safe 1.3 and later), the same the Safe app makes.
fn message_hash(chain: i64, safe: &str, text: &str) -> B256 {
    let mut s = keccak256("SafeMessage(bytes message)").to_vec();
    s.extend_from_slice(keccak256(eip191_hash_message(text.as_bytes())).as_slice());
    let mut m = vec![0x19, 0x01];
    m.extend_from_slice(safe::domain(chain, safe).as_slice());
    m.extend_from_slice(keccak256(&s).as_slice());
    keccak256(&m)
}

fn typed_data(chain: i64, safe: &str, text: &str) -> Value {
    json!({
        "types": {
            "EIP712Domain": [{ "name": "chainId", "type": "uint256" }, { "name": "verifyingContract", "type": "address" }],
            "SafeMessage": [{ "name": "message", "type": "bytes" }]
        },
        "primaryType": "SafeMessage",
        "domain": { "chainId": chain, "verifyingContract": safe::checksum(safe) },
        "message": { "message": eip191_hash_message(text.as_bytes()).to_string() }
    })
}

/// Which of `owners` made this signature over `hash`: signed as typed data, or with eth_sign (Safe marks that with v over 30).
fn signer(hash: &B256, signature: &str, owners: &[String]) -> Option<String> {
    let h = signature.trim().trim_start_matches("0x");
    if h.len() != 130 { return None; }
    let v = u8::from_str_radix(&h[128..], 16).ok()?;
    let who = if v > 30 {
        let s: Signature = format!("0x{}{:02x}", &h[..128], v - 4).parse().ok()?;
        s.recover_address_from_msg(hash.as_slice()).ok()?
    } else {
        signature.trim().parse::<Signature>().ok()?.recover_address_from_prehash(hash).ok()?
    }.to_string().to_lowercase();
    owners.iter().any(|o| o.eq_ignore_ascii_case(&who)).then_some(who)
}

fn owners_who_signed<'a>(hash: &B256, signatures: impl Iterator<Item = &'a str>, info: &Info) -> HashSet<String> {
    signatures.filter_map(|s| signer(hash, s, &info.owners)).collect()
}

fn owns(i: &Info, who: &str) -> bool { i.owners.iter().any(|o| o.eq_ignore_ascii_case(who)) }

/// The first chain where those who signed are not enough, with how many it has and wants.
fn short(signed: &HashSet<String>, on: &[(i64, Info)]) -> Option<(i64, u64, u64)> {
    on.iter().map(|(c, i)| (*c, signed.iter().filter(|w| owns(i, w)).count() as u64, i.threshold)).find(|(_, have, need)| have < need)
}

enum Found {
    No,
    /// Every chain it is on; the owners sign on the first.
    Yes(Vec<(i64, Info)>),
    Problem(String),
}

/// The Safe at an address, on every chain it is on.
async fn find(http: &reqwest::Client, addr: &str) -> Found {
    type Known = HashMap<String, (Instant, Vec<(i64, Info)>)>;
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);
    let key = addr.to_lowercase();
    // A minute: long enough for the steps of one sign in, short enough that a removed owner is out.
    if let Some((_, on)) = KNOWN.lock().unwrap().get(&key).filter(|x| x.0.elapsed() < Duration::from_mins(1)) { return Found::Yes(on.clone()); }
    let label = crate::portfolio::chain_label;
    let read = |c: i64| { let key = key.clone(); async move {
        let mut code = crate::contracts::code_at(http, c, &key).await;
        if code.is_err() { code = crate::contracts::code_at(http, c, &key).await; }
        match code {
            Err(_) => Err(format!("{} does not answer now. Try again in a minute.", label(c))),
            // Empty, or a normal wallet with a delegate (EIP-7702).
            Ok(b) if b.is_empty() || b.starts_with(&[0xef, 0x01, 0x00]) => Ok(None),
            Ok(_) => {
                let mut i = safe::info(http, c, &key).await;
                if i.is_none() { i = safe::info(http, c, &key).await; }
                Ok(Some((c, i)))
            }
        }
    } };
    let mut on: Vec<(i64, Info)> = vec![];
    let mut other = None;
    for r in futures::future::join_all(CHAINS.map(read)).await {
        match r {
            Err(e) => return Found::Problem(e),
            Ok(None) => {}
            Ok(Some((c, None))) => other = Some(c),
            Ok(Some((c, Some(i)))) => on.push((c, i)),
        }
    }
    let Some((chain, first)) = on.first() else { return Found::No };
    if let Some(c) = other { return Found::Problem(format!("The contract at this address on {} is not a working Safe, so sign in is off for your safety. Write to hello@btb.finance.", label(c))); }
    // All owners of the signing chain together must be enough everywhere.
    if let Some((c, ..)) = short(&first.owners.iter().map(|o| o.to_lowercase()).collect(), &on) {
        return Found::Problem(format!("This Safe has other owners on {} than on {}, so sign in is off for your safety. Write to hello@btb.finance.", label(c), label(*chain)));
    }
    let mut m = KNOWN.lock().unwrap();
    m.retain(|_, x| x.0.elapsed() < Duration::from_mins(1));
    m.insert(key, (Instant::now(), on.clone()));
    Found::Yes(on)
}

fn reply(code: StatusCode, v: Value) -> Response { crate::accounts::reply(code, v) }
fn err(code: StatusCode, msg: &str) -> Response { reply(code, json!({ "error": msg })) }
fn host(h: &HeaderMap) -> String { h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("btb.finance").to_string() }

/// `GET /api/v1/auth/safe?wallet=&code=`: is this address a Safe, and what does an owner sign? `code` is the SHA-256 of the
/// secret the browser keeps.
pub async fn http_message(State(app): State<crate::App>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let get = |k: &str| q.get(k).map(|s| s.trim()).unwrap_or("");
    let (w, code) = (get("wallet"), get("code"));
    if !crate::accounts::is_evm(w) { return err(StatusCode::BAD_REQUEST, "wallet must be a 0x address"); }
    if code.len() != 64 || !code.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) { return err(StatusCode::BAD_REQUEST, "code must be a SHA-256 in hex"); }
    match find(&app.http, w).await {
        Found::No => reply(StatusCode::OK, json!({ "safe": false })),
        Found::Problem(e) => err(StatusCode::CONFLICT, &e),
        Found::Yes(on) if on[0].1.threshold > 1 && safe::network(on[0].0).is_none() => err(StatusCode::CONFLICT, &format!("The Safe app does not collect signatures on {}. Write to hello@btb.finance and we help you.", crate::portfolio::chain_label(on[0].0))),
        Found::Yes(on) => {
            let (chain, i) = on[0].clone();
            let issued = chrono::Utc::now().timestamp_millis();
            let t = text(&host(&h), w, code, issued);
            reply(StatusCode::OK, json!({ "safe": true, "chainId": chain, "chainName": crate::portfolio::chain_label(chain), "owners": i.owners, "threshold": i.threshold, "issuedAt": issued, "typedData": typed_data(chain, w, &t) }))
        }
    }
}

/// `POST /api/v1/auth/safe {wallet, chainId, issuedAt, secret, signature?}`: the session, or how many owners are still missing.
/// Without a signature it only looks whether the others have confirmed by now.
pub async fn http_verify(State(app): State<crate::App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (w, secret, sig) = (v["wallet"].as_str().unwrap_or(""), v["secret"].as_str().unwrap_or(""), v["signature"].as_str().unwrap_or(""));
    let (asked, issued, now) = (v["chainId"].as_i64().unwrap_or(0), v["issuedAt"].as_i64().unwrap_or(0), chrono::Utc::now().timestamp_millis());
    if !crate::accounts::is_evm(w) || secret.len() < 32 || secret.len() > 200 { return err(StatusCode::BAD_REQUEST, "wallet and secret are needed"); }
    if issued > now + 60_000 || now - issued > DAY { return err(StatusCode::GONE, "This sign in is too old. Start again."); }
    let on = match find(&app.http, w).await {
        Found::Yes(on) if on[0].0 == asked => on,
        Found::Problem(e) => return err(StatusCode::CONFLICT, &e),
        _ => return err(StatusCode::BAD_REQUEST, "This address is not a Safe there."),
    };
    let (chain, info) = on[0].clone();
    let t = text(&host(&h), w, &code_of(secret), issued);
    let hash = message_hash(chain, w, &t);
    let own = if sig.is_empty() { None } else {
        if signer(&hash, sig, &info.owners).is_none() { return err(StatusCode::UNAUTHORIZED, "This wallet is not an owner of the Safe."); }
        Some(sig.to_string())
    };
    let mut signed = owners_who_signed(&hash, own.iter().map(String::as_str), &info);
    // One owner is enough here and everywhere: nothing goes to the Safe service.
    if short(&signed, &on).is_some() && safe::network(chain).is_some() {
        if let Some(s) = &own && let Err(e) = safe::send_message(&app.http, chain, w, &hash.to_string(), &t, s).await {
            tracing::warn!("safe message: {e}");
            return err(StatusCode::BAD_GATEWAY, "The Safe service did not take the message. Try again.");
        }
        let listed = safe::message_signatures(&app.http, chain, &hash.to_string()).await;
        signed = owners_who_signed(&hash, listed.iter().map(String::as_str).chain(own.iter().map(String::as_str)), &info);
    }
    if let Some((c, have, need)) = short(&signed, &on) {
        return reply(StatusCode::ACCEPTED, json!({ "waiting": true, "signed": have, "needed": need, "chainName": crate::portfolio::chain_label(c), "link": safe::messages_link(chain, w) }));
    }
    static USED: LazyLock<Mutex<HashMap<B256, i64>>> = LazyLock::new(Default::default);
    {
        let mut u = USED.lock().unwrap();
        u.retain(|_, at| now - *at < 2 * DAY);
        if u.insert(hash, now).is_some() { return err(StatusCode::GONE, "This sign in was already used. Start again."); }
    }
    crate::accounts::signed_in(&h, w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::Address;
    use k256::ecdsa::SigningKey;

    fn wallet(n: u8) -> (SigningKey, String) {
        let k = SigningKey::from_slice(&[n; 32]).unwrap();
        let p = k.verifying_key().to_encoded_point(false);
        (k, Address::from_slice(&keccak256(&p.as_bytes()[1..])[12..]).to_string())
    }
    fn sign(k: &SigningKey, hash: &[u8], add: u8) -> String {
        let (s, r) = k.sign_prehash_recoverable(hash).unwrap();
        format!("0x{}{:02x}", s.to_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>(), 27 + r.to_byte() + add)
    }

    const SAFE: &str = "0x1111111111111111111111111111111111111111";

    #[test]
    fn only_as_many_owners_as_the_safe_asks_for() {
        let ((a, wa), (b, wb), (c, _)) = (wallet(1), wallet(2), wallet(3));
        let info = Info { owners: vec![wa.to_lowercase(), wb], threshold: 2, nonce: 0 };
        let t = text("btb.finance", SAFE, &code_of("s"), 1_800_000_000_000);
        let hash = message_hash(8453, SAFE, &t);
        let (sa, sb, sc) = (sign(&a, hash.as_slice(), 0), sign(&b, eip191_hash_message(hash).as_slice(), 4), sign(&c, hash.as_slice(), 0));
        let n = |l: &[&String]| owners_who_signed(&hash, l.iter().map(|s| s.as_str()), &info).len();
        // The same owner twice counts once, a stranger never, eth_sign counts.
        assert_eq!([n(&[&sa]), n(&[&sa, &sa]), n(&[&sa, &sc]), n(&[&sa, &sb]), n(&[&"0x00".to_string()])], [1, 1, 1, 2, 0]);
        // Another chain, another Safe, another secret or another site: nobody signed that.
        for other in [message_hash(1, SAFE, &t), message_hash(8453, &wa, &t), message_hash(8453, SAFE, &text("btb.finance", SAFE, &code_of("x"), 1_800_000_000_000)), message_hash(8453, SAFE, &text("evil.com", SAFE, &code_of("s"), 1_800_000_000_000))] {
            assert_eq!(owners_who_signed(&other, [sa.as_str(), sb.as_str()].into_iter(), &info).len(), 0);
        }
    }

    /// A real message of a public Safe on Ethereum, as the Safe service lists it.
    #[test]
    fn same_hash_and_owners_as_the_safe_service() {
        let safe = "0xBbA4C8eB57DF16c4CfAbe4e9A3Ab697A3e0C65D8";
        let hash = message_hash(1, safe, "Sign to verify your wallet 0xbba4c8eb57df16c4cfabe4e9a3ab697a3e0c65d8 (b184737dec7f4beeafe40b7517a41b48) and accept the Summer.fi Terms of Service.");
        assert_eq!(hash.to_string(), "0x830fe486cd78930670678a134c1515252ae371f32eb920ccc0b85285773abc0c");
        let info = Info { owners: vec!["0xcaf8b913eE43924fFB485F9366f988D04A0e129A".into(), "0x8fdfff20257E4b6d1e307Df8597F81ec53d82657".into()], threshold: 2, nonce: 0 };
        assert_eq!(owners_who_signed(&hash, ["0x213c042f4cecb5e7131ea45befda22ca49d1b658c5d2477bc669878acf535d4746e79c0aa9cc9a7d64d61fd0732df8625788e53d04a3729a62161ed064457f9d1c", "0x26e5a2866f50610466ecb4414bd72c6a1c3cb933f7c173097606c24ad2ea6af24e4655ecdfe1cad5c790b61c3c239f14c26150bdbd169bace6f98f56eec46dff1b"].into_iter(), &info).len(), 2);
    }

    /// The BTB Safe is 2 of 3 on Base and 1 of 1 on Robinhood Chain: whoever signs in must control both.
    #[test]
    fn signers_must_be_enough_on_every_chain() {
        let i = |o: &[&str], t| Info { owners: o.iter().map(|x| x.to_string()).collect(), threshold: t, nonce: 7 };
        let on = [(8453, i(&["0xA", "0xB", "0xC"], 2)), (4663, i(&["0xa"], 1))];
        let who = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<HashSet<_>>();
        assert_eq!(short(&who(&["0xa", "0xb"]), &on), None);
        assert_eq!(short(&who(&["0xb", "0xc"]), &on), Some((4663, 0, 1)));
        assert_eq!(short(&who(&["0xa"]), &on), Some((8453, 1, 2)));
        // An old owner who runs the Safe alone on another chain gets nothing.
        assert_eq!(short(&who(&["0xd"]), &[(1, i(&["0xa"], 1)), (10, i(&["0xd"], 1))]), Some((1, 0, 1)));
    }
}
