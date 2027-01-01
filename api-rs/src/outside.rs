//! What a wallet holds where its tokens do not show it: Compound V3 and Morpho loans and deposits (kept inside the
//! contracts), Pendle's PT, YT and LP on every chain (Pendle's own API), and a Hyperliquid account: perps, spot coins,
//! staked HYPE and vaults (Hyperliquid's own API).

use crate::extra::Group;
use crate::loans::{Lent, Places, Row};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

fn r2(x: f64) -> Value {
    crate::pools::num((x * 100.0).round() / 100.0)
}
fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0.0)
}

/// One reader's answer: rows by protocol, and what is owed in all.
#[derive(Default)]
pub struct Found {
    pub groups: Vec<Group>,
    pub debt: f64,
    /// Seen, but without a price that can be trusted: named and not counted.
    pub not_counted: Vec<Value>,
}

// ---- Compound V3 and Morpho ----

/// Whether loans that no token shows can exist on this chain.
pub fn has_loans(chain: i64) -> bool {
    crate::aavev4::has(chain) || crate::morpho_blue::blue(chain).is_some() || crate::ownrates::COMETS.iter().any(|c| c.0 == chain)
}

/// The wallet's loans and deposits in Compound V3 and Morpho markets of one chain. A wallet that never sent anything
/// there has none, which costs one small read to know.
pub async fn loans(http: &reqwest::Client, chain: i64, wallet: &str, nonce: Option<u64>) -> Found {
    if nonce == Some(0) {
        return Found::default();
    }
    // Aave's markets are read by portfolio.rs itself.
    let p = Places { pools: vec![], ..crate::loans::places(http, chain).await };
    let (l, (v4, v4_lent, _)) = futures::join!(crate::loans::read(http, chain, wallet, &p, None), crate::aavev4::rows(http, chain, wallet));
    for m in crate::loans::not_read(&p, &l) {
        crate::missed::note(chain, &m);
    }
    let (mut rows, unpriced) = crate::loans::rows(http, chain, &l).await;
    rows.extend(v4);
    let mut f = Found { not_counted: unpriced.into_iter().map(|w| json!({ "chain": crate::portfolio::chain_label(chain), "what": w })).collect(), ..Default::default() };
    let mut lent = crate::loans::lent(http, chain, &l).await;
    lent.extend(v4_lent);
    let mut by: HashMap<String, Vec<Value>> = HashMap::new();
    // Less than a cent on both sides is what a closed loan leaves behind.
    for r in rows.iter().filter(|r| r.collateral.max(r.debt) >= 0.01) {
        f.debt += r.debt;
        by.entry(r.protocol.clone()).or_default().push(loan_row(chain, r));
    }
    for x in &lent {
        by.entry(x.protocol.into()).or_default().push(lent_row(chain, x));
    }
    f.groups = by.into_iter().map(|(protocol, positions)| Group { slug: match protocol.as_str() { "Morpho" => "morpho", "Aave V4" => "aave-v4", _ => "compound-v3" }.into(), category: "Lending".into(), usd: positions.iter().map(|p| num(&p["usd"])).sum(), protocol, positions }).collect();
    f
}

fn loan_row(chain: i64, r: &Row) -> Value {
    json!({
        "chainId": chain, "chain": crate::portfolio::chain_label(chain), "kind": "lent", "name": r.market, "pool": r.details["marketId"].as_str().or(r.details["contract"].as_str()),
        "suppliedUsd": r2(r.collateral), "borrowedUsd": r2(r.debt), "healthFactor": r.health.map(|h| r2(h.min(1e6))), "usd": r2(r.collateral - r.debt),
        "collateral": r.details["collateral"], "borrowed": r.details["borrowed"],
    })
}

fn lent_row(chain: i64, x: &Lent) -> Value {
    json!({
        "chainId": chain, "chain": crate::portfolio::chain_label(chain), "kind": "lent", "name": format!("{} lent", x.symbol), "pool": x.market, "address": x.receipt,
        "suppliedUsd": r2(x.usd), "borrowedUsd": 0.0, "usd": r2(x.usd), "lent": { "symbol": x.symbol, "address": x.token, "amount": x.amount },
    })
}

// ---- Pendle ----

