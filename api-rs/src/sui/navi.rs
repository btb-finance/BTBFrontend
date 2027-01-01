//! NAVI's main market. Rates, limits and balances are in one shared Storage object: a table of reserves on chain, and a
//! wallet's balances read by asking the contract itself (one dry call for all of them, nothing is signed).
//!
//! NAVI's own open API says which object holds each coin, which price feed belongs to it, which coins are being closed,
//! and the rewards on top. Every object it names is checked on chain by its type before use. Argument orders are from
//! the contract on chain (its package's own description, read 2026-12-29) and NAVI's published SDK.
//!
//! NAVI counts every balance with 9 decimals, whatever the coin has.

use crate::sui::bcs::{addr, Arg, Ptb, Type};
use crate::sui::lend::{apy, Account, Action, Do, Job, Market};
use crate::sui::{coin_type, coins, fields, from_balance, object, objects, package, pyth, view, Obj, CLOCK};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FIRST: &str = "0xd899cf7d2b5db716bd2cf55599fb0d5ee38a3061e7b6bb6eebf73fa5bc4c81ca";
const ORACLE_FIRST: &str = "0xca441b44943c16be0e6e23c5a955bb971537ea3289ae8016fbf33fffe1fd210f";
const STORAGE: &str = "0xbb4e2f4b6205c2e2a2db47aeb4f830796ec7c005f88537ee775986639bc442fe";
const INCENTIVE_2: &str = "0xf87a8acb8b81d14307894d12595541a73f19933f88e1326d5be349c7a6f7559c";
const INCENTIVE_3: &str = "0x62982dad27fb10bb314b3384d5de8d2ac2d72ab2dbeae5d801dbdb9efa816c80";
const PRICES: &str = "0x1568865ed9a0b5ec414220e8f79b3d04c77acc82358f6e5ae4635687392ffbef";
const PRICE_CONFIG: &str = "0x1afe1cb83634f581606cc73c4487ddd8cc39a944b951283af23f7d69d5589478";
/// Two older price sources the update call still wants to be shown.
const SUPRA: &str = "0xaa0315f0748c1f24ddb2b45f7939cff40f7a8104af5ccbc4a1d32f870c0b4105";
const SWITCHBOARD: &str = "0x1fa7566f40f93cdbafd5a029a231e06664219444debb59beec2fe3f19ca08b7e";
const SYSTEM: &str = "0x5";
const API: &str = "https://open-api.naviprotocol.io/api/navi";
const DECIMALS: i32 = 9;
const RAY: f64 = 1e27;
const YEAR_MS: f64 = 31_536_000_000.0;

fn n(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
}

/// What NAVI's API adds to the chain: for each reserve its pool object, whether it is open, and its rewards.
#[derive(Clone, Default)]
struct Extra {
    pools: HashMap<u64, (String, bool, f64, f64)>,
    /// Reserve to its price feeds: (id in NAVI's price config, Pyth feed). Two when the price is a product of two.
    feeds: HashMap<u64, Vec<(String, String)>>,
}

fn extra(pools: &Value, config: &Value) -> Option<Extra> {
    let mut e = Extra::default();
    let mut by_oracle: HashMap<u64, Vec<(String, String)>> = HashMap::new();
    for f in config["data"]["oracle"]["feeds"].as_array()? {
        let (Some(o), Some(id), Some(p)) = (f["oracleId"].as_u64(), f["feedId"].as_str().filter(|x| addr(x).is_some()), pyth::feed(&f["pythPriceFeedId"])) else { continue };
        by_oracle.entry(o).or_default().push((id.to_string(), p));
    }
    for p in pools["data"].as_array()? {
        let (Some(id), Some(pool)) = (p["id"].as_u64(), p["contract"]["pool"].as_str().filter(|x| addr(x).is_some())) else { continue };
        let reward = |k: &str| n(&p[k]["boostedApr"]).clamp(0.0, 1_000.0);
        e.pools.insert(id, (pool.to_string(), p["status"] == "active" && p["isDeprecated"] != true, reward("supplyIncentiveApyInfo"), reward("borrowIncentiveApyInfo")));
        if let Some(f) = p["oracleId"].as_u64().and_then(|o| by_oracle.get(&o)) {
            e.feeds.insert(id, f.clone());
        }
    }
    (!e.pools.is_empty()).then_some(e)
}

