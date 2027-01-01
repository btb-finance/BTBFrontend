//! Suilend's main market. One shared object holds every coin (a "reserve") with its rates and limits; a wallet's deposits
//! and debts are in an "obligation", and the wallet holds the cap that opens it.
//!
//! Function names and argument orders are from the contract on chain (its package's own description, read 2026-12-29),
//! and the rate formulas from the published source (github.com/suilend/suilend, contracts/suilend/sources/reserve.move).

use crate::sui::bcs::{addr, Arg, Ptb, Type};
use crate::sui::lend::{apy, Account, Action, Do, Job, Market};
use crate::sui::{coin_type, coins, object, objects, owned, package, prices, pyth, CLOCK, SUI};
use serde_json::Value;
use std::collections::HashMap;

/// The first package names the types for ever; the newest one is looked up from it.
const FIRST: &str = "0xf95b06141ed4a174f239417323bde3f209b972f5930d8521ea38a52aff3a6ddf";
/// Circle's own USDC on Sui.
const USDC: &str = "0xdba34672e30cb065b1f93e3ab55318768fd6fef66c15942c9f7cb846e2f900e7::usdc::USDC";
const MARKET: &str = "0x84030d26d85eaa7035084a057f2f11f701b7e2e4eda87551becbc7c97505ece1";
const SYSTEM: &str = "0x5";
const YEAR_MS: f64 = 31_536_000_000.0;

fn main_pool() -> Option<Type> {
    Type::parse(&format!("{FIRST}::suilend::MAIN_POOL"))
}

fn n(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
}
/// Suilend's fractions: a number with 18 decimals inside `value`.
fn dec(v: &Value) -> f64 {
    n(&v["value"]) / 1e18
}

/// The yearly borrow rate at this use of the reserve, on the line between the two points around it.
fn rate_at(used: f64, points: &[(f64, f64)]) -> Option<f64> {
    points.windows(2).find(|w| used <= w[1].0).map(|w| w[0].1 + (w[1].1 - w[0].1) * ((used - w[0].0) / (w[1].0 - w[0].0)).clamp(0.0, 1.0)).or(points.last().map(|p| p.1)).filter(|r| r.is_finite())
}

/// What reward programs that run now pay a year, in dollars.
fn rewards<'a>(m: &'a Value, now: f64) -> impl Iterator<Item = (String, f64)> + 'a {
    m["pool_rewards"].as_array().into_iter().flatten().filter_map(move |r| {
        let r = if r["element"].is_object() { &r["element"] } else { r };
        let (from, to) = (n(&r["start_time_ms"]), n(&r["end_time_ms"]));
        (from <= now && now < to && to > from).then(|| Some((coin_type(&format!("0x{}", r["coin_type"].as_str()?))?, n(&r["total_rewards"]) / (to - from) * YEAR_MS)))?
    })
}

struct Reserve {
    kind: String,
    market: Market,
    earn: Vec<(String, f64)>,
    pay: Vec<(String, f64)>,
    earn_shares: f64,
    pay_shares: f64,
    /// Its dollar limits, and what is used of them needs a price.
    usd_limits: (f64, f64),
}

