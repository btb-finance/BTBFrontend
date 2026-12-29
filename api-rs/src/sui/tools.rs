//! Which calls of the existing tools are about Sui, and what they answer. Everything else goes on as before.

use crate::sui::{cetus, coin, coin_type, coins, is_sui, lend, link, prices, wallet, Coin, CHAIN, CHAIN_ID, SUI};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Coins BTB knows on Sui: those of the lending markets and of the listed pools, by type. Read again every half hour.
pub async fn known(http: &reqwest::Client) -> HashMap<String, Coin> {
    static KEPT: Mutex<Option<(Instant, HashMap<String, Coin>)>> = Mutex::new(None);
    let last = KEPT.lock().unwrap().clone();
    if let Some((at, m)) = &last && at.elapsed() < Duration::from_mins(30) {
        return with_listed(m.clone());
    }
    let read = futures::future::join_all(lend::PROJECTS.map(|p| lend::markets(http, p))).await;
    let whole = read.iter().all(Result::is_ok);
    let m: HashMap<String, Coin> = read.into_iter().flatten().flatten().map(|x| (x.coin.kind.clone(), x.coin)).collect();
    // A read that failed does not replace a full list.
    if whole || last.is_none() {
        if !m.is_empty() {
            let at = if whole { Instant::now() } else { Instant::now().checked_sub(Duration::from_mins(28)).unwrap_or_else(Instant::now) };
            *KEPT.lock().unwrap() = Some((at, m.clone()));
        }
        return with_listed(m);
    }
    with_listed(last.map(|l| l.1).unwrap_or_default())
}
fn with_listed(mut m: HashMap<String, Coin>) -> HashMap<String, Coin> {
    for (kind, (symbol, icon)) in cetus::listed() {
        // Decimals 0 here: whoever counts with them reads the coin itself.
        m.entry(kind.clone()).or_insert(Coin { kind, name: symbol.clone(), symbol, decimals: 0, icon: Some(icon).filter(|i| !i.is_empty()) });
    }
    m
}

/// A coin a person means: SUI, a type, or the symbol of a coin BTB knows. One symbol with several coins is asked back.
pub async fn resolve(http: &reqwest::Client, token: &str) -> Result<String, ToolError> {
    let t = token.trim();
    if t.eq_ignore_ascii_case("sui") || t.eq_ignore_ascii_case("native") {
        return Ok(SUI.into());
    }
    if let Some(k) = coin_type(t) {
        return Ok(k);
    }
    let all = known(http).await;
    let mut hits: Vec<&Coin> = all.values().filter(|c| c.symbol.eq_ignore_ascii_case(t)).collect();
    hits.sort_by(|a, b| a.kind.cmp(&b.kind));
    match hits[..] {
        [c] => Ok(c.kind.clone()),
        [] => Err(ToolError(format!("BTB does not know a coin called {t} on Sui. Give its coin type, such as {SUI}."))),
        _ => Err(ToolError(format!("More than one coin is called {t} on Sui. Give the coin type: {}.", hits.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>().join(" or ")))),
    }
}

/// The picture of a coin BTB knows: (name of the saved file, address of the picture).
pub async fn picture(http: &reqwest::Client, kind: &str) -> Option<(String, String)> {
    let kind = coin_type(kind)?;
    if kind == SUI {
        return Some(("t_sui_0".into(), "https://icons.llamao.fi/icons/chains/rsz_sui?w=64&h=64".into()));
    }
    let url = match cetus::listed().remove(&kind).map(|x| x.1).filter(|u| !u.is_empty()) {
        Some(u) => u,
        None => known(http).await.remove(&kind)?.icon?,
    };
    use sha2::Digest;
    let h = sha2::Sha256::digest(kind.as_bytes());
    Some((format!("t_sui_{}", h.iter().take(12).map(|b| format!("{b:02x}")).collect::<String>()), url))
}