/// NAVI's API, read again every five minutes. When it is down the last good answer stays: which pool belongs to a coin
/// does not change, and the chain decides everything else.
async fn extras(http: &reqwest::Client) -> Result<Arc<Extra>, String> {
    static LAST: Mutex<Option<(Instant, Arc<Extra>)>> = Mutex::new(None);
    let kept = LAST.lock().unwrap().clone();
    if let Some((at, e)) = &kept && at.elapsed() < Duration::from_mins(5) {
        return Ok(e.clone());
    }
    let get = |u: String| async move { http.get(u).timeout(Duration::from_secs(12)).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok() };
    let (pools, config) = futures::join!(get(format!("{API}/pools?env=prod&market=main")), get(format!("{API}/config?env=prod&sdk=1.4.0&market=main")));
    match pools.zip(config).and_then(|(p, c)| extra(&p, &c)) {
        Some(e) => {
            let e = Arc::new(e);
            *LAST.lock().unwrap() = Some((Instant::now(), e.clone()));
            Ok(e)
        }
        None => kept.map(|k| k.1).ok_or_else(|| "NAVI's list of markets did not answer. Try again in a minute.".into()),
    }
}

/// One reserve as the chain has it. Interest since its last change is added, as the contract does on the next touch.
fn reserve(v: &Value, now: f64, e: &Extra) -> Option<Market> {
    let id = v["id"].as_u64().or_else(|| v["id"].as_str()?.parse().ok())?;
    let kind = coin_type(&format!("0x{}", v["coin_type"].as_str()?.trim_start_matches("0x")))?;
    let ray = |k: &str| n(&v[k]) / RAY;
    let (earn, pay) = (ray("current_supply_rate"), ray("current_borrow_rate"));
    let years = ((now - n(&v["last_update_timestamp"])) / YEAR_MS).clamp(0.0, 1.0);
    let (si, bi) = (ray("current_supply_index") * (1.0 + earn * years), ray("current_borrow_index") * (pay * years).exp());
    let whole = |x: &Value| n(&x["total_supply"]) / 10f64.powi(DECIMALS);
    let (supplied, lent) = (whole(&v["supply_balance"]) * si, whole(&v["borrow_balance"]) * bi);
    let (cap, share) = (n(&v["supply_cap_ceiling"]) / RAY / 10f64.powi(DECIMALS), ray("borrow_cap_ceiling"));
    let (pool, open, sr, br) = e.pools.get(&id)?.clone();
    if !(si >= 1.0 && bi >= 1.0) {
        return None;
    }
    let ltv = ray("ltv");
    Some(Market {
        index: id, coin: crate::sui::Coin { kind, symbol: String::new(), name: String::new(), decimals: 0, icon: None }, price: None, own: None,
        supply_apy: apy(earn), supply_reward: sr, borrow_apy: apy(pay), borrow_reward: br, supplied, borrowed: lent,
        available: (supplied * share.min(1.0) - lent).max(0.0), room: (cap - supplied).max(0.0), ltv, liq: ray_of(&v["liquidation_factors"]["threshold"]), weight: 1.0,
        open: open && cap > 0.0, lends: open && share > 0.0, feeds: e.feeds.get(&id).map(|f| f.iter().map(|x| x.1.clone()).collect()).unwrap_or_default(),
        share: 1.0, pool: Some(pool), indexes: (si, bi),
    })
}
fn ray_of(v: &Value) -> f64 {
    n(v) / RAY
}