const PENDLE: &str = "https://api-v2.pendle.finance/core";

async fn get(http: &reqwest::Client, url: &str) -> Option<Value> {
    http.get(url).timeout(Duration::from_secs(10)).send().await.ok().filter(|r| r.status().is_success())?.json().await.ok()
}

pub async fn pendle(http: &reqwest::Client, wallet: &str, only: Option<&HashSet<i64>>) -> Found {
    let Some(v) = get(http, &format!("{PENDLE}/v1/dashboard/positions/database/{wallet}")).await.filter(|v| v["positions"].is_array()) else {
        crate::missed::note(0, "Pendle positions");
        return Found::default();
    };
    let mut ids: Vec<&str> = open_ones(&v, only).filter_map(|(_, p)| p["marketId"].as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Found::default();
    }
    let mut markets: HashMap<String, Value> = HashMap::new();
    for part in ids.chunks(50) {
        for m in get(http, &format!("{PENDLE}/v2/markets/all?limit=100&ids={}", part.join(","))).await.and_then(|v| v["results"].as_array().cloned()).unwrap_or_default() {
            // The id is the chain and the market; the chain is in the token's id.
            if let Some((c, _)) = m["pt"].as_str().and_then(|p| p.split_once('-')) {
                markets.insert(format!("{c}-{}", m["address"].as_str().unwrap_or("").to_lowercase()), m.clone());
            }
        }
    }
    let positions = pendle_rows(&v, &markets, only);
    let usd: f64 = positions.iter().map(|p| num(&p["usd"])).sum();
    if positions.is_empty() {
        return Found::default();
    }
    Found { groups: vec![Group { protocol: "Pendle".into(), slug: "pendle".into(), category: "Yield".into(), positions, usd }], ..Default::default() }
}

fn open_ones<'a>(v: &'a Value, only: Option<&'a HashSet<i64>>) -> impl Iterator<Item = (i64, &'a Value)> {
    v["positions"].as_array().into_iter().flatten().filter_map(|c| Some((c["chainId"].as_i64()?, c))).filter(move |(c, _)| only.is_none_or(|o| o.contains(c)))
        .flat_map(|(c, x)| x["openPositions"].as_array().into_iter().flatten().map(move |p| (c, p)))
}

/// The three things a wallet can hold of a market, each with Pendle's own dollar value. Their token addresses are given,
/// so the wallet's list of coins does not count them a second time.
fn pendle_rows(v: &Value, markets: &HashMap<String, Value>, only: Option<&HashSet<i64>>) -> Vec<Value> {
    let mut out = Vec::new();
    for (chain, p) in open_ones(v, only) {
        let id = p["marketId"].as_str().unwrap_or("").to_lowercase();
        let m = markets.get(&id).unwrap_or(&Value::Null);
        let expiry = m["expiry"].as_str().and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok());
        let over = expiry.is_some_and(|e| e < chrono::Utc::now());
        let bare = |k: &str| m[k].as_str().and_then(|s| s.split_once('-')).map(|(_, a)| a.to_lowercase());
        let market = id.split_once('-').map(|(_, a)| a.to_string());
        for (part, kind, address) in [("pt", "fixed", bare("pt")), ("yt", "yield", bare("yt")), ("lp", "lp", market.clone())] {
            let usd = num(&p[part]["valuation"]);
            if usd < 0.01 {
                continue;
            }
            let name = [Some(part.to_uppercase()), m["name"].as_str().map(String::from), expiry.map(|e| format!("{} {}", if over { "ended" } else { "until" }, e.format("%-d %b %Y")))].into_iter().flatten().collect::<Vec<_>>().join(" ");
            out.push(json!({
                "chainId": chain, "chain": crate::portfolio::chain_label(chain), "kind": kind, "name": name, "symbol": m["name"], "address": address, "market": market,
                "maturity": expiry.map(|e| e.format("%Y-%m-%d").to_string()), "matured": over, "usd": r2(usd),
            }));
        }
    }
    out
}

// ---- Hyperliquid ----

/// A coin that trades less than this in a day has a price nobody could sell at.
const LEAST_TRADED: f64 = 1_000.0;