async fn find_token(http: &reqwest::Client, q: &str) -> Result<Value, ToolError> {
    let q = q.trim().trim_start_matches('$');
    if q.is_empty() {
        return Err(bad("query is required"));
    }
    let known = known(http).await;
    let mut kinds: Vec<String> = match coin_type(q) {
        Some(k) => vec![k],
        None => known.values().filter(|c| c.symbol.eq_ignore_ascii_case(q)).map(|c| c.kind.clone()).collect(),
    };
    if q.eq_ignore_ascii_case("sui") && !kinds.iter().any(|k| k == SUI) {
        kinds.push(SUI.into());
    }
    kinds.sort();
    let (meta, px) = futures::join!(coins(http, &kinds), prices(http, &kinds));
    let list: Vec<Value> = kinds.iter().filter_map(|k| {
        let c = meta.get(k)?;
        let ok = k == SUI || known.contains_key(k);
        Some(json!({ "address": k, "symbol": c.symbol, "name": c.name, "decimals": c.decimals, "priceUsd": px.get(k), "verified": ok, "logo": ok.then(|| crate::sui::logo(k)) }))
    }).collect();
    let note = if list.is_empty() { format!("BTB does not know a coin called \"{q}\" on Sui. Ask for its coin type, such as {SUI}.") } else { "On Sui anyone can make a coin with a known name: always use the coin type. Verified means BTB's lending or pool lists have this exact type.".into() };
    Ok(json!({ "query": q, "chain": CHAIN, "chainId": CHAIN_ID, "chains": if list.is_empty() { json!([]) } else { json!([{ "chain": "sui", "chainId": CHAIN_ID, "tokens": list }]) }, "tokens": list, "note": note }))
}

async fn price(http: &reqwest::Client, token: &str) -> Result<Value, ToolError> {
    let kind = resolve(http, token).await?;
    let (c, px) = futures::join!(coin(http, &kind), prices(http, std::slice::from_ref(&kind)));
    let c = c.map_err(ToolError)?.ok_or_else(|| ToolError(format!("{kind} is not a coin on Sui.")))?;
    let p = px.get(&kind).ok_or_else(|| ToolError(format!("The price of {} on Sui is not known.", c.symbol)))?;
    Ok(json!({ "symbol": c.symbol, "market": "crypto", "currency": "USD", "priceUsd": p, "best": { "chain": CHAIN, "chainId": CHAIN_ID, "token": kind, "symbol": c.symbol, "priceUsd": p, "from": { "source": "DefiLlama" } }, "otherChains": [], "how": "DefiLlama's price for this exact coin type, at most a few minutes old." }))
}

