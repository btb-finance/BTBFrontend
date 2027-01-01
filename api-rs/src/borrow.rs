//! borrow_options: every place that takes a coin as collateral and lends another, cheapest first. With an amount (or
//! `estimate`) it also works out one example loan in every place: what it costs a year, the most that could be borrowed
//! and the price at which the collateral would be sold off. That arithmetic is `loan_health`'s own (lend::summary).
//!
//! `collateralAmount` and `borrowAmount` are whole coins. With only one of them, the loan is DEFAULT_SHARE of the
//! collateral's value, well under what any of the places allows.

use crate::lend::summary;
use crate::pools::num;
use crate::tools::{bad, opt_bool, opt_num, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// The share of the collateral's value an example loan takes when nobody said how much. Half of the best place's maximum
/// when that is less.
const DEFAULT_SHARE: f64 = 40.0;
/// The example loan in dollars when no amount is given.
const EXAMPLE_USD: f64 = 1_000.0;
/// Another coin is only named when it is this many percentage points cheaper, in a place with this much left to lend.
const CLEARLY: f64 = 0.25;
const ENOUGH_USD: f64 = 100_000.0;
/// Dollar coins that pay their holder nothing: only these stand in for each other.
const PLAIN_USD: [&str; 16] = ["USDC", "USDT", "USDT0", "USD₮0", "DAI", "USDS", "USDE", "GHO", "RLUSD", "PYUSD", "USDG", "FDUSD", "USD1", "FRXUSD", "CRVUSD", "AUSD"];
const BITCOIN: [&str; 6] = ["WBTC", "CBBTC", "TBTC", "LBTC", "BTCB", "BTC.B"];

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Whether a market's symbol is the token asked for: exact, ETH and BTC families, and a stock's tokenized versions
/// ("NVDA" finds NVDAx, NVDAon, NVDAb, NVDAc).
pub(crate) fn token_match(sym: &str, addr: Option<&str>, q: &str) -> bool {
    let s = sym.to_lowercase();
    let q = q.trim().to_lowercase();
    if q.starts_with("0x") {
        return addr.is_some_and(|a| a.eq_ignore_ascii_case(&q));
    }
    if s == q || (q.len() > 30 && addr.is_some_and(|a| a.eq_ignore_ascii_case(&q))) {
        return true;
    }
    match q.as_str() {
        "eth" => s == "weth",
        // Some vaults hold the coin itself (Fluid): the same loan as its wrapped form.
        "weth" => s == "eth",
        "hype" => s == "whype",
        "bnb" => s == "wbnb",
        "wbnb" => s == "bnb",
        "avax" => s == "wavax",
        "pol" => matches!(s.as_str(), "wpol" | "wmatic"),
        // Tether's own form on Arbitrum, Plasma and other chains.
        "usdt" => matches!(s.as_str(), "usdt0" | "usd₮0"),
        "btc" => BITCOIN.contains(&s.to_uppercase().as_str()),
        "usd" | "stable" | "stablecoin" => crate::pools::is_usd_stable(sym),
        _ => q.len() >= 2 && ["x", "on", "b", "c", ".m"].iter().any(|suf| s == format!("{q}{suf}")),
    }
}

/// What is asked for.
#[derive(Clone)]
struct Ask {
    coll: String,
    want: String,
    chain: Option<i64>,
    protocol: Option<String>,
    min_usd: f64,
}

/// A place: its cost after rewards, which it is sorted by, and its row.
type Place = (f64, Value);

/// The chain's name as the rest of the site writes it. `chain` in a row keeps the spelling it always had.
fn chain_name(id: i64, listed: &str) -> String {
    if id == -1 {
        return "Solana".into();
    }
    let l = crate::portfolio::chain_label(id);
    if l.starts_with("chain ") && !listed.is_empty() { listed.to_string() } else { l }
}

/// A chain by id, by name, or by the name a row gives it.
fn chain_of(c: &str, pooled: &[Value]) -> Option<i64> {
    let c = c.trim();
    if c.eq_ignore_ascii_case("solana") {
        return Some(-1);
    }
    if crate::sui::is_sui(c) {
        return Some(crate::sui::CHAIN_ID);
    }
    crate::lite::token_chain_id(c)
        .or_else(|| pooled.iter().find(|m| text(&m["chain"]).eq_ignore_ascii_case(c)).and_then(|m| m["chainId"].as_i64()))
        .or_else(|| crate::lite::rpc_chain_id(c))
}

/// The address some vaults write for the chain's own coin, which has no picture of its own.
fn is_native(addr: &str) -> bool {
    addr.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee") || addr.eq_ignore_ascii_case("0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb") || addr == "0x0000000000000000000000000000000000000000"
}

fn logo_token(chain: i64, addr: &str) -> Value {
    let addr = if is_native(addr) { crate::tokens::wrapped_native(chain).unwrap_or("") } else { addr };
    match (chain, addr) {
        (_, "") => Value::Null,
        (-1, a) => json!(format!("/logo/token/solana/{a}")),
        (crate::sui::CHAIN_ID, a) => json!(crate::sui::logo(a)),
        (c, a) if a.len() == 42 => json!(crate::logos::token_logo_path(c, a)),
        _ => Value::Null,
    }
}

fn chain_logo(id: i64, name: &str) -> String {
    crate::logos::chain_logo_path(if id == 999 { "hyperliquid" } else { name })
}

/// The protocol's own app and the name its logo goes by.
fn home(project: &str, chain: i64, market: &str) -> (String, &'static str) {
    let (url, logo) = match project {
        "aave-v3" => ("https://app.aave.com/", "aave-v3"),
        "aave-v4" => ("https://pro.aave.com/", "aave-v4"),
        "compound-v3" | "compound-v2" => ("https://app.compound.finance/", "compound-v3"),
        "sparklend" => ("https://app.spark.finance/", "sparklend"),
        "fluid-lending" => ("https://fluid.io/", "fluid"),
        "moonwell-lending" => ("https://moonwell.fi/", "moonwell"),
        "venus-core-pool" => ("https://venus.io/", "venus"),
        "kamino-lend" => ("https://kamino.com/", "kamino"),
        "jupiter-lend" => ("https://jup.ag/lend/borrow", "jupiter-lend"),
        "hyperlend-pooled" => ("https://app.hyperlend.finance/", "hyperlend"),
        "hypurrfi-pooled" => ("https://app.hypurrfi.com/", "hypurrfi"),
        "felix-cdp" => ("https://www.usefelix.xyz/", "felix"),
        "suilend" => (crate::sui::lend::Project::Suilend.app(), "suilend"),
        "navi-lending" => (crate::sui::lend::Project::Navi.app(), "navi-lending"),
        "morpho-blue" => match chain {
            1 => return (format!("https://app.morpho.org/ethereum/market/{market}"), "morpho"),
            8453 => return (format!("https://app.morpho.org/base/market/{market}"), "morpho"),
            _ => ("https://app.morpho.org/", "morpho"),
        },
        _ => ("", ""),
    };
    (url.to_string(), logo)
}

/// Older bridged dollars that a protocol lists under the name of the real one.
fn bridged(addr: &str) -> Option<&'static str> {
    const OLD: [&str; 4] = ["0xff970a61a04b1ca14834a43f5de4533ebddb5cc8", "0x2791bca1f2de4661ed88a30c99a7a9449aa84174", "0x7f5c764cbc14f9669b88837ca1490cca17c31607", "0xa7d7079b0fead91f3e65f86e8915cb59c1a4c664"];
    OLD.iter().any(|o| o.eq_ignore_ascii_case(addr)).then_some("USDC.e")
}

