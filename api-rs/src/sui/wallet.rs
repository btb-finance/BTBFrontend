//! What a Sui wallet holds: its coins with dollar values, what it lent and owes on Suilend and NAVI, and its Cetus
//! positions. The answers have the shape of the other chains. A part that could not be read is named, never shown as zero.

use crate::pools::num;
use crate::sui::lend::{account, markets, whole, Health, Project, PROJECTS};
use crate::sui::{balances, cetus, coin, coins, is_sui, prices, tools, CHAIN, CHAIN_ID, SUI};
use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

fn cents(x: f64) -> Value {
    num((x * 100.0).round() / 100.0)
}
fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

struct Coins {
    rows: Vec<Value>,
    unpriced: Vec<Value>,
    hidden: usize,
    usd: f64,
}

/// The wallet's coins that have a price, largest first. Anyone can send a coin with any name, so coins without a price
/// are only counted, and one with a price nobody can sell at is listed apart.
async fn held(http: &reqwest::Client, wallet: &str) -> Result<Coins, String> {
    let all = balances(http, wallet).await?;
    let kinds: Vec<String> = all.iter().map(|h| h.kind.clone()).collect();
    let (px, known) = futures::join!(prices(http, &kinds), tools::known(http));
    let priced: Vec<String> = kinds.iter().filter(|k| px.contains_key(*k)).cloned().collect();
    let meta = coins(http, &priced).await;
    let mut rows = Vec::new();
    for h in &all {
        let (Some(p), Some(c)) = (px.get(&h.kind), meta.get(&h.kind)) else { continue };
        let n = whole(h.total, c.decimals);
        rows.push((h.kind.clone(), n * p, json!({
            "chain": CHAIN, "chainId": CHAIN_ID, "symbol": c.symbol, "name": c.name, "address": h.kind, "amount": crate::sui::lend::text(h.total, c.decimals), "balance": crate::sui::lend::text(h.total, c.decimals),
            "priceUsd": p, "usd": cents(n * p), "verified": h.kind == SUI || known.contains_key(&h.kind),
        })));
    }
    let doubt: Vec<(String, f64)> = rows.iter().filter(|r| r.2["verified"] == false || r.1 > 10_000.0 && r.0 != SUI).map(|r| (r.0.clone(), r.1)).collect();
    let thin = if doubt.is_empty() { HashMap::new() } else { crate::liquidity::thin(http, "sui", &doubt).await };
    let mut out = Coins { rows: vec![], unpriced: vec![], hidden: all.len() - rows.len(), usd: 0.0 };
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (kind, usd, mut r) in rows {
        if let Some(l) = thin.get(&kind.to_lowercase()) {
            r["usd"] = Value::Null;
            r["unpriced"] = json!(crate::liquidity::reason(*l, usd));
            out.unpriced.push(r);
        } else if usd < 0.01 {
            out.hidden += 1;
        } else {
            out.usd += usd;
            out.rows.push(r);
        }
    }
    Ok(out)
}