/// One reserve of the market object, in the coin's smallest units until its decimals are applied.
fn reserve(r: &Value, now: f64) -> Option<Reserve> {
    use base64::Engine;
    let kind = coin_type(&format!("0x{}", r["coin_type"].as_str()?))?;
    let c = if r["config"]["element"].is_object() { &r["config"]["element"] } else { &r["config"] };
    let one = 10f64.powi(r["mint_decimals"].as_u64().or_else(|| r["mint_decimals"].as_str()?.parse().ok())? as i32);
    let (free, lent, fees, shares) = (n(&r["available_amount"]), dec(&r["borrowed_amount"]), dec(&r["unclaimed_spread_fees"]), n(&r["ctoken_supply"]));
    let all = (free + lent - fees).max(0.0);
    let used = if all > 0.0 { (lent / all).min(1.0) } else { 0.0 };
    let utils = base64::engine::general_purpose::STANDARD.decode(c["interest_rate_utils"].as_str()?).ok()?;
    let points: Vec<(f64, f64)> = utils.iter().zip(c["interest_rate_aprs"].as_array()?).map(|(u, a)| (*u as f64 / 100.0, n(a) / 10_000.0)).collect();
    let borrow = rate_at(used, &points)?;
    let (cap, loan_cap) = (n(&c["deposit_limit"]), n(&c["borrow_limit"]));
    let index = n(&r["array_index"]) as u64;
    let share = if shares > 0.0 { all / shares } else { 1.0 };
    Some(Reserve {
        market: Market {
            index, coin: crate::sui::Coin { kind: kind.clone(), symbol: String::new(), name: String::new(), decimals: one.log10().round() as u32, icon: None }, price: None,
            own: crate::sui::lend::fresh(dec(&r["price"]), n(&r["price_last_update_timestamp_s"]), now / 1000.0),
            supply_apy: apy(borrow * used * (1.0 - n(&c["spread_fee_bps"]) / 10_000.0)), supply_reward: 0.0, borrow_apy: apy(borrow), borrow_reward: 0.0,
            supplied: all / one, borrowed: lent / one, available: (free - fees - 100.0).min(loan_cap - lent).max(0.0) / one, room: (cap - all).max(0.0) / one,
            ltv: n(&c["open_ltv_pct"]) / 100.0, liq: n(&c["close_ltv_pct"]) / 100.0, weight: n(&c["borrow_weight_bps"]).max(10_000.0) / 10_000.0,
            open: cap > 0.0, lends: loan_cap > 0.0, feeds: vec![pyth::feed(&r["price_identifier"])?], share, pool: None, indexes: (1.0, dec(&r["cumulative_borrow_rate"])),
        },
        earn: rewards(&r["deposits_pool_reward_manager"], now).collect(), pay: rewards(&r["borrows_pool_reward_manager"], now).collect(),
        // Deposits are counted in shares, loans in the loan without its interest.
        earn_shares: n(&r["deposits_pool_reward_manager"]["total_shares"]) * share / one,
        pay_shares: n(&r["borrows_pool_reward_manager"]["total_shares"]) * dec(&r["cumulative_borrow_rate"]).max(1.0) / one,
        usd_limits: (n(&c["deposit_limit_usd"]), n(&c["borrow_limit_usd"])),
        kind,
    })
}

pub async fn markets(http: &reqwest::Client) -> Result<Vec<Market>, String> {
    let o = object(http, MARKET).await?;
    if !o.kind.starts_with(&format!("{FIRST}::lending_market::LendingMarket<")) {
        return Err("Suilend's market could not be read.".into());
    }
    let now = chrono::Utc::now().timestamp_millis() as f64;
    let all: Vec<Reserve> = o.json["reserves"].as_array().into_iter().flatten().filter_map(|r| reserve(r, now)).collect();
    if all.is_empty() {
        return Err("Suilend's market could not be read.".into());
    }
    let kinds: Vec<String> = all.iter().map(|r| r.kind.clone()).collect();
    let mut paid: Vec<String> = all.iter().flat_map(|r| r.earn.iter().chain(&r.pay)).map(|x| x.0.clone()).chain(kinds.iter().cloned()).collect();
    paid.sort();
    paid.dedup();
    let (names, more) = futures::join!(coins(http, &kinds), coins(http, &paid));
    let px = own_prices(&all, &names);
    // A reward's share of the year's value, in percent; a coin without a price adds nothing.
    let pct = |list: &[(String, f64)], on: f64, kind: &str| -> f64 {
        let Some(base) = px.get(kind).map(|p| p * on).filter(|x| *x > 1.0) else { return 0.0 };
        list.iter().filter_map(|(k, v)| Some(v / 10f64.powi(more.get(k)?.decimals as i32) * px.get(k)?)).sum::<f64>().max(0.0) / base * 100.0
    };
    Ok(all
        .into_iter()
        .filter_map(|mut r| {
            r.market.supply_reward = pct(&r.earn, r.earn_shares, &r.kind);
            r.market.borrow_reward = pct(&r.pay, r.pay_shares, &r.kind);
            if let Some(p) = px.get(&r.kind) {
                r.market.room = r.market.room.min((r.usd_limits.0 / p - r.market.supplied).max(0.0));
                r.market.available = r.market.available.min((r.usd_limits.1 / p - r.market.borrowed).max(0.0));
            }
            r.market.own = px.get(&r.kind).copied();
            r.market.coin = names.get(&r.kind)?.clone();
            Some(r.market)
        })
        .collect())
}