/// What every row says about where it is, next to the fields it always had.
fn place(row: &mut Value, project: &str, chain: i64, listed: &str, coll: &str, borrow: &str) {
    let (url, logo) = home(project, chain, text(&row["market"]));
    let shown = chain_name(chain, listed);
    row["chainId"] = if chain == -1 { Value::Null } else { json!(chain) };
    row["collateralAddress"] = json!(coll);
    row["borrowAddress"] = json!(borrow);
    if let Some(name) = bridged(borrow) {
        row["borrowName"] = json!(name);
    }
    row["app"] = if url.is_empty() { Value::Null } else { json!(url) };
    row["logos"] = json!({
        "protocol": if logo.is_empty() { Value::Null } else { json!(format!("/logo/protocol/{logo}")) },
        "chain": chain_logo(chain, &shown),
        "collateral": logo_token(chain, coll), "borrow": logo_token(chain, borrow),
    });
    row["chainName"] = json!(shown);
}

/// Every place that fits, cheapest first, and how many had too little left to lend.
fn select(pooled: &[Value], morpho: &[Value], q: &Ask) -> (Vec<Place>, usize) {
    let mut out: Vec<Place> = Vec::new();
    let mut thin = 0usize;
    let from = |label: &str| q.protocol.as_ref().is_none_or(|p| { let n = |s: &str| s.to_lowercase().replace([' ', '-'], ""); n(label).starts_with(&n(p)) });
    // Pooled lending markets: a collateral and a loan token inside the same market.
    for m in pooled {
        let cid = m["chainId"].as_i64().unwrap_or(0);
        let project = text(&m["project"]);
        let label = crate::rates::project_label(project);
        if q.chain.is_some_and(|c| c != cid) || !from(&label) {
            continue;
        }
        let assets = || m["assets"].as_array().into_iter().flatten();
        let fits = |a: &Value, q: &str| token_match(text(&a["symbol"]), a["address"].as_str(), q);
        for c in assets().filter(|a| a["ltv"].as_f64().unwrap_or(0.0) > 0.0 && fits(a, &q.coll)) {
            for b in assets().filter(|a| a["borrowable"].as_bool() == Some(true) && fits(a, &q.want) && a["address"] != c["address"]) {
                let avail = b["availableUsd"].as_f64().unwrap_or(0.0);
                // A minted dollar (Felix feUSD) is made when it is borrowed: there is no pool to run empty.
                let minted = b["minted"] == json!(true);
                if !minted && avail < q.min_usd {
                    thin += 1;
                    continue;
                }
                let base = b["borrowApy"].as_f64().unwrap_or(0.0);
                let reward = b["borrowReward"].as_f64().unwrap_or(0.0);
                let note = if minted {
                    Some("You choose your own rate; this is what borrowers pay on average. The dollar is minted for you, so no pool can run out. The lowest rates are redeemed first.")
                } else if project == "aave-v4" {
                    Some("Aave V4 can add a little to this rate, depending on what you give as collateral.")
                } else {
                    None
                };
                // Kamino counts some borrowed tokens for more than their value, so less can be borrowed against the same.
                let weight = b["borrowFactor"].as_f64().filter(|f| *f > 1.0).unwrap_or(1.0);
                let mut row = json!({
                    "protocol": label, "chain": m["chain"], "market": m["market"],
                    "collateral": c["symbol"], "borrow": b["symbol"],
                    "maxLtvPct": num((c["ltv"].as_f64().unwrap_or(0.0) / weight * 1000.0).round() / 10.0),
                    "liquidationLtvPct": c["liqLtv"].as_f64().map(|x| num((x / weight * 1000.0).round() / 10.0)),
                    "borrowApyPct": num(r2(base)),
                    "borrowRewardApyPct": (reward > 0.0).then(|| num(r2(reward))),
                    "availableToBorrowUsd": if minted { Value::Null } else { num(avail.round()) },
                    "rateNote": note,
                    "debtCeilingUsd": Value::Null, "collateralSuppliedUsd": c["suppliedUsd"].as_f64().map(|x| num(x.round())),
                    "howTo": if crate::sui::lend::builds(project) { "build_borrow with chain sui and this protocol: supply the collateral and borrow in one transaction" } else if project == "aave-v3" && m["market"].is_null() { "build_borrow (Aave V3): supply the collateral and borrow in one link" } else { "get_protocol for its contracts, then build_tx" },
                });
                place(&mut row, project, cid, text(&m["chain"]), text(&c["address"]), text(&b["address"]));
                if c["full"] == true {
                    row["collateralFull"] = json!(true);
                }
                let v4 = project == "aave-v4" && c["full"] != true && crate::aavev4::builds(cid);
                if project == "aave-v4" {
                    (row["marketAddress"], row["hub"]) = (m["id"].clone(), b["hub"].clone());
                    if let Some(t) = crate::aavev4::limits(text(&c["address"]), text(&c["symbol"]), crate::aavev4::is_coinbase_stock(cid, text(&c["address"]), text(&c["hub"]))) {
                        row["restricted"] = json!(t);
                    }
                }
                if v4 {
                    row["howTo"] = json!("build_borrow with protocol aave-v4, this marketAddress as market and this hub: supply the collateral and borrow in one transaction");
                }
                let kamino = m["id"] == crate::kamino::MAIN && c["full"] != true;
                let here = kamino || v4 || c["full"] != true && (crate::sui::lend::builds(project) || project == "aave-v3" && m["market"].is_null() && crate::lend::aave_here(cid));
                row["canBuild"] = json!(here);
                // Aave takes the chain's own coin too, so nobody has to wrap it first.
                if kamino {
                    row["howTo"] = json!("build_borrow with chain solana: collateral and borrow in one transaction");
                }
                if here && let Some(coin) = crate::builders::lends_coin(cid, text(&c["address"])) {
                    row["payWith"] = json!([coin, c["symbol"]]);
                }
                out.push((base - reward, row));
            }
        }
    }
    // Morpho Blue: isolated markets, one collateral and one loan token each.
    for m in morpho.iter().filter(|_| from("Morpho")) {
        let (c, l) = (&m["collateralAsset"], &m["loanAsset"]);
        if c.is_null() || !token_match(text(&c["symbol"]), c["address"].as_str(), &q.coll) || !token_match(text(&l["symbol"]), l["address"].as_str(), &q.want) {
            continue;
        }
        let cid = m["chain"]["id"].as_i64();
        if q.chain.is_some_and(|ch| cid != Some(ch)) {
            continue;
        }
        let apy = m["state"]["netBorrowApy"].as_f64().or(m["state"]["borrowApy"].as_f64()).unwrap_or(0.0) * 100.0;
        let liq = m["state"]["liquidityAssetsUsd"].as_f64().unwrap_or(0.0);
        if !(0.0..300.0).contains(&apy) {
            continue; // broken or abandoned market
        }
        if liq < q.min_usd {
            thin += 1;
            continue;
        }
        let lltv = m["lltv"].as_str().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) / 1e16;
        let line = num((lltv * 10.0).round() / 10.0);
        let mut row = json!({
            "protocol": "Morpho", "chain": cid.map(crate::tokens::chain_name), "market": m["marketId"],
            "collateral": c["symbol"], "collateralName": c["name"], "borrow": l["symbol"],
            "maxLtvPct": line, "liquidationLtvPct": line, "ltvNote": "Morpho's LLTV is the liquidation line itself: borrow well under it.",
            "borrowApyPct": num(r2(apy)),
            "availableToBorrowUsd": num(liq.round()),
            "collateralSuppliedUsd": m["state"]["collateralAssetsUsd"],
            "listed": m["listed"],
            "howTo": "build_morpho_loan with this market id: supply the collateral, then borrow",
        });
        let cid = cid.unwrap_or(0);
        place(&mut row, "morpho-blue", cid, "", text(&c["address"]), text(&l["address"]));
        row["canBuild"] = json!(m["listed"] != false && crate::morpho_blue::blue(cid).is_some() && crate::rpcpool::has_chain(cid));
        // The same words as for Aave: who may hold a token does not depend on where it is lent.
        let coll = text(&c["address"]);
        if let Some(t) = crate::aavev4::limits(coll, text(&c["symbol"]), cid == 8453 && crate::aavev4::stock_address(coll)) {
            row["restricted"] = json!(t);
        }
        out.push((apy, row));
    }
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    // One row per distinct offer (Fluid lists each vault on its own with the same terms).
    let mut seen = HashSet::new();
    out.retain(|(_, v)| seen.insert(format!("{}|{}|{}|{}|{}|{}|{}", v["protocol"], v["chain"], v["collateral"], v["borrow"], v["maxLtvPct"], v["borrowApyPct"], v["availableToBorrowUsd"])));
    (out, thin)
}