/// What the wallet lent and owes in one project, or None when it has nothing there.
async fn loans(http: &reqwest::Client, p: Project, wallet: &str) -> Result<Option<Value>, String> {
    let m = markets(http, p).await?;
    let a = account(http, p, wallet, &m).await?;
    if a.deposits.is_empty() && a.debts.is_empty() {
        return Ok(None);
    }
    let line = |(i, raw): &(u64, u64), debt: bool| -> Option<Value> {
        let x = m.iter().find(|x| x.index == *i)?;
        let n = whole(*raw, x.coin.decimals);
        Some(json!({
            "chain": CHAIN, "chainId": CHAIN_ID, "kind": if debt { "debt" } else { "aToken" }, "underlying": { "symbol": x.coin.symbol, "address": x.coin.kind, "amount": n }, "name": format!("{} ({})", x.coin.symbol, if debt { "borrowed" } else { "supplied" }),
            "symbol": x.coin.symbol, "address": x.coin.kind, "amount": crate::sui::lend::text(*raw, x.coin.decimals), "valueUsd": x.price.map(|p| cents(n * p)), "usd": Value::Null,
            "apyPct": cents(if debt { x.borrow_apy } else { x.supply_apy + x.supply_reward }),
        }))
    };
    let lines: Vec<Value> = a.deposits.iter().filter_map(|d| line(d, false)).chain(a.debts.iter().filter_map(|d| line(d, true))).collect();
    let h = Health::of(&a, &m);
    let sum = |kind: &str| lines.iter().filter(|l| l["kind"] == kind).map(|l| f(&l["valueUsd"])).sum::<f64>();
    let (lent, owed) = (sum("aToken"), sum("debt"));
    let factor = h.and_then(|h| h.factor());
    let mut row = json!({
        "chain": CHAIN, "chainId": CHAIN_ID, "kind": "lent", "name": format!("{} account", p.name()), "suppliedUsd": cents(lent), "borrowedUsd": cents(owed), "usd": cents(lent - owed),
        "healthFactor": factor.map(cents), "liquidationDropPct": factor.map(|x| num(((1.0 - 1.0 / x).max(0.0) * 1000.0).round() / 10.0)),
    });
    if h.is_none() {
        row["note"] = json!("The price of a coin in this account is not known now, so its health factor is not known either.");
    }
    if a.others > 0 {
        row["note"] = json!(format!("This wallet has {} more {} account(s) that are not counted here.", a.others, p.name()));
    }
    let mut positions = vec![row];
    positions.extend(lines);
    Ok(Some(json!({ "protocol": p.name(), "slug": p.rates_slug(), "category": "Lending", "usd": cents(lent - owed), "suppliedUsd": cents(lent), "borrowedUsd": cents(owed), "positions": positions })))
}

/// `wallet_portfolio` for a Sui wallet.
pub async fn portfolio(http: &reqwest::Client, wallet: &str) -> Result<Value, String> {
    let (own, lps, lent) = futures::join!(held(http, wallet), cetus::positions(http, wallet), futures::future::join_all(PROJECTS.map(|p| loans(http, p, wallet))));
    let own = own?;
    let mut missing: Vec<String> = Vec::new();
    let (mut total, mut debt, mut kinds) = (0.0, 0.0, Map::new());
    let mut add = |k: &str, v: f64| { let was = kinds.get(k).map_or(0.0, f); kinds.insert(k.into(), cents(was + v)); };
    if own.usd > 0.0 { add("wallet", own.usd); }
    let mut protocols = Vec::new();
    for (p, r) in PROJECTS.iter().zip(lent) {
        match r {
            // Dust with a known price is not shown.
            Ok(Some(g)) if f(&g["suppliedUsd"]) + f(&g["borrowedUsd"]) < 0.01 && g["positions"].as_array().is_some_and(|l| l[1..].iter().all(|x| x["valueUsd"].is_number())) => {}
            Ok(Some(g)) => {
                total += f(&g["suppliedUsd"]);
                debt += f(&g["borrowedUsd"]);
                add("lent", f(&g["suppliedUsd"]));
                protocols.push(g);
            }
            Ok(None) => {}
            Err(_) => missing.push(format!("{} on Sui", p.name())),
        }
    }
    match lps {
        Ok(l) if !l.is_empty() => {
            let rows: Vec<Value> = l.iter().map(|r| json!({ "chain": CHAIN, "chainId": CHAIN_ID, "kind": "lp", "name": format!("{} position ({})", r["pair"].as_str().unwrap_or(""), if r["inRange"] == true { "in range" } else { "out of range" }), "symbol": r["pair"], "usd": r["valueUsd"].as_f64().map(|v| cents(v + f(&r["uncollectedFeesUsd"]))), "detail": r })).collect();
            let usd: f64 = rows.iter().map(|r| f(&r["usd"])).sum();
            total += usd;
            add("lp", usd);
            protocols.push(json!({ "protocol": cetus::DEX, "slug": cetus::PROJECT, "category": "Dexs", "usd": cents(usd), "positions": rows }));
        }
        Ok(_) => {}
        Err(_) => missing.push("Cetus positions on Sui".into()),
    }
    protocols.sort_by(|a, b| f(&b["usd"]).total_cmp(&f(&a["usd"])));
    Ok(json!({
        "wallet": wallet, "chain": CHAIN, "chainId": CHAIN_ID,
        "totalUsd": cents(total), "debtUsd": cents(debt), "walletUsd": cents(own.usd), "netUsd": cents(total - debt + own.usd),
        "byKind": kinds, "protocols": protocols, "walletTokens": own.rows, "notCounted": own.unpriced, "notRead": missing,
        "coverage": { "chain": CHAIN, "protocols": ["Suilend", "NAVI", "Cetus positions in the wallet"], "hiddenTokens": own.hidden, "notReadHereYet": ["Other lending projects and exchanges on Sui", "Staked SUI", "Cetus farms and vaults"] },
        "notes": ["Public on-chain data, read-only. Coins without a price or worth under a cent are not shown: on Sui anyone can send a coin with any name."],
    }))
}

