//! Fresh Pyth prices inside a Sui transaction. A lending contract refuses a withdrawal or a loan when the prices of the
//! coins in it are older than a minute, so the transaction brings signed prices along and the contract checks the
//! signatures itself: where the signed message was fetched does not have to be trusted.
//!
//! The objects are those of Pyth's "Core Compatible" contract (docs.pyth.network, contract addresses, Sui). Its packages
//! are read from the state objects, which only Pyth and Wormhole can upgrade.

use crate::sui::bcs::{addr, Arg, Ptb, Type};
use crate::sui::{fields, no_coin, object, objects, Obj, Purse, CLOCK, SUI};
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const STATE: &str = "0x03719fae774ddab3cfcaa53bbc046f0cbe21410019b6280811bf3f9f4b05839d";
const WORMHOLE: &str = "0xdbca52b9fb4f712e25f61f974586d93ac541bcf8389564f0323bb07215168b5c";
/// The table from a price's feed id to its object on Sui, kept under the state.
const TABLE: &str = "0x34188088689963c36b11a2309c8dc871afd806194b06466999d6cc6a2b34afec";
/// Two projects that hand out Pyth's signed messages free of charge. Pyth's own service asks for a key since August 2026.
const NAVI: &str = "https://open-api.naviprotocol.io/api/pyth-hermes-proxy/v2/updates/price/latest";
const CETUS: &str = "https://api-sui.cetus.zone/v1/pyth/price-update-data";
/// The largest value Sui takes as one input of a transaction.
const MOST_BYTES: usize = 16_000;

fn b64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

/// A feed id as 64 small digits without 0x, from base64 (as objects show it) or hex.
pub fn feed(v: &Value) -> Option<String> {
    let s = v["bytes"].as_str().or(v.as_str())?;
    let h = s.strip_prefix("0x").unwrap_or(s);
    if h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Some(h.to_lowercase());
    }
    let b = b64(s).filter(|b| b.len() == 32)?;
    Some(crate::sui::bcs::hex(&b)[2..].to_string())
}

/// The Wormhole message inside Pyth's update: magic "PNAU", version 1.x, some spare bytes, kind 0, then its length.
fn vaa(msg: &[u8]) -> Option<&[u8]> {
    if msg.get(..5)? != b"PNAU\x01" {
        return None;
    }
    let at = 7 + *msg.get(6)? as usize;
    if *msg.get(at)? != 0 {
        return None;
    }
    let n = u16::from_be_bytes(msg.get(at + 1..at + 3)?.try_into().ok()?) as usize;
    msg.get(at + 3..at + 3 + n).filter(|v| !v.is_empty())
}

/// Pyth's signed message with these feeds in it.
async fn signed(http: &reqwest::Client, feeds: &[String]) -> Result<Vec<u8>, String> {
    let wait = Duration::from_secs(6);
    let one = async {
        let q = feeds.iter().map(|f| format!("ids[]={f}")).collect::<Vec<_>>().join("&");
        let v: Value = http.get(format!("{NAVI}?{q}&encoding=base64")).timeout(wait).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
        Some(v["binary"]["data"].clone())
    };
    let two = async {
        let v: Value = http.post(CETUS).json(&json!({ "price_seeds": feeds, "max_age_seconds": 30 })).timeout(wait).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
        Some(v["data"]["price_update_data"].clone()).filter(|x| !x.is_null()).or_else(|| Some(v["price_update_data"].clone()))
    };
    // One message for all of them, or it is not used: a transaction takes one.
    let pick = |v: Option<Value>| -> Option<Vec<u8>> {
        let v = v?;
        let l = v.as_array()?;
        let m = b64(l.first()?.as_str()?).filter(|_| l.len() == 1)?;
        (m.len() <= MOST_BYTES && vaa(&m).is_some()).then_some(m)
    };
    if let Some(m) = pick(one.await) {
        return Ok(m);
    }
    pick(two.await).ok_or_else(|| "Fresh prices for this could not be read right now, and the contract refuses old ones. Try again in a minute.".into())
}

/// Feed id to the object that holds its price. New feeds are rare: read once a day, and again when one is missing.
async fn holders(http: &reqwest::Client, feeds: &[String]) -> Result<HashMap<String, String>, String> {
    static KNOWN: Mutex<Option<(Instant, HashMap<String, String>)>> = Mutex::new(None);
    let from = |m: &HashMap<String, String>| feeds.iter().map(|f| m.get(f).map(|o| (f.clone(), o.clone()))).collect::<Option<HashMap<_, _>>>();
    if let Some((at, m)) = KNOWN.lock().unwrap().as_ref() && at.elapsed() < Duration::from_hours(24) && let Some(x) = from(m) {
        return Ok(x);
    }
    let all: HashMap<String, String> = fields(http, TABLE, 2_000).await?.iter().filter_map(|o| Some((feed(&o.json["name"])?, o.json["value"].as_str()?.to_string()))).collect();
    let x = from(&all);
    *KNOWN.lock().unwrap() = Some((Instant::now(), all));
    x.ok_or_else(|| "Pyth has no price on Sui for one of these coins.".into())
}