// ---- one loan, worked out in every place ----

/// The loan every place is measured with. Dollars are always there, coins only when their price is known.
#[derive(Debug, Clone, PartialEq)]
struct Loan {
    coll_usd: f64,
    debt_usd: f64,
    coll_px: Option<f64>,
    debt_px: Option<f64>,
    /// What the person said, in coins.
    coll_in: Option<f64>,
    debt_in: Option<f64>,
    share: f64,
}

/// `best`: the highest maximum among the places, in percent.
fn loan(coll_in: Option<f64>, debt_in: Option<f64>, share: Option<f64>, px: (Option<f64>, Option<f64>), best: f64) -> Result<Loan, String> {
    let default = if best > 0.0 { DEFAULT_SHARE.min((best / 2.0).floor().max(1.0)) } else { DEFAULT_SHARE };
    let part = share.unwrap_or(default) / 100.0;
    let unknown = |what: &str| format!("The price of the coin you {what} is not known right now, so this amount could not be worked out. Rates and limits are still right.");
    let coll = match coll_in { Some(x) => Some(x * px.0.ok_or_else(|| unknown("give"))?), None => None };
    let debt = match debt_in { Some(x) => Some(x * px.1.ok_or_else(|| unknown("borrow"))?), None => None };
    let (coll_usd, debt_usd) = match (coll, debt) {
        (Some(c), Some(d)) => (c, d),
        (Some(c), None) => (c, c * part),
        (None, Some(d)) => (d / part, d),
        (None, None) => (EXAMPLE_USD / part, EXAMPLE_USD),
    };
    Ok(Loan { coll_usd, debt_usd, coll_px: px.0, debt_px: px.1, coll_in, debt_in, share: debt_usd / coll_usd * 100.0 })
}

/// A number of coins as text: what was typed as it was typed, what was worked out to eight digits, cut and never rounded up.
fn coins(typed: Option<f64>, usd: f64, px: Option<f64>) -> Option<String> {
    if let Some(x) = typed {
        return Some(x.to_string());
    }
    let x = usd / px.filter(|p| *p > 0.0)?;
    let places = (7 - x.log10().floor() as i32).clamp(0, 8);
    let k = 10f64.powi(places);
    Some(((x * k + 1e-6).floor() / k).to_string())
}

impl Loan {
    fn coll_coins(&self) -> Option<String> { coins(self.coll_in, self.coll_usd, self.coll_px) }
    fn debt_coins(&self) -> Option<String> { coins(self.debt_in, self.debt_usd, self.debt_px) }

    fn json(&self) -> Value {
        let assumed: Vec<&str> = [("collateralAmount", self.coll_in), ("borrowAmount", self.debt_in)].iter().filter(|x| x.1.is_none()).map(|x| x.0).collect();
        json!({
            "collateralUsd": num(r2(self.coll_usd)), "borrowUsd": num(r2(self.debt_usd)),
            "collateralAmount": self.coll_coins(), "borrowAmount": self.debt_coins(),
            "collateralPriceUsd": self.coll_px.map(num), "borrowPriceUsd": self.debt_px.map(num),
            "loanToValuePct": num((self.share * 10.0).round() / 10.0), "assumed": assumed,
            "note": "The same loan in every place. What is listed in assumed was not given, so BTB filled it in: an estimate, not advice.",
        })
    }

    /// The most the collateral allows in a place, in dollars.
    fn most(&self, row: &Value) -> f64 {
        self.coll_usd * row["maxLtvPct"].as_f64().unwrap_or(0.0) / 100.0
    }
    fn has_money(&self, row: &Value) -> bool {
        row["availableToBorrowUsd"].as_f64().is_none_or(|a| a >= self.debt_usd)
    }
    fn is_allowed(&self, row: &Value) -> bool {
        self.debt_usd <= self.most(row) * 1.000_001
    }

    /// This loan in one place.
    fn at(&self, row: &Value) -> Value {
        let pct = |k: &str| row[k].as_f64();
        let most = pct("availableToBorrowUsd").map_or(self.most(row), |a| a.min(self.most(row)));
        let year = |rate: Option<f64>| rate.map(|r| num(r2(self.debt_usd * r / 100.0)));
        let mut o = json!({ "yearCostUsd": year(pct("borrowApyPct")), "yearRewardUsd": year(pct("borrowRewardApyPct")), "maxBorrowUsd": num(r2(most)) });
        // Without the line at which it is sold off nothing can be said about safety.
        let line = pct("liquidationLtvPct").map(|lt| {
            let h = summary(json!({}), self.coll_usd, self.debt_usd, lt, pct("maxLtvPct").unwrap_or(lt), self.coll_usd * lt / 100.0 / self.debt_usd, None);
            let fall = h["collateralDropToLiquidationPct"].as_f64();
            (h, fall)
        });
        let (h, fall) = line.unwrap_or((Value::Null, None));
        o["healthFactor"] = h["healthFactor"].clone();
        o["state"] = h["state"].clone();
        o["soldOffIfCollateralFallsPct"] = json!(fall.map(num));
        o["soldOffAtPriceUsd"] = json!(fall.zip(self.coll_px).map(|(f, p)| { let x = p * (1.0 - f / 100.0); num(if x >= 1.0 { r2(x) } else { crate::pools::js_round(x * 1e8) / 1e8 }) }));
        o
    }

    /// The step of `build_bundle` that opens this loan, where BTB can build it.
    /// `asked`: the collateral as it was asked for; the chain's own coin is lent as it is.
    fn build(&self, row: &Value, asked: &str) -> Value {
        if row["protocol"] == "Kamino" && row["canBuild"] == true && let (Some(give), Some(take)) = (self.coll_coins(), self.debt_coins()) {
            return json!({ "tool": "build_borrow", "args": { "chain": "solana", "token": row["borrowAddress"], "amount": take, "supplyToken": row["collateralAddress"], "supplyAmount": give } });
        }
        let (true, Some(cid), Some(give), Some(take)) = (row["canBuild"] == true, row["chainId"].as_i64(), self.coll_coins(), self.debt_coins()) else { return Value::Null };
        if cid == crate::sui::CHAIN_ID {
            return crate::sui::lend::borrow_step(row, &give, &take);
        }
        if text(&row["protocol"]) == "Aave V4" {
            // It takes the chain's own coin itself, and dry runs on chains where a bundle cannot.
            let coin = row["payWith"][0].as_str().filter(|c| c.eq_ignore_ascii_case(asked.trim())).or(row["collateralAddress"].as_str());
            return json!({ "tool": "build_borrow", "args": { "chain": crate::tokens::chain_name(cid), "protocol": "aave-v4", "market": row["marketAddress"], "hub": row["hub"], "token": row["borrowAddress"], "amount": take, "supplyToken": coin, "supplyAmount": give } });
        }
        let actions = if text(&row["protocol"]) == "Morpho" {
            let one = |act: &str, amount: &str| json!({ "do": "morpho_loan", "args": { "action": act, "marketId": row["market"], "amount": amount } });
            json!([one("supply", &give), one("borrow", &take)])
        } else if row["payWith"][0].as_str().is_some_and(|c| c.eq_ignore_ascii_case(asked.trim())) {
            json!([{ "do": "lend", "args": { "token": row["payWith"][0], "amount": give } }, { "do": "borrow", "args": { "token": row["borrowAddress"], "amount": take } }])
        } else {
            json!([{ "do": "borrow", "args": { "token": row["borrowAddress"], "amount": take, "supplyToken": row["collateralAddress"], "supplyAmount": give } }])
        };
        json!({ "tool": "build_bundle", "step": { "chain": crate::tokens::chain_name(cid), "actions": actions } })
    }
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    v.retain(|x| x.is_finite() && *x > 0.0);
    v.sort_by(f64::total_cmp);
    (!v.is_empty()).then(|| v[v.len() / 2])
}