/// NAVI's own price table: oracle id to dollars. Empty when it cannot be read.
async fn own_prices(http: &reqwest::Client, now: f64) -> HashMap<u64, f64> {
    let Ok(o) = object(http, PRICES).await else { return HashMap::new() };
    let Some(table) = o.json["price_oracles"]["id"].as_str() else { return HashMap::new() };
    let rows = fields(http, table, 200).await.unwrap_or_default();
    rows.iter().filter_map(|f| {
        let v = &f.json["value"];
        let id = f.json["name"].as_u64().or_else(|| f.json["name"].as_str()?.parse().ok())?;
        Some((id, crate::sui::lend::fresh(n(&v["value"]) / 10f64.powi(n(&v["decimal"]) as i32), n(&v["timestamp"]) / 1000.0, now / 1000.0)?))
    }).collect()
}

pub async fn markets(http: &reqwest::Client) -> Result<Vec<Market>, String> {
    let (s, e) = futures::join!(object(http, STORAGE), extras(http));
    let (s, e) = (s?, e?);
    let table = s.json["reserves"]["id"].as_str().filter(|_| s.kind == format!("{FIRST}::storage::Storage")).ok_or("NAVI's market could not be read.")?;
    let now = chrono::Utc::now().timestamp_millis() as f64;
    let (rows, px) = futures::join!(fields(http, table, 200), own_prices(http, now));
    let mut all: Vec<Market> = rows?
        .iter()
        .filter_map(|f| {
            let mut m = reserve(&f.json["value"], now, &e)?;
            m.own = px.get(&(n(&f.json["value"]["oracle_id"]) as u64)).copied();
            Some(m)
        })
        .collect();
    let names = coins(http, &all.iter().map(|m| m.coin.kind.clone()).collect::<Vec<_>>()).await;
    all.retain_mut(|m| names.get(&m.coin.kind).map(|c| m.coin = c.clone()).is_some());
    all.sort_by_key(|m| m.index);
    if all.is_empty() { Err("NAVI's market could not be read.".into()) } else { Ok(all) }
}

/// A balance with 9 decimals in the coin's own units.
fn own(units: f64, dec: u32) -> f64 {
    units * 10f64.powi(dec as i32 - DECIMALS)
}

fn u256(b: &[u8]) -> f64 {
    b.iter().rev().fold(0.0, |s, x| s * 256.0 + *x as f64)
}

pub async fn account(http: &reqwest::Client, wallet: &str, m: &[Market]) -> Result<Account, String> {
    let (pkg, s) = futures::join!(package(http, FIRST), object(http, STORAGE));
    let (pkg, s) = (pkg?, s?);
    let mut t = Ptb::default();
    let storage = s.input(&mut t, true)?;
    let who = t.address(&addr(wallet).ok_or("not a Sui wallet")?);
    for x in m {
        let i = t.u8(x.index as u8);
        t.call(&pkg, "storage", "get_user_balance", vec![], vec![storage, i, who]);
    }
    let out = view(http, &t).await?;
    let mut a = Account::default();
    for (x, o) in m.iter().zip(&out) {
        let [supply, borrow] = &o[..] else { return Err("NAVI's answer about this wallet could not be read.".into()) };
        let (s, b) = (own(u256(supply) * x.indexes.0, x.coin.decimals) as u64, own(u256(borrow) * x.indexes.1, x.coin.decimals).ceil() as u64);
        if s > 0 {
            a.deposits.push((x.index, s));
        }
        if b > 0 {
            a.debts.push((x.index, b));
        }
    }
    Ok(a)
}