/// `wallet_tokens` for a Sui wallet.
pub async fn tokens(http: &reqwest::Client, wallet: &str, a: &Map<String, Value>) -> Result<Value, ToolError> {
    let own = held(http, wallet).await.map_err(ToolError)?;
    let least = opt_num(a, "minUsd")?.unwrap_or(0.0);
    let search = opt_str(a, "search")?.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let same = search.as_deref().and_then(crate::sui::coin_type);
    let list: Vec<Value> = own.rows.into_iter().filter(|t| f(&t["usd"]) >= least)
        .filter(|t| search.as_ref().is_none_or(|q| ["symbol", "name", "address"].iter().any(|k| t[*k].as_str().is_some_and(|v| v.to_lowercase().contains(q))) || same.as_deref() == t["address"].as_str()))
        .collect();
    Ok(json!({ "wallet": wallet, "chain": CHAIN, "chainId": CHAIN_ID, "totalUsd": cents(list.iter().map(|t| f(&t["usd"])).sum()), "tokens": list, "hiddenTokens": own.hidden, "notCounted": own.unpriced, "notes": ["Coins without a price or worth under a cent are not shown: on Sui anyone can send a coin with any name."] }))
}

/// `token_balance` on Sui: SUI, the symbol of a coin BTB knows, or any coin type.
pub async fn one(http: &reqwest::Client, wallet: &str, token: &str) -> Result<Value, ToolError> {
    let kind = tools::resolve(http, token).await?;
    let (c, own, px) = futures::join!(coin(http, &kind), crate::sui::purse_total(http, wallet, &kind), prices(http, std::slice::from_ref(&kind)));
    let c = c.map_err(ToolError)?.ok_or_else(|| ToolError(format!("{kind} is not a coin on Sui.")))?;
    let n = own.map_err(ToolError)?;
    Ok(json!({ "wallet": wallet, "chain": CHAIN, "chainId": CHAIN_ID, "token": { "address": c.kind, "symbol": c.symbol, "name": c.name, "decimals": c.decimals }, "balance": crate::sui::lend::text(n, c.decimals), "usd": px.get(&kind).map(|p| cents(p * whole(n, c.decimals))) }))
}

/// What a wallet has of a coin and how much of it can be spent, SUI for the network fee kept back: for the pages.
pub async fn spendable(http: &reqwest::Client, wallet: &str, kind: &str) -> Option<(String, String)> {
    let (c, n) = futures::join!(coin(http, kind), crate::sui::purse_total(http, wallet, kind));
    let (c, n) = (c.ok()??, n.ok()?);
    let max = if c.kind == SUI { n.saturating_sub(crate::sui::SUI_KEEP) } else { n };
    Some((crate::sui::lend::text(n, c.decimals), crate::sui::lend::text(max, c.decimals)))
}

/// One deposit as the withdraw panel needs it. With a loan the panel says so: `build_withdraw` decides what may leave.
pub async fn deposit(http: &reqwest::Client, wallet: &str, protocol: &str, token: &str) -> Result<Value, ToolError> {
    let p = Project::parse(protocol).ok_or_else(|| bad("protocol on Sui must be \"suilend\" or \"navi\""))?;
    let g = loans(http, p, wallet).await.map_err(ToolError)?;
    let kind = crate::sui::coin_type(token);
    let row = g.as_ref().and_then(|g| g["positions"].as_array()?.iter().find(|r| r["kind"] == "aToken" && r["address"].as_str() == kind.as_deref()).cloned());
    let row = row.ok_or_else(|| ToolError(format!("This wallet has no deposit of this coin on {}.", p.name())))?;
    let debt = g.is_some_and(|g| f(&g["borrowedUsd"]) > 0.0);
    Ok(json!({
        "token": { "symbol": row["symbol"], "address": row["address"] }, "vaultName": format!("{} on {}", row["symbol"].as_str().unwrap_or(""), p.name()),
        "position": { "suppliedNow": row["amount"], "withdrawableNow": row["amount"] },
        "warnings": if debt { json!([format!("This wallet also has a loan on {}. A part of the deposit has to stay as long as it is open.", p.name())]) } else { json!([]) },
    }))
}