/// A plain dollar coin within half a cent of a dollar counts as one: 1,000 borrowed is $1,000.
fn even(sym: &str, p: f64) -> f64 {
    if (p - 1.0).abs() <= 0.005 && PLAIN_USD.contains(&sym.trim().to_uppercase().as_str()) { 1.0 } else { p }
}

/// The price of the coin given and of the coin borrowed: the middle one of the versions in these rows.
async fn prices(http: &reqwest::Client, rows: &[Place], q: &Ask) -> (Option<f64>, Option<f64>) {
    let of = |k: &str| {
        let mut seen = HashSet::new();
        rows.iter().map(|(_, r)| (r["chainId"].as_i64().unwrap_or(-1), text(&r[k]).to_string())).filter(|x| !x.1.is_empty() && seen.insert(x.clone())).take(20).collect::<Vec<_>>()
    };
    let (coll, debt) = (of("collateralAddress"), of("borrowAddress"));
    let all: Vec<(i64, String)> = coll.iter().chain(&debt).cloned().collect();
    let evm: Vec<(i64, String)> = all.iter().filter(|x| x.0 != -1).cloned().collect();
    let sol: Vec<String> = all.iter().filter(|x| x.0 == -1).map(|x| x.1.clone()).collect();
    let (e, s) = futures::join!(async { if evm.is_empty() { HashMap::new() } else { crate::portfolio::prices(http, &evm).await } }, async { if sol.is_empty() { HashMap::new() } else { crate::solana::prices(http, &sol).await } });
    let on_sui: Vec<String> = all.iter().filter(|x| x.0 == crate::sui::CHAIN_ID).map(|x| x.1.clone()).collect();
    let mut e = e;
    if !on_sui.is_empty() {
        e.extend(crate::sui::prices(http, &on_sui).await.into_iter().map(|(k, p)| ((crate::sui::CHAIN_ID, k.to_lowercase()), p)));
    }
    let px = |l: &[(i64, String)]| median(l.iter().filter_map(|(c, a)| if *c == -1 { s.get(a).copied() } else { e.get(&(*c, a.to_lowercase())).copied() }).collect());
    // Any dollar coin: a loan of so many dollars.
    let dollar = matches!(q.want.to_lowercase().as_str(), "usd" | "stable" | "stablecoin");
    (px(&coll), if dollar { Some(1.0) } else { px(&debt).map(|p| even(rows.first().map_or("", |r| text(&r.1["borrow"])), p)) })
}

// ---- a cheaper coin next to the one asked for ----

/// The cheapest place in `rows` when it is clearly cheaper than `now`, with and without rewards.
fn beats<'a>(rows: &'a [Place], now: &Place, l: Option<&Loan>) -> Option<&'a Place> {
    let rate = |p: &Place| p.1["borrowApyPct"].as_f64().unwrap_or(f64::MAX);
    rows.iter().find(|p| p.1["collateralFull"] != true && l.is_none_or(|l| l.has_money(&p.1) && l.is_allowed(&p.1))).filter(|p| rate(now) - rate(p) >= CLEARLY && now.0 - p.0 >= CLEARLY)
}

/// Another dollar coin, or another form of Bitcoin, that costs clearly less than the best place for what was asked.
fn cheaper(pooled: &[Value], morpho: &[Value], q: &Ask, now: &Place, l: Option<&Loan>) -> Vec<Value> {
    let min_usd = q.min_usd.max(ENOUGH_USD);
    let mut out = Vec::new();
    let mut add = |change: &str, from: &str, key: &str, why: &dyn Fn(&str) -> String, rows: &[Place]| {
        let Some((_, r)) = beats(rows, now, l) else { return };
        let (to, rate) = (text(&r[key]), r["borrowApyPct"].as_f64().unwrap_or(0.0));
        let less = r2(now.1["borrowApyPct"].as_f64().unwrap_or(0.0) - rate);
        out.push(json!({
            "change": change, "from": from, "to": to, "protocol": r["protocol"], "chainName": r["chainName"], "chainId": r["chainId"], "market": r["market"], "logos": r["logos"],
            "borrowApyPct": num(rate), "lessPct": num(less), "availableToBorrowUsd": r["availableToBorrowUsd"],
            "saveUsdAYear": l.map(|l| num(r2(l.debt_usd * less / 100.0))),
            "text": format!("{to} on {}, {} costs {rate:.2}%, {less:.2} points less a year.", text(&r["protocol"]), text(&r["chainName"])),
            "remember": why(to),
        }));
    };
    let want = q.want.trim().to_uppercase();
    if PLAIN_USD.contains(&want.as_str()) {
        let (mut rows, _) = select(pooled, morpho, &Ask { want: "stable".into(), min_usd, ..q.clone() });
        rows.retain(|(_, r)| { let s = text(&r["borrow"]); PLAIN_USD.contains(&s.to_uppercase().as_str()) && !token_match(s, None, &want) });
        add("borrow", &q.want, "borrow", &|to| format!("You would then hold and owe {to}, not {}: another maker, another risk.", q.want.trim()), &rows);
    }
    let coll = q.coll.trim().to_uppercase();
    if BITCOIN.contains(&coll.as_str()) {
        let (mut rows, _) = select(pooled, morpho, &Ask { coll: "btc".into(), min_usd, ..q.clone() });
        rows.retain(|(_, r)| !token_match(text(&r["collateral"]), None, &coll));
        add("collateral", &q.coll, "collateral", &|to| format!("You would then give {to}, not {}: another company keeps the Bitcoin.", q.coll.trim()), &rows);
        if let Some(x) = out.last_mut().filter(|x| x["change"] == "collateral") {
            x["text"] = json!(format!("With {} as collateral, {} on {} costs {:.2}%, {:.2} points less a year.", text(&x["to"]), text(&x["protocol"]), text(&x["chainName"]), x["borrowApyPct"].as_f64().unwrap_or(0.0), x["lessPct"].as_f64().unwrap_or(0.0)));
        }
    }
    out
}

// ---- which coins there are ----