fn package(state: &Obj) -> Result<[u8; 32], String> {
    state.json["upgrade_cap"]["package"].as_str().and_then(addr).ok_or_else(|| "Pyth's contract could not be read.".into())
}

/// Puts fresh prices of these feeds at the start of a transaction. Gives the price object of each, for the calls after it.
pub async fn refresh(http: &reqwest::Client, t: &mut Ptb, sui: &Purse, feeds: &[String]) -> Result<HashMap<String, Arg>, String> {
    let mut feeds = feeds.to_vec();
    feeds.sort();
    feeds.dedup();
    if feeds.is_empty() {
        return Ok(HashMap::new());
    }
    let (msg, held, state, worm) = futures::join!(signed(http, &feeds), holders(http, &feeds), object(http, STATE), object(http, WORMHOLE));
    let (msg, held, state, worm) = (msg?, held?, state?, worm?);
    let (pyth, wormhole) = (package(&state)?, package(&worm)?);
    let ids: Vec<String> = held.values().cloned().collect();
    let objs = objects(http, &ids).await?;
    let fee: u64 = state.json["base_update_fee"].as_str().and_then(|s| s.parse().ok()).ok_or("Pyth's fee could not be read.")?;
    // It is 0 today. More than a cent or so would be a surprise nobody agreed to.
    if fee.saturating_mul(feeds.len() as u64) > 20_000_000 {
        return Err("Pyth asks an unusual fee for prices right now, so this was not built.".into());
    }
    let clock = t.shared(addr(CLOCK).unwrap_or_default(), 1, false);
    let (state, worm) = (state.input(t, false)?, worm.input(t, false)?);
    let proof = t.pure(bytes(vaa(&msg).unwrap_or_default()));
    let proof = t.call(&wormhole, "vaa", "parse_and_verify", vec![], vec![worm, proof, clock]);
    let all = t.pure(bytes(&msg));
    let mut hot = t.call(&pyth, "pyth", "create_authenticated_price_infos_using_accumulator", vec![], vec![state, all, proof, clock]);
    let mut out = HashMap::new();
    let coin = Type::parse(SUI).ok_or("not a coin type")?;
    for f in &feeds {
        let o = objs.get(&held[f]).ok_or("A price object is missing on Sui.")?.input(t, true)?;
        let pay = if fee == 0 { no_coin(t, &coin) } else { sui.take(t, fee)? };
        hot = t.call(&pyth, "pyth", "update_single_price_feed", vec![], vec![state, hot, o, pay, clock]);
        out.insert(f.clone(), o);
    }
    let info = Type::Struct { package: first(objs.values().next())?, module: "price_info".into(), name: "PriceInfo".into(), of: vec![] };
    t.call(&pyth, "hot_potato_vector", "destroy", vec![info], vec![hot]);
    Ok(out)
}

/// The package a type was first published in, which names it for ever.
fn first(o: Option<&Obj>) -> Result<[u8; 32], String> {
    o.and_then(|o| addr(o.kind.split("::").next()?)).ok_or_else(|| "Pyth's contract could not be read.".into())
}

/// A vector<u8> input: its length first.
fn bytes(b: &[u8]) -> Vec<u8> {
    let mut w = crate::sui::bcs::Bcs::default();
    w.vec(b);
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_id_in_both_spellings() {
        let hex = "23d7315113f5b1d3ba7a83604c44b94d79f4fd69af77f804fc7f920a6dc65744";
        assert_eq!(feed(&json!({ "bytes": "I9cxURP1sdO6eoNgTES5TXn0/Wmvd/gE/H+SCm3GV0Q=" })).as_deref(), Some(hex));
        assert_eq!(feed(&json!(format!("0x{}", hex.to_uppercase()))).as_deref(), Some(hex));
        for bad in [json!(null), json!(""), json!("0x23"), json!({ "bytes": "I9cx" }), json!(5)] {
            assert_eq!(feed(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_message_inside_an_update() {
        let mut m = b"PNAU\x01\x00\x02zz\x00\x00\x03abc rest".to_vec();
        assert_eq!(vaa(&m), Some(&b"abc"[..]));
        assert_eq!(vaa(&m[..13]), None); // cut short
        m[9] = 1; // another kind of message
        assert_eq!(vaa(&m), None);
        assert_eq!((vaa(b""), vaa(b"PNAU"), vaa(b"XXXX\x01\x00\x00\x00\x00\x01a")), (None, None, None));
    }
}