/// `loan_health` for a Sui wallet: each account with its health factor and how far the collateral may fall.
pub async fn health(http: &reqwest::Client, wallet: &str, only: Option<Project>) -> Result<Value, ToolError> {
    let which: Vec<Project> = PROJECTS.into_iter().filter(|p| only.is_none_or(|o| o == *p)).collect();
    let read = futures::future::join_all(which.clone().into_iter().map(|p| loans(http, p, wallet))).await;
    let mut missing = Vec::new();
    let mut list = Vec::new();
    for (p, r) in which.iter().zip(read) {
        match r {
            Ok(Some(g)) => {
                let acc = &g["positions"][0];
                let hf = acc["healthFactor"].as_f64();
                let state = match hf { _ if f(&acc["borrowedUsd"]) == 0.0 => "no debt", None => "not known", Some(x) if x < 1.1 => "danger", Some(x) if x < 1.5 => "careful", Some(_) => "safe" };
                list.push(json!({ "protocol": p.name(), "suppliedUsd": acc["suppliedUsd"], "borrowedUsd": acc["borrowedUsd"], "healthFactor": hf, "state": state, "collateralDropToLiquidationPct": acc["liquidationDropPct"], "note": acc["note"], "assets": g["positions"].as_array().map(|x| x[1..].to_vec()) }));
            }
            Ok(None) => {}
            Err(_) => missing.push(p.name()),
        }
    }
    if list.is_empty() && missing.len() == which.len() {
        return Err(ToolError("Suilend and NAVI could not be read now. Try again in a moment.".into()));
    }
    Ok(json!({ "wallet": wallet, "chain": CHAIN, "chainId": CHAIN_ID, "loans": list, "notRead": missing, "note": "Health factor: collateral at each coin's limit divided by the debt. Under 1 the collateral can be sold. Repay with build_repay, chain sui. Not financial advice." }))
}