/// The coins that can be given and borrowed, the biggest first, with a logo. The coin itself and its wrapped form are one.
fn coin_list(pooled: &[Value], morpho: &[Value], min_usd: f64) -> Value {
    #[derive(Default)]
    struct Coin { shown: String, usd: f64, top: (bool, f64), logo: Value, places: usize }
    let mut give: HashMap<String, Coin> = HashMap::new();
    let mut take: HashMap<String, Coin> = HashMap::new();
    let add = |m: &mut HashMap<String, Coin>, sym: &str, chain: i64, addr: &str, usd: f64| {
        let shown = match sym { "WETH" => "ETH", "WHYPE" => "HYPE", "WBNB" => "BNB", "WAVAX" => "AVAX", "WPOL" | "WMATIC" => "POL", "USDT0" | "USD₮0" => "USDT", s => s };
        if shown.is_empty() || shown == "?" || shown.len() > 12 { return }
        let c = m.entry(shown.to_uppercase()).or_default();
        (c.usd, c.places) = (c.usd + usd, c.places + 1);
        // The picture of ETH, not of WETH, where a chain has a token of that name.
        let top = (sym == shown && !is_native(addr), usd);
        if c.shown.is_empty() || top > c.top { (c.top, c.logo, c.shown) = (top, logo_token(chain, addr), shown.to_string()); }
    };
    for m in pooled {
        let cid = m["chainId"].as_i64().unwrap_or(0);
        let assets: Vec<&Value> = m["assets"].as_array().into_iter().flatten().collect();
        let free = |a: &Value| if a["borrowable"] == true { a["availableUsd"].as_f64().unwrap_or(0.0) } else { 0.0 };
        for a in &assets {
            if free(a) >= min_usd { add(&mut take, text(&a["symbol"]), cid, text(&a["address"]), free(a)); }
            if a["ltv"].as_f64().unwrap_or(0.0) > 0.0 && assets.iter().any(|b| b["address"] != a["address"] && free(b) >= min_usd) {
                add(&mut give, text(&a["symbol"]), cid, text(&a["address"]), a["suppliedUsd"].as_f64().unwrap_or(0.0));
            }
        }
    }
    for m in morpho {
        let (cid, free) = (m["chain"]["id"].as_i64().unwrap_or(0), m["state"]["liquidityAssetsUsd"].as_f64().unwrap_or(0.0));
        if free < min_usd { continue; }
        for (map, a) in [(&mut give, &m["collateralAsset"]), (&mut take, &m["loanAsset"])] {
            add(map, text(&a["symbol"]), cid, text(&a["address"]), free);
        }
    }
    let mut chains: HashMap<i64, usize> = HashMap::new();
    for id in pooled.iter().filter_map(|m| m["chainId"].as_i64()).chain(morpho.iter().filter(|m| m["state"]["liquidityAssetsUsd"].as_f64().unwrap_or(0.0) >= min_usd).filter_map(|m| m["chain"]["id"].as_i64())) {
        *chains.entry(id).or_default() += 1;
    }
    let mut chains: Vec<(i64, usize)> = chains.into_iter().collect();
    chains.sort_by_key(|c| (std::cmp::Reverse(c.1), c.0));
    let listed = |id: i64| pooled.iter().find(|m| m["chainId"] == id).map_or("", |m| text(&m["chain"]));
    let chains: Vec<Value> = chains.into_iter().map(|(id, n)| {
        let name = chain_name(id, listed(id));
        json!({ "chain": if id == -1 { "solana".to_string() } else if id == crate::sui::CHAIN_ID { "sui".to_string() } else { id.to_string() }, "name": name, "markets": n, "logo": chain_logo(id, &name) })
    }).filter(|c| !text(&c["name"]).starts_with("chain ")).collect();
    let list = |m: HashMap<String, Coin>, all: Value| {
        let mut l: Vec<Coin> = m.into_values().collect();
        l.sort_by(|a, b| b.usd.total_cmp(&a.usd).then_with(|| a.shown.cmp(&b.shown)));
        let mut out = vec![all];
        out.extend(l.into_iter().take(40).map(|c| json!({ "symbol": c.shown, "name": c.shown, "markets": c.places, "logo": c.logo })));
        out
    };
    let any = |m: &HashMap<String, Coin>, k: &str| m.get(k).map(|c| c.logo.clone()).unwrap_or(Value::Null);
    let (btc, usd) = (json!({ "symbol": "BTC", "name": "Bitcoin, any form", "logo": any(&give, "WBTC") }), json!({ "symbol": "stable", "name": "Any dollar coin", "logo": any(&take, "USDC") }));
    json!({ "collateral": list(give, btc), "borrow": list(take, usd), "chains": chains })
}

// ---- the tool ----

/// A number over 0 that makes sense, or an error that names it.
fn positive(a: &Map<String, Value>, k: &str) -> Result<Option<f64>, ToolError> {
    match opt_num(a, k)? {
        Some(x) if !(x > 0.0 && x < 1e15) => Err(bad(format!("{k} must be more than 0"))),
        x => Ok(x),
    }
}

/// The first `n` places. With a loan: only those that can make it, and each with that loan worked out.
struct Answer { total: usize, poor: usize, strict: usize, full: usize, list: Vec<Value>, first: Option<Place> }

fn answer(rows: Vec<Place>, l: Option<&Loan>, sized: bool, n: usize, asked: &str) -> Answer {
    let (mut poor, mut strict, mut full, mut keep) = (0, 0, 0, Vec::new());
    for p in rows {
        match l {
            Some(_) if p.1["collateralFull"] == true => full += 1,
            Some(l) if sized && !l.has_money(&p.1) => poor += 1,
            Some(l) if !l.is_allowed(&p.1) => strict += 1,
            _ => keep.push(p),
        }
    }
    let total = keep.len();
    let first = keep.iter().find(|p| p.1["collateralFull"] != true).cloned();
    let list = keep.into_iter().take(n).map(|(_, mut r)| {
        if let Some(l) = l {
            r["loan"] = l.at(&r);
            r["build"] = l.build(&r, asked);
        }
        r
    }).collect();
    Answer { total, poor, strict, full, list, first }
}