async fn hl(http: &reqwest::Client, body: Value) -> Option<Value> {
    http.post("https://api.hyperliquid.xyz/info").json(&body).timeout(Duration::from_secs(8)).send().await.ok().filter(|r| r.status().is_success())?.json().await.ok()
}

/// Spot coins by their number: dollar price, dollars traded in a day, and name.
type Coins = HashMap<i64, (f64, f64, String)>;

fn coins_of(v: &Value) -> Coins {
    let by: HashMap<&str, &Value> = v[1].as_array().into_iter().flatten().filter_map(|c| Some((c["coin"].as_str()?, c))).collect();
    let names: HashMap<i64, &str> = v[0]["tokens"].as_array().into_iter().flatten().filter_map(|t| Some((t["index"].as_i64()?, t["name"].as_str()?))).collect();
    let mut out: Coins = v[0]["universe"].as_array().into_iter().flatten().filter(|u| u["tokens"][1] == 0)
        .filter_map(|u| { let c = by.get(u["name"].as_str()?)?; let t = u["tokens"][0].as_i64()?; Some((t, (num(&c["markPx"]), num(&c["dayNtlVlm"]), names.get(&t).copied().unwrap_or("?").to_string()))) }).collect();
    out.insert(0, (1.0, f64::MAX, "USDC".into())); // USDC, what the others are priced in
    out
}

async fn coins(http: &reqwest::Client) -> Option<(Coins, f64)> {
    static KEPT: LazyLock<Mutex<Option<(Instant, Coins, f64)>>> = LazyLock::new(Default::default);
    if let Some((at, c, h)) = KEPT.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(2) {
        return Some((c.clone(), *h));
    }
    let v = hl(http, json!({ "type": "spotMetaAndAssetCtxs" })).await?;
    let c = coins_of(&v);
    let hype = v[0]["tokens"].as_array()?.iter().find(|t| t["name"] == "HYPE")?["index"].as_i64().and_then(|i| c.get(&i))?.0;
    *KEPT.lock().unwrap() = Some((Instant::now(), c.clone(), hype));
    Some((c, hype))
}

/// The other perp markets built on Hyperliquid, each with its own account. Kept an hour.
async fn venues(http: &reqwest::Client) -> Option<Vec<String>> {
    static KEPT: LazyLock<Mutex<Option<(Instant, Vec<String>)>>> = LazyLock::new(Default::default);
    if let Some((at, l)) = KEPT.lock().unwrap().as_ref() && at.elapsed() < Duration::from_hours(1) {
        return Some(l.clone());
    }
    let l: Vec<String> = hl(http, json!({ "type": "perpDexs" })).await?.as_array()?.iter().filter_map(|d| d["name"].as_str().map(String::from)).collect();
    *KEPT.lock().unwrap() = Some((Instant::now(), l.clone()));
    Some(l)
}

pub async fn hyperliquid(http: &reqwest::Client, wallet: &str) -> Found {
    let Some(f) = hyperliquid_read(http, wallet).await else {
        crate::missed::note(0, "Hyperliquid account");
        return Found::default();
    };
    f
}

/// Wallets that had nothing at all there. For a day only the two cheap questions are asked again: Hyperliquid counts the
/// others ten times as much against its limit, and most wallets have no account.
static EMPTY: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);