/// `wallet_overview` for a Sui wallet, in the shape of the other chains.
pub async fn overview(http: &reqwest::Client, wallet: &str) -> Result<Value, ToolError> {
    let p = portfolio(http, wallet).await.map_err(ToolError)?;
    let (gross, debt, own) = (f(&p["totalUsd"]), f(&p["debtUsd"]), f(&p["walletUsd"]));
    let groups = p["protocols"].as_array().cloned().unwrap_or_default();
    let (lps, apps): (Vec<Value>, Vec<Value>) = groups.into_iter().partition(|g| g["slug"] == cetus::PROJECT);
    let lp_usd: f64 = lps.iter().map(|g| f(&g["usd"])).sum();
    let lps: Vec<Value> = lps.iter().flat_map(|g| g["positions"].as_array().cloned().unwrap_or_default()).map(|x| x["detail"].clone()).collect();
    let mut warnings = Vec::new();
    for l in lps.iter().filter(|l| l["inRange"] == false && f(&l["valueUsd"]) >= 5.0) {
        warnings.push(json!({ "severity": "info", "type": "lp_out_of_range", "chain": CHAIN, "chainId": CHAIN_ID, "dex": l["dex"], "pair": l["pair"], "tokenId": l["tokenId"], "valueUsd": l["valueUsd"], "usd": l["valueUsd"], "manageLink": format!("/lp/sui/{}", l["tokenId"].as_str().unwrap_or("")),
            "message": format!("{} {} position is out of range and earns no fees.", l["dex"].as_str().unwrap_or(""), l["pair"].as_str().unwrap_or("")) }));
    }
    for (g, a) in apps.iter().map(|g| (g, &g["positions"][0])) {
        if let Some(h) = a["healthFactor"].as_f64().filter(|h| *h < 1.5) {
            warnings.push(json!({ "severity": if h < 1.1 { "danger" } else { "warning" }, "type": "aave_health", "protocol": g["protocol"], "chain": CHAIN, "chainId": CHAIN_ID, "healthFactor": h, "borrowedUsd": a["borrowedUsd"], "suppliedUsd": a["suppliedUsd"],
                "message": format!("{} on Sui: health factor {h:.2}. Below 1 the collateral can be sold. Repay some of the loan or add collateral.", g["protocol"].as_str().unwrap_or("")) }));
        }
    }
    let all = gross + own;
    let share = |x: f64| if all > 0.0 { cents(x / all * 100.0) } else { json!(0.0) };
    let mut o = json!({
        "wallet": wallet, "chain": CHAIN, "chainId": CHAIN_ID, "headline": "", "netWorthUsd": cents(all - debt),
        "change24hUsd": Value::Null, "change24hPct": Value::Null, "blendedApyPct": Value::Null, "movedMostToday": Value::Null,
        "breakdown": { "protocolsUsd": cents((gross - lp_usd).max(0.0)), "debtUsd": cents(debt), "liquidityPoolsUsd": cents(lp_usd), "defiUsd": cents(gross), "walletUsd": cents(own), "walletSharePct": share(own), "defiSharePct": share(gross), "borrowedSharePct": share(debt) },
        "warnings": warnings, "opportunities": [],
        "holdings": { "liquidityPools": lps, "protocols": apps, "walletTokens": p["walletTokens"] },
        "notRead": p["notRead"], "sources": { "sui": if p["notRead"].as_array().is_some_and(|l| l.is_empty()) { json!("ok") } else { json!("partial") } },
        "howToAct": "On Sui BTB builds lending and loans on Suilend and NAVI (build_lend, build_withdraw, build_borrow, build_repay) and Cetus positions (build_add_liquidity, build_manage_position). Not financial advice.",
    });
    crate::overview::split(&mut o);
    o["headline"] = json!(crate::overview::headline(&o));
    Ok(o)
}

/// The Sui wallet a call is about: its `wallet` or `address`, when it is a Sui address or the chain is Sui.
pub fn of(a: &Map<String, Value>) -> Option<Result<String, ToolError>> {
    let text = |k: &str| a.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let w = text("wallet").or_else(|| text("address"));
    let chain = text("chain").or_else(|| text("chains")).map(is_sui);
    match (chain, w.and_then(crate::sui::address)) {
        (Some(false), _) | (None, None) => None,
        (_, Some(w)) => Some(Ok(w)),
        (Some(true), None) => Some(Err(match w {
            Some(_) => bad("on Sui the wallet must be a Sui address: 0x and 64 letters or digits. An Ethereum address (40) or a Solana address is not one"),
            None => bad("wallet is required"),
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_of_one_chain_is_never_taken_for_another() {
        let sui = format!("0x{}", "aB".repeat(32));
        let evm = "0x52908400098527886E0F7030069857D2E4169EE7";
        let sol = "JUPhop9E8ZfdJ5FNHhxQt4uAih822Vs4QpqsWcewFbq";
        let go = |v: Value| of(v.as_object().unwrap());
        assert_eq!(go(json!({ "wallet": sui })).unwrap().ok(), Some(sui.to_lowercase()));
        assert_eq!(go(json!({ "address": sui, "chain": "Sui" })).unwrap().ok(), Some(sui.to_lowercase()));
        assert!(go(json!({ "wallet": evm })).is_none() && go(json!({ "wallet": sol })).is_none() && go(json!({})).is_none());
        // The chain says Sui and the wallet is not one: refused, not guessed. Another chain with a Sui wallet is not ours.
        assert!(go(json!({ "wallet": evm, "chain": "sui" })).unwrap().is_err() && go(json!({ "wallet": sol, "chain": "sui" })).unwrap().is_err());
        assert!(go(json!({ "wallet": sui, "chain": "base" })).is_none());
        assert!(!crate::solana::is_address(&sui) && !crate::sui::is_address(evm) && !crate::sui::is_address(sol));
    }
}