pub async fn borrow_options(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let coll = opt_str(a, "collateral")?.filter(|s| !s.trim().is_empty()).ok_or_else(|| bad("collateral is required (the token to borrow against, e.g. \"WETH\", \"cbBTC\", \"NVDA\")"))?;
    let want = opt_str(a, "borrow")?.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "stable".into());
    let (give, take, share) = (positive(a, "collateralAmount")?, positive(a, "borrowAmount")?, positive(a, "loanToValuePct")?);
    if share.is_some_and(|s| s > 98.0) {
        return Err(bad("loanToValuePct must be from 1 to 98"));
    }
    let (pooled, morpho) = futures::join!(crate::ownrates::markets(ctx.http), crate::lend::morpho_markets(ctx.http));
    let chain = match opt_str(a, "chain")?.filter(|c| !c.trim().is_empty()) {
        Some(c) => Some(chain_of(&c, &pooled).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?),
        None => None,
    };
    let min_liq = opt_num(a, "minAvailableUsd")?.unwrap_or(1_000.0);
    let n = opt_num(a, "limit")?.unwrap_or(15.0).clamp(1.0, 50.0) as usize;
    let q = Ask { coll: coll.clone(), want: want.clone(), chain, protocol: opt_str(a, "protocol")?.filter(|p| !p.trim().is_empty()), min_usd: min_liq };
    let (rows, thin) = select(&pooled, &morpho, &q);
    let sized = give.is_some() || take.is_some();
    let mut why_not = None;
    let l = if !rows.is_empty() && (sized || share.is_some() || opt_bool(a, "estimate")? == Some(true)) {
        let best = rows.iter().filter_map(|r| r.1["maxLtvPct"].as_f64()).fold(0.0, f64::max);
        loan(give, take, share, prices(ctx.http, &rows, &q).await, best).map_err(|e| why_not = Some(e)).ok()
    } else {
        None
    };
    let highest = rows.iter().filter_map(|r| r.1["maxLtvPct"].as_f64()).fold(0.0, f64::max);
    let some_place = !rows.is_empty();
    let Answer { total, poor, strict, full, list: markets, first } = answer(rows, l.as_ref(), sized, n, &coll);
    let mut r = json!({
        "collateral": coll, "borrow": want, "matches": total, "markets": markets,
        "notes": [
            "Cheapest borrow rate first. maxLtvPct is the most that can be borrowed against the collateral's value; liquidation comes a little above it. Borrow well under it: loan_health shows the liquidation price.",
            "Rates are variable and rise when a market is busy. availableToBorrowUsd is what is not lent out right now, or what is left under the market's own limit.",
            "Not financial advice.",
        ],
    });
    if let Some(l) = &l {
        r["loan"] = l.json();
    }
    if let Some(w) = why_not {
        r["loanNote"] = json!(w);
    }
    if thin + poor + strict + full > 0 {
        r["leftOut"] = json!({ "tooLittleLeftToLend": thin + poor, "lendTooLittleAgainstIt": strict, "takeNoMoreCollateral": full });
    }
    if let Some(p) = &first {
        let other = cheaper(&pooled, &morpho, &q, p, l.as_ref());
        if !other.is_empty() {
            r["cheaperWith"] = json!(other);
        }
    }
    if opt_bool(a, "coins")? == Some(true) {
        r["coins"] = coin_list(&pooled, &morpho, min_liq.max(ENOUGH_USD));
    }
    let least = crate::pools::num_text(min_liq);
    if thin > 0 {
        r["thinMarketsLeftOut"] = json!(format!("{thin} market(s) with less than ${least} available to borrow were left out (set minAvailableUsd to 0 to see them)."));
    }
    if total == 0 {
        r["answer"] = json!(match &l {
            Some(l) if some_place && strict > 0 && l.share > highest => format!("Nobody lends that much against it: this loan would be {:.0}% of what the {coll} is worth, and the most any place allows is {highest:.0}%. Give more {coll}, or borrow less.", l.share),
            Some(_) if some_place && poor == 0 => format!("The places that lend {want} against {coll} take no more {coll} right now: they have reached their own limit."),
            Some(_) if some_place => "No place has that much left to lend right now. Try a smaller amount.".to_string(),
            _ => format!("No lending market with at least ${least} to borrow takes {coll} as collateral for {want} right now{}. Options: lower minAvailableUsd to see tiny markets, use another version of the token (rwa_tokens lists them), or swap into a token with deep borrowing markets.", chain.map(|c| format!(" on {}", if c == -1 { "Solana".into() } else { crate::tokens::chain_name(c) })).unwrap_or_default()),
        });
    }
    Ok(r)
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "borrow_options", "title": "Where to borrow against a token",
        "description": "Every lending market that takes a token as collateral and lends another (stablecoins by default): Aave, Compound, Spark, Euler, Fluid, Moonwell, Venus, Silo, Kamino, HyperLend, HypurrFi, Felix and every Morpho Blue market, with max LTV, the LTV at which it is liquidated, variable borrow APY, what is left to borrow, cheapest first. Give collateralAmount or borrowAmount (whole coins), or estimate true, to work out one loan in every place: cost a year, the most that can be borrowed, the price at which the collateral is sold off, and where BTB can build it a ready step for build_bundle. cheaperWith names another dollar coin that costs clearly less. Answers \"where can I borrow USDC against my ETH\", \"can I borrow against NVDA stock tokens\". \"NVDA\" also finds NVDAx, NVDAon, NVDAb and NVDAc.",
        "inputSchema": { "type": "object", "properties": {
            "collateral": { "type": "string", "description": "Token to borrow against: symbol (\"WETH\", \"cbBTC\", \"wstETH\", \"NVDA\") or address. \"ETH\" and \"BTC\" cover their wrapped versions." },
            "borrow": { "type": "string", "description": "Token to borrow. Default \"stable\" (any US dollar stablecoin); or a symbol like \"USDC\", \"WETH\"." },
            "chain": { "type": "string", "description": "Only this chain (name or id, or \"solana\")." },
            "protocol": { "type": "string", "description": "Only this protocol, e.g. \"Aave V3\" or \"morpho\"." },
            "minAvailableUsd": { "type": "number", "description": "Leave out markets with less than this to borrow. Default 1000." },
            "collateralAmount": { "type": "number", "description": "How much is given, in whole coins. Places that cannot make the loan are left out." },
            "borrowAmount": { "type": "number", "description": "How much is borrowed, in whole coins (dollars for \"stable\")." },
            "loanToValuePct": { "type": "number", "description": "The loan's share of the collateral when only one amount is given. Default 40, less where the maximum is low." },
            "estimate": { "type": "boolean", "description": "Work out an example loan of $1,000 when no amount is given." },
            "coins": { "type": "boolean", "description": "Also list the coins that can be given and borrowed, and the chains." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
        }, "required": ["collateral"] }, "annotations": read })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(coll: &str, want: &str, min_usd: f64) -> Ask {
        Ask { coll: coll.into(), want: want.into(), chain: None, protocol: None, min_usd }
    }
    fn coin(sym: &str, addr: &str, ltv: f64, liq: Option<f64>, apy: Option<f64>, free: f64) -> Value {
        json!({ "symbol": sym, "address": addr, "ltv": ltv, "liqLtv": liq, "borrowable": apy.is_some(), "borrowApy": apy, "borrowReward": 0.0, "availableUsd": free, "suppliedUsd": 5e6 })
    }
    const WETH: &str = "0x4200000000000000000000000000000000000006";
    const USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
    const CBBTC: &str = "0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf";
    fn pooled() -> Vec<Value> {
        vec![
            json!({ "project": "aave-v3", "chain": "Base", "chainId": 8453, "market": null, "assets": [coin("WETH", WETH, 0.8, Some(0.83), Some(2.0), 9e6), coin("USDC", USDC, 0.75, Some(0.78), Some(4.0), 20e6), coin("GHO", "0x6bb7a212910682dcfdbd5bcbb3e28fb4e8da10ee", 0.0, None, Some(3.0), 2e6), coin("sUSDe", "0x211cc4dd073734da055fbf44a2b4667d5e5fe5d2", 0.0, None, Some(0.5), 8e6), coin("cbBTC", CBBTC, 0.73, Some(0.78), None, 0.0)] }),
            json!({ "project": "kamino-lend", "chain": "Solana", "chainId": -1, "market": "Main Market", "assets": [coin("ETH", "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs", 0.7, None, None, 0.0), coin("USDC", "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 0.8, None, Some(3.5), 3_000.0)] }),
            json!({ "project": "aave-v3", "chain": "OP Mainnet", "chainId": 10, "market": null, "assets": [coin("WBTC", "0x68f180fcce6836688e9084f035309e29bf0a2095", 0.7, Some(0.75), None, 0.0), coin("USDC", "0x0b2c639c533813f4aa9d7837caf62653d097ff85", 0.8, Some(0.83), Some(6.0), 1e6)] }),
        ]
    }
    fn morpho() -> Vec<Value> {
        vec![json!({ "marketId": "0x9103c3b4e834476c9a62ea009ba2c884ee42e94e6e314a26f04d312434191836", "listed": true, "lltv": "860000000000000000", "chain": { "id": 8453 }, "collateralAsset": { "address": CBBTC, "symbol": "cbBTC", "name": "Coinbase Wrapped BTC" }, "loanAsset": { "address": USDC, "symbol": "USDC" }, "state": { "borrowApy": 0.05, "liquidityAssetsUsd": 1e8 } })]
    }

    #[test]
    fn the_coin_and_its_wrapped_form_are_one_loan() {
        assert!(token_match("ETH", None, "WETH") && token_match("WETH", None, "eth"));
        assert!(token_match("WBNB", None, "BNB") && token_match("WAVAX", None, "avax"));
        let mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
        assert!(token_match("USDC", Some(mint), mint) && !token_match("USDC", Some(mint), "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs"));
        assert!(token_match("WHYPE", None, "HYPE") && !token_match("kHYPE", None, "HYPE"));
        assert!(!token_match("wstETH", None, "WETH"));
        assert!(token_match("USD₮0", None, "USDT") && token_match("USDT0", None, "usdt") && !token_match("USDT", None, "USDC"));
        assert!(token_match("BTC.b", None, "btc") && token_match("NVDAx", None, "NVDA") && !token_match("WBTC", None, "cbBTC"));
    }

    #[test]
    fn cheapest_first_and_thin_ones_counted() {
        let (rows, thin) = select(&pooled(), &morpho(), &ask("ETH", "USDC", 100_000.0));
        assert_eq!((rows.len(), thin), (1, 1));
        let (rows, thin) = select(&pooled(), &morpho(), &ask("ETH", "USDC", 0.0));
        assert_eq!((rows.len(), thin), (2, 0));
        assert_eq!(rows.iter().map(|r| r.1["borrowApyPct"].as_f64().unwrap()).collect::<Vec<_>>(), [3.5, 4.0]);
        // What cannot be read stays unknown.
        assert!(rows[0].1["liquidationLtvPct"].is_null() && rows[1].1["liquidationLtvPct"] == 83);
        assert!(select(&pooled(), &morpho(), &Ask { chain: Some(1), ..ask("ETH", "USDC", 0.0) }).0.is_empty());
        assert_eq!(select(&pooled(), &morpho(), &Ask { protocol: Some("aave-v3".into()), ..ask("ETH", "USDC", 0.0) }).0.len(), 1);
    }

    /// Every row has a chain name of one spelling; the older field keeps the one callers know.
    #[test]
    fn chains_are_named_alike_and_the_old_field_stays() {
        let (rows, _) = select(&pooled(), &morpho(), &ask("BTC", "USDC", 0.0));
        let names: Vec<(&str, &str)> = rows.iter().map(|r| (text(&r.1["chain"]), text(&r.1["chainName"]))).collect();
        assert_eq!(names, [("Base", "Base"), ("base", "Base"), ("OP Mainnet", "Optimism")]);
        let p = pooled();
        for (asked, id) in [("OP Mainnet", 10), ("base", 8453), ("Base", 8453), ("solana", -1), ("optimism", 10), ("8453", 8453), ("Ethereum", 1), ("unichain", 130), ("BNB Chain", 56), ("HyperEVM", 999)] {
            assert_eq!(chain_of(asked, &p), Some(id), "{asked}");
        }
        assert_eq!(chain_of("nowhere", &p), None);
        // Every shown name can be asked for again.
        for id in [1, 10, 56, 130, 137, 143, 999, 8453, 9745, 42161, 43114, 4663] {
            assert_eq!(chain_of(&chain_name(id, ""), &[]), Some(id));
        }
    }

    #[test]
    fn a_loan_is_filled_in_well_under_the_maximum() {
        let px = (Some(3000.0), Some(1.0));
        let l = loan(Some(2.0), None, None, px, 80.0).unwrap();
        assert_eq!((l.coll_usd, l.debt_usd, l.share), (6000.0, 2400.0, 40.0));
        assert_eq!((l.coll_coins().unwrap(), l.debt_coins().unwrap()), ("2".into(), "2400".into()));
        let l = loan(None, Some(1200.0), None, px, 80.0).unwrap();
        assert_eq!((l.coll_usd, l.coll_coins().unwrap()), (3000.0, "1".to_string()));
        // A place that lends little: half of what it allows.
        assert_eq!(loan(Some(1.0), None, None, px, 50.0).unwrap().share, 25.0);
        // Nothing given: an example in dollars, also without a price.
        let l = loan(None, None, None, (None, None), 80.0).unwrap();
        assert_eq!((l.debt_usd, l.coll_usd, l.coll_coins()), (1000.0, 2500.0, None));
        // An amount of a coin without a price is said, never guessed.
        assert!(loan(Some(1.0), None, None, (None, Some(1.0)), 80.0).unwrap_err().contains("not known"));
        assert!(loan(None, Some(1.0), None, (Some(1.0), None), 80.0).is_err());
    }

    #[test]
    fn a_dollar_coin_near_a_dollar_is_a_dollar() {
        assert_eq!((even("USDC", 0.9998), even("usdt", 1.004), even("USDC", 0.98), even("WETH", 1.001)), (1.0, 1.0, 0.98, 1.001));
        assert_eq!((bridged("0xFF970A61A04b1Ca14834A43f5dE4533eBDDB5CC8"), bridged(USDC)), (Some("USDC.e"), None));
        assert!(text(&logo_token(8453, "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE")).ends_with(WETH));
    }

    #[test]
    fn worked_out_amounts_are_cut_never_rounded_up() {
        assert_eq!(coins(None, 1000.0, Some(3.0)).unwrap(), "333.33333");
        assert_eq!(coins(None, 1.0, Some(60_000.0)).unwrap(), "0.00001666");
        assert_eq!(coins(Some(0.1), 0.0, None).unwrap(), "0.1");
        assert_eq!(coins(None, 5e6, Some(1.0)).unwrap(), "5000000");
        assert_eq!(coins(None, 1.0, Some(0.0)), None);
    }

    #[test]
    fn the_loan_in_a_place_uses_loan_healths_own_numbers() {
        let l = loan(Some(1.0), Some(1500.0), None, (Some(3000.0), Some(1.0)), 80.0).unwrap();
        let (rows, _) = select(&pooled(), &morpho(), &Ask { chain: Some(8453), ..ask("ETH", "USDC", 0.0) });
        let x = l.at(&rows[0].1);
        // 3000 x 83% / 1500 = 1.66: sold off 39.76% lower.
        assert_eq!((&x["yearCostUsd"], &x["maxBorrowUsd"], &x["healthFactor"], &x["soldOffIfCollateralFallsPct"]), (&json!(60), &json!(2400), &json!(1.66), &json!(39.76)));
        assert_eq!(x["soldOffAtPriceUsd"], json!(1807.2));
        // No line known: nothing is said about it.
        let x = l.at(&json!({ "maxLtvPct": 70, "borrowApyPct": 3.0, "availableToBorrowUsd": 900.0 }));
        assert!(x["soldOffAtPriceUsd"].is_null() && x["healthFactor"].is_null() && x["maxBorrowUsd"] == 900);
    }

    #[test]
    fn places_that_cannot_make_the_loan_are_counted() {
        let rows = |min| select(&pooled(), &morpho(), &ask("ETH", "USDC", min)).0;
        let px = (Some(3000.0), Some(1.0));
        let big = loan(Some(10.0), Some(5000.0), None, px, 80.0).unwrap();
        let a = answer(rows(0.0), Some(&big), true, 10, "ETH");
        assert_eq!((a.total, a.poor, a.strict, a.list.len()), (1, 1, 0, 1));
        // 75% of the collateral: Kamino stops at 70%.
        let much = loan(Some(1.0), Some(2250.0), None, px, 80.0).unwrap();
        let a = answer(rows(0.0), Some(&much), true, 10, "ETH");
        assert_eq!((a.total, a.strict, text(&a.list[0]["protocol"])), (1, 1, "Aave V3"));
        assert_eq!(answer(rows(0.0), None, false, 1, "ETH").list.len(), 1);
        // A place at its own limit for this collateral cannot make a new loan.
        let mut full = pooled();
        full[0]["assets"][0]["full"] = json!(true);
        let a = answer(select(&full, &[], &ask("ETH", "USDC", 0.0)).0, Some(&much), false, 10, "ETH");
        assert_eq!((a.full, a.total), (1, 0));
    }

    #[test]
    fn the_step_is_what_the_builders_take() {
        let l = loan(Some(0.5), Some(400.0), None, (Some(3000.0), Some(1.0)), 80.0).unwrap();
        let (rows, _) = select(&pooled(), &morpho(), &Ask { chain: Some(8453), ..ask("ETH", "USDC", 0.0) });
        assert_eq!(l.build(&rows[0].1, "WETH")["step"], json!({ "chain": "base", "actions": [{ "do": "borrow", "args": { "token": USDC, "amount": "400", "supplyToken": WETH, "supplyAmount": "0.5" } }] }));
        // Asked for the coin itself: it is lent as it is.
        assert_eq!(rows[0].1["payWith"], json!(["ETH", "WETH"]));
        assert_eq!(l.build(&rows[0].1, "eth")["step"]["actions"], json!([{ "do": "lend", "args": { "token": "ETH", "amount": "0.5" } }, { "do": "borrow", "args": { "token": USDC, "amount": "400" } }]));
        let (rows, _) = select(&[], &morpho(), &ask("cbBTC", "USDC", 0.0));
        let id = &morpho()[0]["marketId"];
        assert_eq!(l.build(&rows[0].1, "WETH")["step"]["actions"], json!([{ "do": "morpho_loan", "args": { "action": "supply", "marketId": id, "amount": "0.5" } }, { "do": "morpho_loan", "args": { "action": "borrow", "marketId": id, "amount": "400" } }]));
        // The builder takes only markets Morpho lists itself.
        let mut odd = morpho();
        odd[0]["listed"] = json!(false);
        assert_eq!(select(&[], &odd, &ask("cbBTC", "USDC", 0.0)).0[0].1["canBuild"], false);
        // Other lenders, and coins that are taken no more, have no step.
        let (rows, _) = select(&pooled(), &[], &Ask { chain: Some(-1), ..ask("ETH", "USDC", 0.0) });
        assert!(l.build(&rows[0].1, "WETH").is_null() && rows[0].1["app"] == "https://kamino.com/");
        let mut full = pooled();
        full[0]["assets"][0]["full"] = json!(true);
        let (rows, _) = select(&full, &[], &Ask { chain: Some(8453), ..ask("ETH", "USDC", 0.0) });
        assert!(l.build(&rows[0].1, "WETH").is_null() && rows[0].1["collateralFull"] == true);
    }

    #[test]
    fn a_cheaper_dollar_is_named_with_what_changes() {
        let (p, q) = (pooled(), ask("ETH", "USDC", 0.0));
        let now = |q: &Ask| select(&p, &morpho(), &Ask { chain: Some(8453), ..q.clone() }).0[0].clone();
        let base = Ask { chain: Some(8453), ..q.clone() };
        let x = cheaper(&p, &morpho(), &base, &now(&q), None);
        // GHO, not sUSDe: that one pays its holder, so borrowing it is another thing.
        assert_eq!((x.len(), text(&x[0]["to"]), &x[0]["lessPct"]), (1, "GHO", &json!(1)));
        assert_eq!(x[0]["text"], "GHO on Aave V3, Base costs 3.00%, 1.00 points less a year.");
        assert!(text(&x[0]["remember"]).contains("hold and owe GHO, not USDC"));
        // Too small a difference, too little money, or a loan it cannot make: silence.
        let mut close = p.clone();
        close[0]["assets"][2]["borrowApy"] = json!(3.8);
        assert!(cheaper(&close, &[], &base, &now(&q), None).is_empty());
        let mut poor = p.clone();
        poor[0]["assets"][2]["availableUsd"] = json!(50_000.0);
        assert!(cheaper(&poor, &[], &base, &now(&q), None).is_empty());
        let l = loan(Some(10_000.0), Some(3e6), None, (Some(3000.0), Some(1.0)), 80.0).unwrap();
        assert!(cheaper(&p, &[], &base, &now(&q), Some(&l)).is_empty());
        // Any dollar coin was asked for: there is nothing to compare with.
        assert!(cheaper(&p, &[], &Ask { want: "stable".into(), ..base }, &now(&q), None).is_empty());
    }

    #[test]
    fn another_form_of_bitcoin_is_named() {
        let (p, q) = (pooled(), ask("WBTC", "USDC", 0.0));
        let now = select(&p, &morpho(), &q).0[0].clone();
        let x = cheaper(&p, &morpho(), &q, &now, None);
        assert_eq!((x.len(), text(&x[0]["to"]), text(&x[0]["change"])), (1, "cbBTC", "collateral"));
        assert!(text(&x[0]["text"]).starts_with("With cbBTC as collateral, Aave V3 on Base costs 4.00%, 2.00 points less"));
    }

    #[test]
    fn the_coins_to_pick_from() {
        let c = coin_list(&pooled(), &morpho(), 100_000.0);
        let names = |k: &str| c[k].as_array().unwrap().iter().map(|x| text(&x["symbol"]).to_string()).collect::<Vec<_>>();
        assert_eq!(names("collateral")[0], "BTC");
        assert!(names("collateral").contains(&"ETH".to_string()) && !names("collateral").contains(&"WETH".to_string()));
        assert_eq!((names("borrow")[0].as_str(), names("borrow")[1].as_str()), ("stable", "USDC"));
        assert!(text(&c["collateral"][1]["logo"]).starts_with("/logo/token/"));
        assert_eq!((&c["chains"][0]["name"], &c["chains"][0]["chain"], &c["chains"][0]["markets"]), (&json!("Base"), &json!("8453"), &json!(2)));
    }

    #[test]
    fn wrong_amounts_are_refused() {
        for v in [json!(0), json!(-1), json!(1e20), json!("two")] {
            assert!(positive(json!({ "collateralAmount": v }).as_object().unwrap(), "collateralAmount").is_err(), "{v}");
        }
        assert_eq!(positive(&Map::new(), "collateralAmount").ok().unwrap(), None);
    }

    #[test]
    fn aave_v4_is_built_here_and_says_who_a_stock_is_for() {
        let (nvda, usdc, spoke, hub) = ("0xb20000000000000000000078ee7ce2fE4908108C", "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", "0x17905Db0e4A3514467539956c084180616AE7B8D", "0xa4d5947Eb727A052bae69C593FfC84247EC9864E");
        let market = |chain: i64| json!({ "project": "aave-v4", "chain": "Base", "chainId": chain, "market": "Coinbase Stocks", "id": spoke, "assets": [
            { "symbol": "NVDAc", "address": nvda, "ltv": 0.65, "liqLtv": 0.65, "borrowable": false, "hub": hub, "suppliedUsd": 7e6 },
            { "symbol": "USDC", "address": usdc, "ltv": 0.0, "borrowable": true, "borrowApy": 3.87, "availableUsd": 2e6, "hub": hub }] });
        let ask = Ask { coll: "NVDA".into(), want: "USDC".into(), chain: None, protocol: None, min_usd: 0.0 };
        let (rows, _) = select(&[market(8453)], &[], &ask);
        let r = &rows[0].1;
        assert!(r["canBuild"] == true && r["marketAddress"] == spoke && r["restricted"].as_str().unwrap().contains("not offered to US persons"), "{r}");
        let l = loan(Some(8.0), Some(400.0), None, (Some(136.0), Some(1.0)), 65.0).unwrap();
        let b = l.build(r, "NVDA");
        assert_eq!((&b["tool"], &b["args"]["protocol"], &b["args"]["market"], &b["args"]["supplyToken"], &b["args"]["amount"]), (&json!("build_borrow"), &json!("aave-v4"), &json!(spoke), &json!(nvda), &json!("400")));
        // The same stock on Morpho says the same; a plain coin there says nothing.
        let mut blue = morpho();
        blue[0]["collateralAsset"] = json!({ "address": nvda, "symbol": "NVDAc", "name": "NVIDIA Corporation" });
        assert!(select(&[], &blue, &ask).0[0].1["restricted"].as_str().unwrap().contains("not offered to US persons"));
        assert!(select(&[], &morpho(), &Ask { coll: "cbBTC".into(), ..ask.clone() }).0[0].1["restricted"].is_null());
        // A chain BTB cannot build on keeps the link to Aave's own app.
        let (rows, _) = select(&[market(4217)], &[], &ask);
        assert!(rows[0].1["canBuild"] == false && l.build(&rows[0].1, "NVDA").is_null());
    }
}