/// The reserves' own prices. A coin Suilend has no real price for gets USDC's feed as a stand-in: that is no price,
/// unless the coin is a dollar coin itself.
fn own_prices(all: &[Reserve], names: &HashMap<String, crate::sui::Coin>) -> HashMap<String, f64> {
    let usdc = all.iter().find(|r| r.kind == USDC).map(|r| r.market.feeds.clone());
    all.iter()
        .filter(|r| Some(&r.market.feeds) != usdc.as_ref() || names.get(&r.kind).is_some_and(|c| crate::pools::is_usd_stable(&c.symbol)))
        .filter_map(|r| Some((r.kind.clone(), r.market.own?)))
        .collect()
}

/// Reads one obligation against the reserves as they are now.
fn obligation(v: &Value, m: &[Market]) -> Account {
    let at = |r: &Value| m.iter().find(|x| x.index == n(&r["reserve_array_index"]) as u64);
    let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    Account {
        deposits: list("deposits").iter().filter_map(|d| at(d).map(|x| (x.index, (n(&d["deposited_ctoken_amount"]) * x.share) as u64))).filter(|d| d.1 > 0).collect(),
        debts: list("borrows").iter().filter_map(|b| at(b).map(|x| (x.index, (dec(&b["borrowed_amount"]) * x.indexes.1 / dec(&b["cumulative_borrow_rate"]).max(1e-18)).ceil() as u64))).filter(|d| d.1 > 0).collect(),
        ..Default::default()
    }
}