/// "sui:0x..." or a pool's id with chain sui; also a bare id that is in BTB's list as a Sui pool.
fn pool_id(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Option<(String, bool)> {
    let p = a.get("pool")?.as_str()?.trim();
    let chain = a.get("chain").and_then(|c| c.as_str());
    let (c, id) = match p.split_once(':') { Some((c, i)) if !i.starts_with(':') => (Some(c), i), _ => (chain, p) };
    let id = crate::sui::address(id)?;
    let listed = ctx.snap.pools.iter().any(|x| x.chain == CHAIN && x.id.eq_ignore_ascii_case(&id));
    match c { Some(c) => is_sui(c).then_some((id, listed)), None => listed.then_some((id, true)) }
}

/// What the tools with a Sui side say about it, and the wallet and protocol they take there. Done here in one place, so
/// the definitions of the other chains stay as they are.
pub fn widen(defs: &mut [Value]) {
    const LOANS: &str = " On Sui (chain \"sui\", a Sui wallet) it is Suilend, or NAVI with protocol \"navi\": one transaction, dry run, signed on BTB's page with a Sui wallet.";
    for d in defs {
        let name = d["name"].as_str().unwrap_or("").to_string();
        let more = match name.as_str() {
            "build_lend" | "build_withdraw" | "build_borrow" | "build_repay" => LOANS,
            "loan_health" => " A Sui address reads its Suilend and NAVI accounts.",
            "build_add_liquidity" => " On Sui (a pool key sui:0x...): Cetus concentrated pools, both coins from the wallet.",
            "build_manage_position" => " On Sui: collect, remove and close for Cetus positions in the wallet.",
            "position_details" | "wallet_positions" => " A Sui address reads its Cetus positions.",
            "wallet_overview" | "wallet_portfolio" => " A Sui address reads its coins, Suilend, NAVI and Cetus positions.",
            "wallet_tokens" | "token_balance" | "tx_status" | "price" => " Sui works too (chain \"sui\").",
            "find_token" => " With chain \"sui\" it answers coin types (0x2::sui::SUI) of coins BTB's lending and pool lists have.",
            _ => continue,
        };
        if let Some(t) = d["description"].as_str() {
            d["description"] = json!(format!("{t}{more}"));
        }
        let Some(p) = d.pointer_mut("/inputSchema/properties").and_then(Value::as_object_mut) else { continue };
        for k in ["wallet", "address"] {
            let Some(w) = p.get_mut(k) else { continue };
            // A pattern of the first form only grows by the 64 digit form.
            if let Some(x) = w["pattern"].as_str().filter(|x| x.contains("0x[0-9a-fA-F]{40}")) {
                w["pattern"] = json!(x.replace("0x[0-9a-fA-F]{40}", "0x([0-9a-fA-F]{40}|[0-9a-fA-F]{64})"));
            }
        }
        if more == LOANS || name == "loan_health" {
            let e = p.entry("protocol").or_insert_with(|| json!({ "type": "string", "enum": [], "description": "" }));
            if let Some(l) = e["enum"].as_array_mut() {
                l.extend([json!("suilend"), json!("navi")]);
            }
            let t = format!("{} On Sui: suilend (default) or navi.", e["description"].as_str().unwrap_or(""));
            e["description"] = json!(t.trim());
        }
    }
}

/// Tools that have no Sui side yet, with what they would do.
const NOT_YET: [(&str, &str); 14] = [
    ("quote_swap", "swaps"), ("build_swap", "swaps"), ("build_bridge", "bridges"), ("quote_bridge", "bridges"), ("build_zap_liquidity", "deposits from another coin"), ("build_bridge_and_zap", "bridges"),
    ("build_send", "sending"), ("build_bundle", "several actions in one"), ("build_auto_manage", "auto rebalance"), ("wallet_activity", "a wallet's history"), ("wallet_pnl", "profit and loss"),
    ("wallet_approvals", "approvals (Sui has none)"), ("quick_token_check", "coin safety checks"), ("token_safety", "coin safety checks"),
];

/// The answer when a call is about Sui, or None for every other call.
pub async fn tool(name: &str, a: &Map<String, Value>, ctx: &Ctx<'_>) -> Option<Result<Value, ToolError>> {
    let http = ctx.http;
    let text = |k: &str| opt_str(a, k).ok().flatten().unwrap_or_default();
    let on_sui = a.get("chain").is_some_and(|_| lend::is_for_sui(a));
    let no_chain = text("chain").trim().is_empty();
    match name {
        "wallet_tokens" | "wallet_positions" | "wallet_portfolio" | "wallet_overview" | "token_balance" | "loan_health" | "position_details" | "build_manage_position" => {
            let w = match wallet::of(a)? { Ok(w) => w, Err(e) => return Some(Err(e)) };
            Some(match name {
                "wallet_tokens" => wallet::tokens(http, &w, a).await,
                "wallet_positions" => cetus::positions_tool(http, &w).await.map_err(ToolError),
                "wallet_portfolio" => wallet::portfolio(http, &w).await.map_err(ToolError),
                "wallet_overview" => wallet::overview(http, &w).await,
                "token_balance" => match opt_str(a, "token") { Ok(Some(t)) => wallet::one(http, &w, &t).await, _ => Err(bad("token is required")) },
                "position_details" => cetus::details(http, a).await,
                "build_manage_position" => cetus::build_manage(http, a).await,
                _ => match opt_str(a, "protocol") {
                    Ok(Some(p)) if lend::Project::parse(&p).is_none() => Err(bad("protocol on Sui must be \"suilend\" or \"navi\"")),
                    p => wallet::health(http, &w, p.ok().flatten().and_then(|p| lend::Project::parse(&p))).await,
                },
            })
        }
        "build_lend" | "build_withdraw" | "build_borrow" | "build_repay" => {
            if !lend::is_for_sui(a) {
                // Never lend in another protocol than the one that was asked for.
                return opt_str(a, "protocol").ok().flatten().filter(|p| lend::Project::parse(p).is_some()).map(|_| Err(bad("suilend and navi are on Sui only: give chain \"sui\" and a Sui wallet")));
            }
            let act = match name { "build_lend" => lend::Action::Supply, "build_withdraw" => lend::Action::Withdraw, "build_borrow" => lend::Action::Borrow, _ => lend::Action::Repay };
            Some(lend::build(http, a, act).await)
        }
        "build_add_liquidity" | "pool_price" => {
            let Some((id, listed)) = pool_id(a, ctx) else {
                return on_sui.then(|| Err(bad("pool must be a Cetus pool on Sui: its key from search_pools (sui:0x...) or its id")));
            };
            Some(if name == "pool_price" { cetus::pool_price(http, &id).await.map_err(ToolError) } else { cetus::build_add(http, a, &id, listed).await })
        }
        "find_token" if on_sui || (no_chain && coin_type(&text("query")).is_some()) => Some(find_token(http, &text("query")).await),
        "price" | "token_price" => {
            let t = Some(text("symbol")).filter(|s| !s.is_empty()).unwrap_or_else(|| text("token"));
            (on_sui || (no_chain && (coin_type(&t).is_some() || t.trim().eq_ignore_ascii_case("sui")))).then_some(())?;
            Some(price(http, &t).await)
        }
        "tx_status" if on_sui || (no_chain && link::is_digest(text("hash").trim())) => Some(link::tx_status(http, text("hash").trim()).await.map_err(ToolError)),
        _ => {
            let (_, what) = NOT_YET.iter().find(|(n, _)| *n == name)?;
            let either = ["chain", "fromChain", "toChain"].iter().any(|k| is_sui(&text(k))) || matches!(wallet::of(a), Some(Ok(_)));
            either.then(|| Err(ToolError(format!("BTB does not do this on Sui yet: {what}. On Sui it reads wallets, builds lending and loans on Suilend and NAVI, and Cetus pool positions."))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_definitions_take_a_sui_wallet_and_still_the_others() {
        let all = crate::tools::legacy_definitions();
        let get = |n: &str| all.iter().find(|d| d["name"] == n).unwrap_or_else(|| panic!("{n}"));
        let sui = format!("0x{}", "ab".repeat(32));
        for (tool, key) in [("build_lend", "wallet"), ("build_withdraw", "wallet"), ("build_borrow", "wallet"), ("build_repay", "wallet"), ("loan_health", "wallet"), ("build_add_liquidity", "wallet"), ("build_manage_position", "wallet"), ("position_details", "wallet"), ("wallet_overview", "wallet"), ("wallet_portfolio", "wallet"), ("wallet_positions", "address")] {
            let p = get(tool)["inputSchema"]["properties"][key]["pattern"].as_str().unwrap_or_else(|| panic!("{tool}"));
            let r = regex::Regex::new(p).unwrap();
            assert!(r.is_match(&sui) && r.is_match("0x52908400098527886E0F7030069857D2E4169EE7"), "{tool} {p}");
            assert!(!r.is_match(&sui[..60]) && !r.is_match(&format!("{sui}00")), "{tool} {p}");
            assert!(get(tool)["description"].as_str().unwrap().contains("Sui"), "{tool}");
        }
        assert!(get("build_lend")["inputSchema"]["properties"]["protocol"]["enum"].as_array().unwrap().contains(&json!("aave-v4")));
        assert!(get("build_repay")["inputSchema"]["properties"]["protocol"]["enum"].as_array().unwrap().contains(&json!("navi")));
        // A tool without a Sui side keeps its own rule.
        assert!(!get("build_vault_deposit")["inputSchema"]["properties"]["wallet"]["pattern"].as_str().unwrap().contains("64"));
    }
}