async fn hyperliquid_read(http: &reqwest::Client, wallet: &str) -> Option<Found> {
    let known_empty = EMPTY.lock().unwrap().get(wallet).is_some_and(|t| t.elapsed() < Duration::from_hours(24));
    if known_empty {
        let ask = |t: &str| hl(http, json!({ "type": t, "user": wallet }));
        let (spot, main) = futures::join!(ask("spotClearinghouseState"), ask("clearinghouseState"));
        if spot?["balances"].as_array().is_none_or(Vec::is_empty) && num(&main?["marginSummary"]["accountValue"]) == 0.0 {
            return Some(Found::default());
        }
    }
    let ask = |t: &str| hl(http, json!({ "type": t, "user": wallet }));
    let (spot, main, stake, vaults, lend) = futures::join!(ask("spotClearinghouseState"), ask("clearinghouseState"), ask("delegatorSummary"), ask("userVaultEquities"), ask("borrowLendUserState"));
    let (spot, main, stake, vaults, lend) = (spot?, main?, stake?, vaults?, lend?);
    let staked = num(&stake["delegated"]) + num(&stake["undelegated"]) + num(&stake["totalPendingWithdrawal"]);
    if spot["balances"].as_array().is_none_or(Vec::is_empty) && num(&main["marginSummary"]["accountValue"]) == 0.0 && staked == 0.0 && vaults.as_array().is_none_or(Vec::is_empty) && lend["tokenToState"].as_array().is_none_or(Vec::is_empty) {
        let mut e = EMPTY.lock().unwrap();
        if e.len() >= 20_000 {
            e.clear();
        }
        e.insert(wallet.to_string(), Instant::now());
        return Some(Found::default());
    }
    let ((coins, hype), mode, venues) = futures::try_join!(async { coins(http).await.ok_or(()) }, async { ask("userAbstraction").await.ok_or(()) }, async { venues(http).await.ok_or(()) }).ok()?;
    let others = futures::future::join_all(venues.iter().map(|d| async move { Some((d.clone(), hl(http, json!({ "type": "clearinghouseState", "user": wallet, "dex": d })).await?)) })).await;
    let mut accounts = vec![(String::new(), main)];
    for o in others {
        accounts.push(o?);
    }
    // In these two modes one balance backs everything, and the spot balances already hold the perps with their result.
    let one = matches!(mode.as_str(), Some("unifiedAccount" | "portfolioMargin"));
    // Under portfolio margin the spot balances also hold what is lent and owed; elsewhere that is a balance of its own.
    let lend = if mode == "portfolioMargin" { Value::Null } else { lend };
    Some(hyperliquid_rows(&spot, &accounts, one, staked, hype, &vaults, &lend, &coins))
}