/// The wallet's largest account; most wallets have one.
pub async fn account(http: &reqwest::Client, wallet: &str, m: &[Market]) -> Result<Account, String> {
    let caps = owned(http, wallet, &format!("{FIRST}::lending_market::ObligationOwnerCap<{FIRST}::suilend::MAIN_POOL>"), 50).await?;
    let ids: Vec<String> = caps.iter().filter_map(|c| c.json["obligation_id"].as_str().map(String::from)).collect();
    if ids.is_empty() {
        return Ok(Account::default());
    }
    let read = objects(http, &ids).await?;
    let px = prices(http, &m.iter().map(|x| x.coin.kind.clone()).collect::<Vec<_>>()).await;
    let mut all: Vec<(f64, Account)> = Vec::new();
    for (cap, id) in caps.into_iter().filter(|c| c.json["obligation_id"].is_string()).zip(&ids) {
        let o = read.get(id).ok_or("One of the wallet's Suilend accounts could not be read.")?;
        let a = Account { id: Some(id.clone()), cap: Some(cap), ..obligation(&o.json, m) };
        let worth = a.deposits.iter().filter_map(|(i, v)| m.iter().find(|x| x.index == *i).map(|x| crate::sui::lend::whole(*v, x.coin.decimals) * px.get(&x.coin.kind).unwrap_or(&0.0))).sum();
        all.push((worth, a));
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let used = all.iter().filter(|(_, a)| !a.deposits.is_empty() || !a.debts.is_empty()).count();
    Ok(all.into_iter().next().map(|(_, a)| Account { others: used.saturating_sub(1), ..a }).unwrap_or_default())
}

/// How many shares give at least this much back.
fn shares(amount: u64, share: f64, have: u64) -> u64 {
    ((amount as f64 / share).ceil() as u64).saturating_add(1).min(have.max(1))
}

pub async fn add(j: &Job<'_>, t: &mut Ptb, steps: &[Do<'_>]) -> Result<(), String> {
    let (pkg, market) = futures::join!(package(j.http, FIRST), object(j.http, MARKET));
    let (pkg, market) = (pkg?, market?);
    let pool = main_pool().ok_or("a wrong type")?;
    // Prices come first: a loan or a withdrawal beside a debt needs those of every coin in the account.
    let needs = steps.iter().any(|d| d.action == Action::Borrow || (d.action == Action::Withdraw && !j.account.debts.is_empty()));
    let mut touched: Vec<u64> = Vec::new();
    if needs {
        touched = j.account.deposits.iter().chain(&j.account.debts).map(|d| d.0).chain(steps.iter().map(|d| d.market.index)).collect();
        touched.sort();
        touched.dedup();
    }
    let used: Vec<&Market> = touched.iter().map(|i| j.markets.iter().find(|m| m.index == *i).ok_or("A coin in this account could not be read.")).collect::<Result<_, _>>()?;
    let held = pyth::refresh(j.http, t, j.sui, &used.iter().flat_map(|m| m.feeds.clone()).collect::<Vec<_>>()).await?;
    let lm = market.input(t, true)?;
    let clock = t.shared(addr(CLOCK).unwrap_or_default(), 1, false);
    for m in &used {
        let (i, price) = (t.u64(m.index), held[&m.feeds[0]]);
        t.call(&pkg, "lending_market", "refresh_reserve_price_pro_compatible", vec![pool.clone()], vec![lm, i, clock, price]);
    }
    let mut fresh = false;
    let cap = match &j.account.cap {
        Some(c) => c.input(t, false)?,
        None => {
            fresh = true;
            t.call(&pkg, "lending_market", "create_obligation", vec![pool.clone()], vec![lm])
        }
    };
    for d in steps {
        let kind = Type::parse(&d.market.coin.kind).ok_or("not a coin type")?;
        let both = vec![pool.clone(), kind.clone()];
        let i = t.u64(d.market.index);
        // The request a withdrawal or a loan gives back turns into the coin at the end; staked SUI is freed in between.
        let pay_out = |t: &mut Ptb, request: Arg| {
            if d.market.coin.kind == SUI {
                let system = t.shared(addr(SYSTEM).unwrap_or_default(), 1, true);
                t.call(&pkg, "lending_market", "unstake_sui_from_staker", vec![pool.clone()], vec![lm, i, request, system]);
            }
            let c = t.call(&pkg, "lending_market", "fulfill_liquidity_request", both.clone(), vec![lm, i, request]);
            t.transfer(vec![c], &j.wallet);
        };
        match d.action {
            Action::Supply => {
                let c = j.purse_of(d).take(t, d.amount)?;
                let c = t.call(&pkg, "lending_market", "deposit_liquidity_and_mint_ctokens", both.clone(), vec![lm, i, clock, c]);
                t.call(&pkg, "lending_market", "deposit_ctokens_into_obligation", both.clone(), vec![lm, i, cap, clock, c]);
            }
            Action::Withdraw => {
                let have = (j.account.deposit(d.market.index) as f64 / d.market.share) as u64;
                let much = if d.all && j.account.debts.is_empty() { u64::MAX } else { shares(d.amount, d.market.share, have) };
                let much = t.u64(much);
                let c = t.call(&pkg, "lending_market", "withdraw_ctokens", both.clone(), vec![lm, i, cap, clock, much]);
                let free = Type::Struct { package: addr(FIRST).ok_or("a wrong id")?, module: "lending_market".into(), name: "RateLimiterExemption".into(), of: both.clone() };
                let none = t.call(&addr("0x1").ok_or("a wrong id")?, "option", "none", vec![free], vec![]);
                let r = t.call(&pkg, "lending_market", "redeem_ctokens_and_withdraw_liquidity_request", both.clone(), vec![lm, i, clock, c, none]);
                pay_out(t, r);
            }
            Action::Borrow => {
                let much = t.u64(d.amount);
                let r = t.call(&pkg, "lending_market", "borrow_request", both.clone(), vec![lm, i, cap, clock, much]);
                pay_out(t, r);
            }
            Action::Repay => {
                let c = j.purse_of(d).take(t, d.amount)?;
                let id = t.address(&addr(j.account.id.as_deref().unwrap_or("")).ok_or("no account")?);
                t.call(&pkg, "lending_market", "repay", both.clone(), vec![lm, i, id, clock, c]);
                // What was not needed stays in the coin.
                t.transfer(vec![c], &j.wallet);
            }
        }
    }
    if fresh {
        t.transfer(vec![cap], &j.wallet);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stand_in_and_old_prices_are_no_prices() {
        let v: Value = serde_json::from_str(include_str!("../../data/sui_suilend.json")).unwrap();
        let now = 1_798_519_000_000.0;
        let one = |kind: &str, feed: &str, price: &str, hours: f64| {
            let mut r = v["reserve"].clone();
            r["coin_type"] = json!(kind.trim_start_matches("0x"));
            r["price_identifier"] = json!({ "bytes": feed.repeat(64) });
            r["price"] = json!({ "value": price });
            r["price_last_update_timestamp_s"] = json!(format!("{}", now / 1000.0 - hours * 3600.0));
            reserve(&r, now).unwrap()
        };
        let d = "999800000000000000";
        let all = [one(USDC, "a", d, 1.0), one("0x5::fud::FUD", "a", d, 1.0), one("0x6::ausd::AUSD", "a", d, 1.0), one("0x7::deep::DEEP", "b", "9840000000000000", 71.0), one("0x8::old::OLD", "c", d, 73.0), one("0x9::no::NO", "d", "0", 1.0)];
        let names = all.iter().map(|r| (r.kind.clone(), crate::sui::Coin { kind: r.kind.clone(), symbol: r.kind.rsplit("::").next().unwrap().into(), name: String::new(), decimals: 9, icon: None })).collect();
        let px = own_prices(&all, &names);
        let mut have: Vec<&str> = px.keys().map(|k| k.rsplit("::").next().unwrap()).collect();
        have.sort();
        assert_eq!(have, ["AUSD", "DEEP", "USDC"]);
        assert!((px[&all[3].kind] - 0.00984).abs() < 1e-9);
    }

    #[test]
    fn a_rate_lies_between_its_two_points() {
        let p = [(0.0, 0.01), (0.75, 0.03), (0.85, 0.18), (1.0, 3.0)];
        let near = |a: Option<f64>, b: f64| assert!((a.unwrap() - b).abs() < 1e-12, "{a:?} {b}");
        near(rate_at(0.0, &p), 0.01);
        near(rate_at(0.375, &p), 0.02);
        near(rate_at(0.8, &p), 0.105);
        near(rate_at(1.0, &p), 3.0);
        near(rate_at(1.7, &p), 3.0);
        assert_eq!(rate_at(0.5, &[]), None);
    }

    /// The SUI reserve and an account as the chain gave them on 2026-12-29 (cut to the fields that are read).
    #[test]
    fn a_reserve_and_an_account_from_the_chain() {
        let v: Value = serde_json::from_str(include_str!("../../data/sui_suilend.json")).unwrap();
        let r = reserve(&v["reserve"], 1_798_519_000_000.0).unwrap();
        let m = &r.market;
        assert_eq!((m.index, r.kind.as_str(), m.coin.decimals, m.open, m.lends, m.ltv, m.liq, m.weight), (0, SUI, 9, true, true, 0.7, 0.75, 1.0));
        assert!((m.supplied - 47_875_401.0).abs() < 1.0 && (m.borrowed - 25_643_277.0).abs() < 1.0, "{} {}", m.supplied, m.borrowed);
        // 53.6% lent out: 1% to 3% over the first 75%.
        assert!((m.borrow_apy - 2.46).abs() < 0.03 && m.supply_apy < m.borrow_apy && m.supply_apy > 1.0, "{} {}", m.borrow_apy, m.supply_apy);
        assert!((m.share - 1.05343).abs() < 0.0001, "{}", m.share);
        assert_eq!(m.feeds, ["23d7315113f5b1d3ba7a83604c44b94d79f4fd69af77f804fc7f920a6dc65744"]);
        let a = obligation(&json!({ "deposits": [{ "reserve_array_index": "0", "deposited_ctoken_amount": "1000000000" }], "borrows": [{ "reserve_array_index": "0", "borrowed_amount": { "value": "2000000000000000000000000000" }, "cumulative_borrow_rate": { "value": "1000000000000000000" } }, { "reserve_array_index": "99", "borrowed_amount": { "value": "1" }, "cumulative_borrow_rate": { "value": "1" } }] }), std::slice::from_ref(m));
        assert!(a.deposits[0].1 > 1_050_000_000 && a.debts == [(0, 2_341_883_678)], "{a:?}");
        // Without its rates a reserve is left out, not shown with a made up one.
        let mut cut = v["reserve"].clone();
        cut["config"]["element"]["interest_rate_utils"] = Value::Null;
        assert!(reserve(&cut, 0.0).is_none());
    }

    #[test]
    fn shares_cover_the_amount_but_not_more_than_there_is() {
        assert_eq!((shares(1_000, 1.25, 10_000), shares(1_000, 1.25, 500), shares(1, 1.0, 0)), (801, 500, 1));
    }
}