pub async fn add(j: &Job<'_>, t: &mut Ptb, steps: &[Do<'_>]) -> Result<(), String> {
    let extra = extras(j.http).await?;
    let mut ids: Vec<String> = [STORAGE, INCENTIVE_2, INCENTIVE_3, PRICES, PRICE_CONFIG, SUPRA, SWITCHBOARD].map(String::from).to_vec();
    ids.extend(steps.iter().filter_map(|d| d.market.pool.clone()));
    let (pkg, oracle_pkg, objs) = futures::join!(package(j.http, FIRST), package(j.http, ORACLE_FIRST), objects(j.http, &ids));
    let (pkg, oracle_pkg, objs) = (pkg?, oracle_pkg?, objs?);
    let get = |id: &str| -> Result<&Obj, String> { objs.get(id).ok_or_else(|| "One of NAVI's objects is missing on Sui.".to_string()) };
    // Every withdrawal and loan looks at the prices of the coin and of everything else in the account.
    if steps.iter().any(|d| matches!(d.action, Action::Borrow | Action::Withdraw)) {
        let mut touched: Vec<u64> = j.account.deposits.iter().chain(&j.account.debts).map(|d| d.0).chain(steps.iter().map(|d| d.market.index)).collect();
        touched.sort();
        touched.dedup();
        let feeds: Vec<(String, String)> = touched.iter().map(|i| extra.feeds.get(i).cloned().ok_or("NAVI has no price source for a coin in this account.")).collect::<Result<Vec<_>, _>>()?.concat();
        let held = pyth::refresh(j.http, t, j.sui, &feeds.iter().map(|f| f.1.clone()).collect::<Vec<_>>()).await?;
        let clock = t.shared(addr(CLOCK).unwrap_or_default(), 1, false);
        let (config, prices, supra, board) = (get(PRICE_CONFIG)?.input(t, true)?, get(PRICES)?.input(t, true)?, get(SUPRA)?.input(t, false)?, get(SWITCHBOARD)?.input(t, false)?);
        for (id, feed) in &feeds {
            let id = t.address(&addr(id).ok_or("a wrong feed id")?);
            t.call(&oracle_pkg, "oracle_pro", "update_single_price_v3", vec![], vec![clock, config, prices, supra, held[feed], board, id]);
        }
    }
    let clock = t.shared(addr(CLOCK).unwrap_or_default(), 1, false);
    let (storage, two, three) = (get(STORAGE)?.input(t, true)?, get(INCENTIVE_2)?.input(t, true)?, get(INCENTIVE_3)?.input(t, true)?);
    for d in steps {
        let kind = Type::parse(&d.market.coin.kind).ok_or("not a coin type")?;
        let pool = get(d.market.pool.as_deref().unwrap_or(""))?;
        // The pool must be NAVI's own, for this very coin.
        let want = Type::Struct { package: addr(FIRST).ok_or("a wrong id")?, module: "pool".into(), name: "Pool".into(), of: vec![kind.clone()] };
        if Type::parse(&pool.kind).as_ref() != Some(&want) {
            return Err(format!("NAVI's pool for {} is not what its list says, so this was not built.", d.market.coin.symbol));
        }
        let pool = pool.input(t, true)?;
        let (i, much) = (t.u8(d.market.index as u8), t.u64(d.amount));
        let types = vec![kind.clone()];
        let coin_out = |t: &mut Ptb, name: &str, prices: Arg| {
            let system = t.shared(addr(SYSTEM).unwrap_or_default(), 1, true);
            // Everything: a little more than was read, the contract gives what there is.
            let much = if d.all { t.u64(d.amount.saturating_add(d.amount / 1_000 + 10)) } else { much };
            let b = t.call(&pkg, "incentive_v3", name, types.clone(), vec![clock, prices, storage, pool, i, much, two, three, system]);
            let c = from_balance(t, &kind, b);
            t.transfer(vec![c], &j.wallet);
        };
        match d.action {
            Action::Supply => {
                let c = j.purse_of(d).take(t, d.amount)?;
                t.call(&pkg, "incentive_v3", "entry_deposit", types.clone(), vec![clock, storage, pool, i, c, much, two, three]);
            }
            Action::Repay => {
                let c = j.purse_of(d).take(t, d.amount)?;
                let prices = get(PRICES)?.input(t, false)?;
                // Whatever is more than the debt comes back to the wallet by itself.
                t.call(&pkg, "incentive_v3", "entry_repay", types.clone(), vec![clock, prices, storage, pool, i, c, much, two, three]);
            }
            Action::Withdraw => {
                let prices = get(PRICES)?.input(t, false)?;
                coin_out(t, "withdraw_v2", prices);
            }
            Action::Borrow => {
                let prices = get(PRICES)?.input(t, false)?;
                coin_out(t, "borrow_v2", prices);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// NAVI's USDSUI reserve and API rows as they were on 2026-12-29 (cut to the fields that are read).
    #[test]
    fn a_reserve_from_the_chain_and_the_api() {
        let feed = "eaa020c61cc479712813461ce153894a96a6c00b21ed0cfc2798d1f9a9e9c94a";
        let id = format!("0x{:0>64}", "fe7130d93f");
        let e = extra(
            &json!({ "data": [{ "id": 34, "oracleId": 34, "status": "active", "isDeprecated": false, "contract": { "pool": "0xb0da1bf1702e919a3d5182939944435ccfd1b1facd92acb273007c3f09f42201" }, "supplyIncentiveApyInfo": { "boostedApr": "2.1683" }, "borrowIncentiveApyInfo": { "boostedApr": "1.4516" } }, { "id": 9, "contract": { "pool": "nothing" } }] }),
            &json!({ "data": { "oracle": { "feeds": [{ "oracleId": 34, "feedId": id, "pythPriceFeedId": format!("0x{feed}") }, { "oracleId": 34, "feedId": "0x1", "pythPriceFeedId": "bad" }] } } }),
        )
        .unwrap();
        assert_eq!((e.pools.len(), e.feeds[&34].clone()), (1, vec![(id, feed.to_string())]));
        let mut v = json!({ "id": 34, "coin_type": "44f838219cf67b058f3b37907b655f226153c18e33dfcd0da559a844fea9b1c1::usdsui::USDSUI", "borrow_cap_ceiling": "920000000000000000000000000",
            "current_borrow_index": "1042946508975491496328698446", "current_borrow_rate": "73403106948446490155583380", "current_supply_index": "1022338574227236454496612372", "current_supply_rate": "52266052942881914678340850",
            "last_update_timestamp": "1798519634186", "ltv": "750000000000000000000000000", "supply_cap_ceiling": "15000000000000000000000000000000000000000000", "supply_balance": { "total_supply": "5588762749229990" }, "borrow_balance": { "total_supply": "4875999608664538" }, "liquidation_factors": { "threshold": "780000000000000000000000000" } });
        let m = reserve(&v, 1_798_519_634_186.0, &e).unwrap();
        assert!((m.supplied - 5_713_607.74).abs() < 0.1 && (m.borrowed - 5_085_406.77).abs() < 0.1 && (m.available - 171_112.35).abs() < 1.0, "{m:?}");
        assert!((m.room - 9_286_392.26).abs() < 1.0 && m.open && m.lends && (m.supply_apy - 5.366).abs() < 0.01 && (m.supply_reward, m.borrow_reward) == (2.1683, 1.4516) && (m.ltv - 0.75).abs() < 1e-9 && (m.liq - 0.78).abs() < 1e-9, "{m:?}");
        // Later the debt has grown.
        assert!(reserve(&v, 1_798_519_634_186.0 + YEAR_MS / 12.0, &e).unwrap().borrowed > m.borrowed * 1.006);
        // Without its index, or without a pool that is known, it is left out.
        v["current_supply_index"] = Value::Null;
        assert!(reserve(&v, 0.0, &e).is_none());
        v["id"] = json!(9);
        assert!(reserve(&v, 0.0, &e).is_none());
        assert!(extra(&json!({}), &json!({})).is_none());
    }

    #[test]
    fn balances_have_nine_decimals_there() {
        assert_eq!((own(1e9, 6), own(1e9, 9), own(1e9, 8)), (1e6, 1e9, 1e8));
        assert_eq!((u256(&[0; 32]), u256(&[1, 1])), (0.0, 257.0));
    }
}