#[allow(clippy::too_many_arguments)]
fn hyperliquid_rows(spot: &Value, accounts: &[(String, Value)], one: bool, staked: f64, hype: f64, vaults: &Value, lend: &Value, coins: &Coins) -> Found {
    let mut f = Found::default();
    let mut rows: Vec<Value> = Vec::new();
    let row = |kind: &str, name: String, usd: Option<f64>| json!({ "chainId": "hyperliquid", "chain": "Hyperliquid", "kind": kind, "name": name, "usd": usd.map(r2) });
    for b in spot["balances"].as_array().into_iter().flatten() {
        let (amount, name) = (num(&b["total"]), b["coin"].as_str().unwrap_or("?"));
        let price = b["token"].as_i64().and_then(|t| coins.get(&t));
        let Some((px, ..)) = price.filter(|p| p.1 >= LEAST_TRADED) else {
            // A few cents of an old coin is not worth a line.
            if price.is_none_or(|p| (p.0 * amount).abs() >= 1.0) && amount != 0.0 {
                f.not_counted.push(json!({ "chain": "Hyperliquid", "what": format!("{name}: hardly traded, so it has no price to trust"), "amount": amount }));
            }
            continue;
        };
        let usd = px * amount;
        if usd < 0.0 {
            f.debt -= usd;
        }
        if usd.abs() >= 0.01 {
            let mut r = row("spot", if usd < 0.0 { format!("{name} borrowed") } else { name.into() }, Some(usd));
            r["symbol"] = json!(name);
            r["amount"] = json!(amount);
            rows.push(r);
        }
    }
    for l in lend["tokenToState"].as_array().into_iter().flatten() {
        let Some((px, _, name)) = l[0].as_i64().and_then(|t| coins.get(&t)) else { continue };
        let (lent, owed) = (num(&l[1]["supply"]["value"]) * px, num(&l[1]["borrow"]["value"]) * px);
        if lent.max(owed) >= 0.01 {
            f.debt += owed;
            let mut r = row("lent", format!("{name} {}", if owed > lent { "borrowed" } else { "lent" }), Some(lent - owed));
            r["symbol"] = json!(name);
            r["suppliedUsd"] = r2(lent);
            r["borrowedUsd"] = r2(owed);
            rows.push(r);
        }
    }
    for (venue, a) in accounts {
        let worth = num(&a["marginSummary"]["accountValue"]);
        let open: Vec<Value> = a["assetPositions"].as_array().into_iter().flatten().filter(|p| num(&p["position"]["szi"]) != 0.0).map(|p| {
            let p = &p["position"];
            json!({
                "coin": p["coin"], "side": if num(&p["szi"]) > 0.0 { "long" } else { "short" }, "size": num(&p["szi"]).abs(), "valueUsd": r2(num(&p["positionValue"])), "entryPrice": num(&p["entryPx"]),
                "resultUsd": r2(num(&p["unrealizedPnl"])), "liquidationPrice": p["liquidationPx"].as_str().and_then(|s| s.parse::<f64>().ok()), "leverage": p["leverage"]["value"],
            })
        }).collect();
        let counted = if one { None } else { Some(worth) };
        if open.is_empty() && counted.is_none_or(|w| w.abs() < 0.01) {
            continue;
        }
        let mut r = row("perps", if venue.is_empty() { "Perps account".into() } else { format!("Perps account ({venue})") }, counted);
        if one {
            r["note"] = json!("Its worth is already in the spot balances: this account uses one balance for everything.");
        }
        r["open"] = json!(open);
        rows.push(r);
    }
    if staked * hype >= 0.01 {
        let mut r = row("staked", "HYPE staked".into(), Some(staked * hype));
        r["symbol"] = json!("HYPE");
        r["amount"] = json!(staked);
        rows.push(r);
    }
    for v in vaults.as_array().into_iter().flatten() {
        let usd = num(&v["equity"]);
        if usd >= 0.01 {
            let mut r = row("vault", "Vault deposit".into(), Some(usd));
            r["vault"] = v["vaultAddress"].clone();
            rows.push(r);
        }
    }
    if !rows.is_empty() {
        f.groups.push(Group { protocol: "Hyperliquid".into(), slug: "hyperliquid".into(), category: "Derivatives".into(), usd: rows.iter().map(|r| num(&r["usd"])).sum(), positions: rows });
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd(f: &Found) -> f64 {
        f.groups.iter().map(|g| g.usd).sum()
    }

    #[test]
    fn one_balance_is_not_counted_twice() {
        let coins: Coins = HashMap::from([(0, (1.0, f64::MAX, "USDC".into())), (150, (65.0, 7e7, "HYPE".into())), (9, (40.0, 12.0, "OLD".into()))]);
        let spot = json!({ "balances": [{ "coin": "USDC", "token": 0, "total": "1000.0" }, { "coin": "HYPE", "token": 150, "total": "2" }, { "coin": "OLD", "token": 9, "total": "50" }] });
        let perps = vec![(String::new(), json!({ "marginSummary": { "accountValue": "300" }, "assetPositions": [{ "position": { "coin": "ETH", "szi": "-1.5", "unrealizedPnl": "20", "positionValue": "2400", "entryPx": "1600", "liquidationPx": null, "leverage": { "value": 5 } } }] }))];
        let vaults = json!([{ "vaultAddress": "0xaa", "equity": "10" }]);
        let apart = hyperliquid_rows(&spot, &perps, false, 1.0, 65.0, &vaults, &Value::Null, &coins);
        assert_eq!(usd(&apart), 1000.0 + 130.0 + 300.0 + 65.0 + 10.0);
        let together = hyperliquid_rows(&spot, &perps, true, 1.0, 65.0, &vaults, &Value::Null, &coins);
        assert_eq!(usd(&together), 1000.0 + 130.0 + 65.0 + 10.0);
        let p = together.groups[0].positions.iter().find(|p| p["kind"] == "perps").unwrap();
        assert!(p["usd"].is_null() && p["open"][0]["side"] == "short" && p["open"][0]["size"] == 1.5, "{p}");
        // A coin hardly anyone trades is named and not counted.
        assert_eq!(together.not_counted.len(), 1);
    }

    #[test]
    fn what_is_borrowed_on_hyperliquid_is_debt() {
        let coins: Coins = HashMap::from([(0, (1.0, f64::MAX, "USDC".into())), (150, (65.0, 7e7, "HYPE".into()))]);
        let spot = json!({ "balances": [{ "coin": "USDC", "token": 0, "total": "-400" }, { "coin": "HYPE", "token": 150, "total": "10" }] });
        let f = hyperliquid_rows(&spot, &[], true, 0.0, 65.0, &Value::Null, &Value::Null, &coins);
        assert_eq!((usd(&f), f.debt), (250.0, 400.0));
        // Its own lending: 100 USDC lent, 2 HYPE owed.
        let lend = json!({ "tokenToState": [[0, { "borrow": { "value": "0.0" }, "supply": { "value": "100" } }], [150, { "borrow": { "value": "2" }, "supply": { "value": "0" } }]] });
        let f = hyperliquid_rows(&json!({}), &[], true, 0.0, 65.0, &Value::Null, &lend, &coins);
        assert_eq!((usd(&f), f.debt), (-30.0, 130.0));
    }

    #[test]
    fn pendle_parts_each_get_a_row_with_their_token() {
        let v = json!({ "positions": [{ "chainId": 1, "openPositions": [{ "marketId": "1-0xAA", "pt": { "valuation": 310.5, "balance": "3" }, "yt": { "valuation": 0, "balance": "0" }, "lp": { "valuation": 20.0, "balance": "1" } }] }, { "chainId": 56, "openPositions": [{ "marketId": "56-0xbb", "pt": { "valuation": 5 } }] }] });
        let m = HashMap::from([("1-0xaa".to_string(), json!({ "name": "sENA", "expiry": "2025-09-25T00:00:00.000Z", "pt": "1-0xF1", "yt": "1-0xF2", "address": "0xaa" }))]);
        let r = pendle_rows(&v, &m, None);
        assert_eq!(r.len(), 3);
        assert!(r[0]["name"] == "PT sENA ended 25 Sep 2025" && r[0]["address"] == "0xf1" && r[0]["matured"] == true, "{}", r[0]);
        assert!(r[1]["kind"] == "lp" && r[1]["address"] == "0xaa");
        // A market that could not be looked up still counts.
        assert!(r[2]["name"] == "PT" && r[2]["usd"] == 5.0);
        assert_eq!(pendle_rows(&v, &m, Some(&HashSet::from([56]))).len(), 1);
    }

    /// Our total against Hyperliquid's own, for traders of its public leaderboard.
    #[tokio::test]
    #[ignore = "asks Hyperliquid"]
    async fn hyperliquid_totals_match_its_own_live() {
        let http = reqwest::Client::new();
        let l = get(&http, "https://stats-data.hyperliquid.xyz/Mainnet/leaderboard").await.unwrap();
        let (mut close, mut n) = (0, 0);
        for r in l["leaderboardRows"].as_array().unwrap().iter().skip(130).step_by(370).take(16) {
            let w = r["ethAddress"].as_str().unwrap();
            let (Some(f), Some(p)) = (hyperliquid_read(&http, w).await, hl(&http, json!({ "type": "portfolio", "user": w })).await) else { println!("{w}: no answer"); continue };
            let theirs = num(p[0][1]["accountValueHistory"].as_array().and_then(|h| h.last()).map_or(&Value::Null, |x| &x[1]));
            let ours = usd(&f);
            let ok = (ours - theirs).abs() <= theirs.abs() * 0.03 + 5.0;
            (close, n) = (close + ok as i32, n + 1);
            println!("{w}: ours {ours:.0}, theirs {theirs:.0}{} not counted {}", if ok { "" } else { " DIFFERENT" }, f.not_counted.len());
        }
        assert!(n >= 10 && close * 10 >= n * 7, "{close} of {n}");
    }

    /// The same wallets as the loan tests: whoever borrowed lately must show the same debt here.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn loans_and_pendle_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let mut seen = 0;
        for chain in [1, 8453, 42161, 137, 10] {
            let top = crate::loans::tests::top(&http, chain).await;
            for w in crate::loans::tests::real(&http, chain, top).await.into_iter().take(12) {
                let f = loans(&http, chain, &w, None).await;
                for g in &f.groups {
                    seen += 1;
                    println!("{chain} {w} {} net {:.0}, owed {:.0}: {}", g.protocol, g.usd, f.debt, g.positions.iter().map(|p| p["name"].as_str().unwrap_or("?").to_string()).collect::<Vec<_>>().join(", "));
                }
            }
        }
        assert!(seen > 3);
        let f = pendle(&http, "0xcf969b7580b6f8206f2343475a5a75bdfeefecab", None).await;
        println!("pendle {}", serde_json::to_string(&f.groups[0].positions).unwrap());
    }
}
