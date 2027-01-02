//! wallet_overview: one call that tells a person (or the agent helping them) where they stand and what to do.
//! Net worth across protocols, liquidity pools and the wallet itself (counted once), warnings that need attention
//! (health factor of loans, pools out of range), and money that could earn more (idle stablecoins, vaults well below
//! the best rate on their chain), each with the exact build tool and arguments to act on it.

use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const STABLES: &[&str] = &["USDC", "USDT", "USDG", "DAI", "USDS", "USDE", "PYUSD", "USDC.E", "USDBC", "FDUSD", "RLUSD", "USDT0"];
const HF_WARN: f64 = 1.5;
const HF_DANGER: f64 = 1.15;

pub(crate) fn is_stable(s: &str) -> bool {
    STABLES.contains(&s.to_uppercase().as_str())
}
/// Whether auto-management is switched on for a position (wallet_positions reports it as an object, or null).
fn auto_on(p: &Value) -> bool {
    p["autoManaged"].as_bool() == Some(true) || (p["autoManaged"].is_object() && p["autoManaged"]["active"].as_bool() != Some(false))
}
fn f(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
}
/// A token balance as a person reads it: "48.537246995308665046" is "48.54". The exact one stays in `amount`.
fn readable(balance: &str) -> String {
    match balance.parse::<f64>() {
        Ok(x) if x >= 1.0 => format!("{x:.2}").trim_end_matches('0').trim_end_matches('.').to_string(),
        Ok(x) if x > 0.0 => format!("{x:.6}").trim_end_matches('0').trim_end_matches('.').to_string(),
        _ => balance.to_string(),
    }
}

fn r2(x: f64) -> Value {
    crate::pools::num((x * 100.0).round() / 100.0)
}
pub(crate) fn money(x: f64) -> String {
    if x.abs() >= 1000.0 {
        let s = format!("{:.0}", x.abs());
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        format!("{}${out}", if x < 0.0 { "-" } else { "" })
    } else {
        format!("{}${:.2}", if x < 0.0 { "-" } else { "" }, x.abs())
    }
}

/// Markets a build tool can deposit into: Morpho vaults (build_vault_deposit) and Aave V3 (build_lend).
fn actionable(m: &Value) -> bool {
    let kind = m["kind"].as_str().unwrap_or("");
    let p = m["protocol"].as_str().unwrap_or("").to_lowercase();
    (kind == "vault" && p.contains("morpho")) || (kind == "lend" && p.starts_with("aave v3"))
}
/// The rate to compare on: the 7-day average when known (one-day rates jump), plus rewards.
fn apy(m: &Value) -> f64 {
    let base = m["apy7dPct"].as_f64().unwrap_or_else(|| f(&m["baseApyPct"]));
    base + f(&m["rewardApyPct"])
}
/// The rate right now, the same number yield compare shows.
fn now_apy(m: &Value) -> f64 {
    m["totalApyPct"].as_f64().unwrap_or_else(|| f(&m["baseApyPct"]) + f(&m["rewardApyPct"]))
}
/// "9.55% now, 8.80% on its 7 day average"; one number when they are the same.
fn rate_words(m: &Value) -> String {
    let (now, week) = (now_apy(m), apy(m));
    if (now - week).abs() < 0.05 { format!("{now:.2}%") } else { format!("{now:.2}% now, {week:.2}% on its 7 day average") }
}
/// What a swap into the dollar coin of the chain costs and what is left of the first year: (fee, gain after the fee).
fn after_swap(usd: f64, rate: f64) -> (f64, f64) {
    let fee = usd * crate::swap::BTB_SWAP_FEE_BPS as f64 / 10_000.0;
    (fee, (usd - fee) * rate / 100.0 - fee)
}
/// Older bridged dollars that few places take, next to the chain's own USDC.
fn bridged_usdc(sym: &str) -> bool {
    ["USDC.E", "USDBC"].contains(&sym.to_uppercase().as_str())
}
/// A market can take this amount without becoming most of its own deposits (at most 10% of its TVL).
fn fits(m: &Value, usd: f64) -> bool {
    f(&m["tvlUsd"]) >= usd * 10.0
}
fn market_brief(m: &Value) -> Value {
    json!({ "name": m["name"], "protocol": m["protocol"], "kind": m["kind"], "address": m["address"], "apyPct": r2(now_apy(m)), "steadyApyPct": r2(apy(m)), "apy7dPct": m["apy7dPct"], "tvlUsd": m["tvlUsd"] })
}

async fn best_for(ctx: &Ctx<'_>, token: &str, chain: i64) -> Vec<Value> {
    let mut a = Map::new();
    a.insert("token".into(), json!(token));
    a.insert("chain".into(), json!(chain.to_string()));
    a.insert("kinds".into(), json!(["vault", "lend"]));
    a.insert("minTvlUsd".into(), json!(1_000_000));
    a.insert("limit".into(), json!(15));
    crate::yields::compare(&a, ctx).await.ok().and_then(|r| r["markets"].as_array().cloned()).unwrap_or_default()
}

fn llama_chain(chain_id: i64) -> Option<&'static str> {
    match chain_id {
        1 => Some("ethereum"),
        10 => Some("optimism"),
        56 => Some("bsc"),
        100 => Some("xdai"),
        137 => Some("polygon"),
        8453 => Some("base"),
        42161 => Some("arbitrum"),
        43114 => Some("avax"),
        59144 => Some("linea"),
        534352 => Some("scroll"),
        146 => Some("sonic"),
        _ => None,
    }
}

/// Fetch 24h % price change for a list of (chain_id, address) pairs via DefiLlama in one call.
async fn fetch_change_24h(http: &reqwest::Client, tokens: &[Value]) -> HashMap<(i64, String), f64> {
    let mut keys: Vec<(i64, String, String)> = Vec::new();
    let mut seen: HashSet<(i64, String)> = HashSet::new();
    for t in tokens.iter().take(40) {
        let cid = t["chainId"].as_i64().unwrap_or(0);
        let addr = t["address"].as_str().unwrap_or("").to_lowercase();
        let sym = t["symbol"].as_str().unwrap_or("");
        if addr.is_empty() || is_stable(sym) || !seen.insert((cid, addr.clone())) {
            continue;
        }
        if let Some(lc) = llama_chain(cid) {
            let llama_key = if addr == "native" || addr == "0x0000000000000000000000000000000000000000" {
                match cid {
                    56 => "coingecko:binancecoin".to_string(),
                    137 => "coingecko:polygon-ecosystem-token".to_string(),
                    100 => "coingecko:xdai".to_string(),
                    43114 => "coingecko:avalanche-2".to_string(),
                    _ => "coingecko:ethereum".to_string(),
                }
            } else {
                format!("{lc}:{addr}")
            };
            keys.push((cid, addr, llama_key));
        }
    }
    let mut out = HashMap::new();
    if keys.is_empty() {
        return out;
    }
    let joined: String = keys.iter().map(|(_, _, k)| k.as_str()).collect::<Vec<_>>().join(",");
    let url = format!("https://coins.llama.fi/percentage/{joined}");
    if let Ok(resp) = http.get(&url).timeout(Duration::from_secs(5)).send().await {
        if let Ok(v) = resp.json::<Value>().await {
            if let Some(coins) = v["coins"].as_object() {
                for (cid, addr, lk) in keys {
                    if let Some(pct) = coins.get(&lk).and_then(|x| x.as_f64()) {
                        if pct.is_finite() {
                            out.insert((cid, addr), (pct * 100.0).round() / 100.0);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Extract an estimated APY % from a protocol position JSON object (if reported).
fn position_apy(p: &Value) -> Option<f64> {
    for k in ["apyPct", "apy", "aprPct", "apr", "supplyApyPct", "stakingApyPct", "impliedApyPct"] {
        if let Some(v) = p.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x >= 0.0) {
            return Some(v);
        }
    }
    if let Some(d) = p.get("detail") {
        for k in ["apyPct", "apy", "aprPct", "apr"] {
            if let Some(v) = d.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x >= 0.0) {
                return Some(v);
            }
        }
    }
    None
}

/// What each part of the wallet read could not reach, in words. An empty list is the only thing that means "all read".
fn gaps(portfolio: &Value, tokens: &Value, positions: &Value) -> [Vec<String>; 3] {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let words = |v: &Value| v.as_str().map(String::from).unwrap_or_else(|| list(v).iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "));
    [
        list(&portfolio["coverage"]["chainsFailed"]).iter().map(|c| format!("{} protocols ({})", c["chain"].as_str().unwrap_or("A chain's"), words(&c["notRead"])))
            // A Solana wallet names them in one list; what the pool list says too is said once.
            .chain(list(&portfolio["notRead"]).iter().filter(|x| !list(&positions["notRead"]).contains(x)).filter_map(|x| x.as_str().map(String::from))).collect(),
        list(&tokens["chainsRead"]).iter().filter(|c| !c["partial"].is_null()).map(|c| format!("{} wallet tokens ({})", c["chain"].as_str().unwrap_or("A chain's"), words(&c["partial"]))).collect(),
        list(&positions["notRead"]).iter().filter_map(|x| x.as_str().map(String::from)).collect(),
    ]
}

/// The attention part of the headline. "Nothing needs attention" is only said when everything was read.
fn attention(danger: usize, warnings: usize, not_read: &[String]) -> String {
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let mut out = if danger > 0 { format!("{danger} urgent warning{}. ", s(danger)) } else if warnings > 0 { format!("{warnings} thing{} to look at. ", s(warnings)) } else if not_read.is_empty() { "Nothing needs attention. ".into() } else { String::new() };
    if !not_read.is_empty() {
        let more = not_read.len().saturating_sub(3);
        out.push_str(&format!("Not everything could be read, so this may be incomplete: {}{}. ", not_read[..not_read.len().min(3)].join("; "), if more > 0 { format!(" and {more} more") } else { String::new() }));
    }
    out
}

/// A network's name as people write it: some reads carry the short lower case one.
pub fn chain_name(c: &str) -> String {
    match c.to_lowercase().as_str() {
        "bsc" | "bnb" | "bnb chain" => "BNB Chain".into(),
        "robinhood" | "robinhood chain" => "Robinhood Chain".into(),
        "hyperevm" => "HyperEVM".into(),
        "xlayer" | "x-layer" => "X Layer".into(),
        "morph-l2" => "Morph".into(),
        "the-open-network" => "TON".into(),
        _ => c.chars().take(1).flat_map(char::to_uppercase).chain(c.chars().skip(1)).collect(),
    }
}

/// The warning of a pool position that earns nothing at the price it has now.
pub(crate) fn lp_warning(p: &Value) -> Option<Value> {
    let usd = f(&p["valueUsd"]);
    let text = |k: &str| p[k].as_str().unwrap_or("");
    let mut w = json!({ "severity": "info", "type": "", "chain": p["chain"], "dex": p["dex"], "pair": p["pair"], "tokenId": p["tokenId"], "valueUsd": p["valueUsd"] });
    if usd < 1.0 {
        return None;
    } else if p["inRange"] == false {
        let auto = auto_on(p);
        w["type"] = json!("lp_out_of_range");
        w["message"] = json!(format!("{} on {} ({}) is out of range: {} earning no fees.{}", text("pair"), text("dex"), text("chain"), money(usd), if auto { " Auto-management will move it." } else { " Move the range, or turn on auto-management (auto_manage_setup)." }));
        w["autoManaged"] = json!(auto);
    } else if p["price"]["marketInRange"] == false {
        w["type"] = json!("lp_off_market");
        w["message"] = json!(format!("{} on {} ({}), {}: {}", text("pair"), text("dex"), text("chain"), money(usd), p["price"]["note"].as_str().unwrap_or("")));
    } else {
        return None;
    }
    w["manageLink"] = Value::Null;
    Some(w)
}

/// What the wallet's tokens gained or lost in 24 hours, in dollars, and the one that moved most (in %).
pub(crate) fn moved_today(tokens: &[Value]) -> (f64, Value) {
    let mut total = 0.0;
    let mut most: Option<(f64, &Value)> = None;
    for t in tokens {
        let (usd, Some(c)) = (f(&t["usd"]), t["change24hPct"].as_f64()) else { continue };
        if c > -100.0 {
            // From its worth a day ago: a token that doubled to $200 gained $100.
            total += usd - usd / (1.0 + c / 100.0);
        }
        if usd >= 1.0 && most.is_none_or(|(best, _)| c.abs() > best.abs()) {
            most = Some((c, t));
        }
    }
    (total, most.map(|(c, t)| json!({ "symbol": t["symbol"], "chain": t["chain"], "usd": t["usd"], "change24hPct": c })).unwrap_or(Value::Null))
}

/// The shares of the parts, and how much stands on each network: worked out from the numbers and lists in the overview, so
/// that they always fit them (also after new prices, or with two wallets in one).
pub(crate) fn split(o: &mut Value) {
    let part = |o: &Value, k: &str| f(&o["breakdown"][k]);
    let all = part(o, "walletUsd") + part(o, "protocolsUsd") + part(o, "liquidityPoolsUsd");
    for (share, usd) in [("walletSharePct", "walletUsd"), ("protocolsSharePct", "protocolsUsd"), ("liquidityPoolsSharePct", "liquidityPoolsUsd")] {
        let x = part(o, usd);
        o["breakdown"][share] = if all > 0.0 { r2(x / all * 100.0) } else { json!(0.0) };
    }
    let mut on: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    let mut add = |chain: &Value, usd: f64| {
        if let Some(c) = chain.as_str().filter(|c| !c.is_empty() && usd > 0.0) {
            *on.entry(chain_name(c)).or_default() += usd;
        }
    };
    let rows = |k: &str| o["holdings"][k].as_array().map(Vec::as_slice).unwrap_or_default();
    rows("walletTokens").iter().for_each(|t| add(&t["chain"], f(&t["usd"])));
    rows("liquidityPools").iter().for_each(|p| add(&p["chain"], f(&p["valueUsd"])));
    for g in rows("protocols") {
        // A pool position inside a protocol (`detail`) is already counted with the pools.
        g["positions"].as_array().into_iter().flatten().filter(|p| p["detail"].is_null()).for_each(|p| add(&p["chain"], f(&p["usd"])));
    }
    let sum: f64 = on.values().sum();
    let mut on: Vec<(String, f64)> = on.into_iter().filter(|(_, x)| *x >= 0.01).collect();
    on.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    o["byNetwork"] = on.iter().map(|(c, x)| json!({ "chain": c, "usd": r2(*x), "sharePct": r2(x / sum * 100.0) })).collect();
}

/// The one line about an overview, from the numbers in it, so that it can never say something else.
pub(crate) fn headline(o: &Value) -> String {
    let b = &o["breakdown"];
    let (net, wallet) = (money(f(&o["netWorthUsd"])), money(f(&b["walletUsd"])));
    let sum = |list: &Value, kind: Option<&str>, k: &str| list.as_array().into_iter().flatten().filter(|x| kind.is_none_or(|t| x["type"] == t)).map(|x| f(&x[k])).sum::<f64>();
    if o["chain"] == "Solana" {
        let fees = sum(&o["opportunities"], Some("pump_creator_fees"), "usd");
        return format!("Net worth {net} on Solana ({} in protocols, {wallet} in the wallet). {}", money(f(&b["defiUsd"])), if fees >= 0.5 { format!("{} of Pump creator fees to claim.", money(fees)) } else { attention(0, o["warnings"].as_array().map_or(0, Vec::len), &[]).trim_end().to_string() });
    }
    let (debt, fees, rewards) = (f(&b["debtUsd"]), f(&b["uncollectedFeesUsd"]), f(&b["stakingRewardsUsd"]));
    let warnings = o["warnings"].as_array().map(Vec::as_slice).unwrap_or_default();
    let not_read: Vec<String> = o["notRead"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    let extra = sum(&o["opportunities"], None, "extraPerYearUsd");
    format!(
        "Net worth {net} ({} in protocols, {} in pools, {wallet} in the wallet{}). {}{}{}",
        money(f(&b["protocolsUsd"]) - debt), money(f(&b["liquidityPoolsUsd"])),
        if debt > 0.0 { format!(", after {} borrowed", money(debt)) } else { String::new() },
        if fees + rewards >= 1.0 { format!("{} to collect ({} in LP fees, {} in staking rewards). ", money(fees + rewards), money(fees), money(rewards)) } else { String::new() },
        attention(warnings.iter().filter(|w| w["severity"] == "danger").count(), warnings.len(), &not_read),
        if extra >= 1.0 { format!("Moving idle or low-earning stablecoins could add about {} a year.", money(extra)) } else { String::new() },
    )
}

/// Whether a position is the token itself in the wallet (a vault share, an aToken). A reward still to claim only names its
/// coin: what the wallet holds of that coin comes on top.
fn held_token(p: &Value) -> bool { p["kind"] != "rewards" }

/// A plain coin (USDC, WBTC, BTB) lies in the wallet: it is a token, not money inside the app of whoever issues it. The
/// protocol read finds it by its issuer; here it goes to the wallet's tokens, still counted once.
fn coins_to_wallet(portfolio: &mut Value, tokens: &mut Value) {
    let same = |t: &Value, p: &Value| t["chainId"] == p["chainId"] && t["address"].as_str().unwrap_or("").eq_ignore_ascii_case(p["address"].as_str().unwrap_or("-"));
    let mut list = tokens["tokens"].as_array().cloned().unwrap_or_default();
    let mut moved = 0.0;
    let Some(groups) = portfolio["protocols"].as_array_mut() else { return };
    for g in groups.iter_mut() {
        let mut out = 0.0;
        if let Some(ps) = g["positions"].as_array_mut() {
            ps.retain(|p| {
                let usd = f(&p["usd"]);
                if !matches!(p["kind"].as_str(), Some("token" | "stablecoin")) || !p["address"].is_string() || p["underlying"].is_object() || usd <= 0.0 {
                    return true;
                }
                let held = p["amount"].as_str().and_then(|a| a.parse::<f64>().ok()).unwrap_or(0.0);
                match list.iter_mut().find(|t| same(t, p)) {
                    Some(t) if f(&t["usd"]) <= 0.0 => t["usd"] = p["usd"].clone(),
                    Some(_) => {}
                    None => list.push(json!({
                        "chain": p["chain"].as_str().unwrap_or("").to_lowercase(), "chainId": p["chainId"], "symbol": p["symbol"], "name": p["name"], "address": p["address"],
                        "balance": p["amount"], "priceUsd": (held > 0.0).then(|| usd / held), "usd": p["usd"],
                    })),
                }
                out += usd;
                false
            });
        }
        if out > 0.0 { g["usd"] = r2((f(&g["usd"]) - out).max(0.0)); }
        moved += out;
    }
    groups.retain(|g| g["positions"].as_array().is_none_or(|p| !p.is_empty()));
    if moved > 0.0 {
        portfolio["totalUsd"] = r2((f(&portfolio["totalUsd"]) - moved).max(0.0));
        tokens["tokens"] = json!(list);
    }
}

pub async fn wallet_overview(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?.trim().to_string();
    if crate::solana::is_address(&wallet) {
        return solana_overview(ctx, &wallet).await;
    }
    if wallet.len() != 42 || !wallet.starts_with("0x") || !wallet[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad("wallet must be a 0x address"));
    }
    let idle_min = a.get("idleMinUsd").map(f).filter(|x| *x > 0.0).unwrap_or(5.0);
    let mut pa = Map::new();
    pa.insert("wallet".into(), json!(wallet));
    let (portfolio, tokens, positions) = futures::join!(
        crate::portfolio::wallet_portfolio(&pa, ctx),
        async { Ok::<Value, String>(crate::tokens::wallet_tokens(ctx.http, &wallet, None, None, 0.5).await) },
        async { let mut m = Map::new(); m.insert("address".into(), json!(wallet)); crate::positions::wallet_positions(&m, ctx).await.map_err(|e| e.0) },
    );
    let mut sources = Map::new();
    let portfolio = match portfolio {
        Ok(p) => { sources.insert("protocols".into(), json!("ok")); p }
        Err(e) => { sources.insert("protocols".into(), json!(format!("failed: {}", e.0))); json!({}) }
    };
    let tokens = match tokens {
        Ok(t) => { sources.insert("walletTokens".into(), json!("ok")); t }
        Err(e) => { sources.insert("walletTokens".into(), json!(format!("failed: {e}"))); json!({}) }
    };
    let positions = match positions {
        Ok(p) => { sources.insert("liquidityPools".into(), json!("ok")); p }
        Err(e) => { sources.insert("liquidityPools".into(), json!(format!("failed: {e}"))); json!({}) }
    };
    let (mut portfolio, mut tokens) = (portfolio, tokens);
    coins_to_wallet(&mut portfolio, &mut tokens);
    let mut not_read: Vec<String> = Vec::new();
    // Pools first: the headline names only the first three.
    for ((key, name), missing) in [("protocols", "protocols"), ("walletTokens", "wallet tokens"), ("liquidityPools", "liquidity pools")].into_iter().zip(gaps(&portfolio, &tokens, &positions)).rev() {
        if sources[key] != "ok" {
            not_read.push(name.into());
        } else if !missing.is_empty() {
            sources.insert(key.into(), json!(format!("partial, not read: {}", missing.join("; "))));
            not_read.extend(missing);
        }
    }

    // ---- what is where ----
    let protocols_usd = f(&portfolio["totalUsd"]);
    let debt = f(&portfolio["debtUsd"]);
    let mut counted: HashSet<(i64, String)> = HashSet::new();
    let mut loans = Vec::new();
    let mut vaults = Vec::new();
    for g in portfolio["protocols"].as_array().into_iter().flatten() {
        for p in g["positions"].as_array().into_iter().flatten() {
            if let (Some(c), Some(ad)) = (p["chainId"].as_i64(), p["address"].as_str()) {
                if held_token(p) { counted.insert((c, ad.to_lowercase())); }
            }
            match p["kind"].as_str() {
                Some("lent") => loans.push((g["protocol"].as_str().unwrap_or("").to_string(), p.clone())),
                Some("vault") => vaults.push((g["protocol"].as_str().unwrap_or("").to_string(), p.clone())),
                _ => {}
            }
        }
    }
    let mut wallet_usd = 0.0;
    let mut idle = Vec::new();
    for t in tokens["tokens"].as_array().into_iter().flatten() {
        let usd = f(&t["usd"]);
        let key = (t["chainId"].as_i64().unwrap_or(0), t["address"].as_str().unwrap_or("").to_lowercase());
        if usd <= 0.0 || counted.contains(&key) {
            continue;
        }
        wallet_usd += usd;
        if is_stable(t["symbol"].as_str().unwrap_or("")) && usd >= idle_min {
            idle.push(t.clone());
        }
    }
    let lps: Vec<Value> = positions["positions"].as_array().cloned().unwrap_or_default().into_iter().filter(|p| p["closed"].as_bool() != Some(true)).collect();
    let lp_usd: f64 = lps.iter().map(|p| f(&p["valueUsd"])).sum();
    let fees: f64 = lps.iter().map(|p| f(&p["uncollectedFeesUsd"])).sum();
    let rewards: f64 = lps.iter().map(|p| f(&p["staked"]["earnedUsd"])).sum();

    // ---- warnings ----
    let mut warnings = Vec::new();
    for (lender, p) in &loans {
        let hf = p["healthFactor"].as_f64();
        if let Some(h) = hf.filter(|h| *h < HF_WARN) {
            warnings.push(json!({
                "severity": if h < HF_DANGER { "danger" } else { "warning" },
                "type": "aave_health", "protocol": lender,
                "chain": p["chain"], "chainId": p["chainId"],
                "message": format!("{lender} on {}: health factor {:.2}. Below 1 the loan can be liquidated. Repay some of the {} borrowed or add collateral.", p["chain"].as_str().unwrap_or(""), h, money(f(&p["borrowedUsd"]))),
                "borrowedUsd": p["borrowedUsd"], "suppliedUsd": p["suppliedUsd"], "healthFactor": hf,
            }));
        }
    }
    warnings.extend(lps.iter().filter_map(lp_warning));

    // ---- opportunities ----
    let mut opportunities = Vec::new();
    for t in &idle {
        let (Some(chain), Some(sym)) = (t["chainId"].as_i64(), t["symbol"].as_str()) else { continue };
        let markets = best_for(ctx, sym, chain).await;
        let usd = f(&t["usd"]);
        let pick = |l: &[Value]| l.iter().filter(|m| actionable(m) && fits(m, usd)).max_by(|x, y| apy(x).total_cmp(&apy(y))).cloned();
        let found = pick(&markets);
        if found.is_none() && bridged_usdc(sym) {
            // Nowhere to put it as it is: through the chain's own USDC, with the cost of the swap counted.
            let Some(best) = pick(&best_for(ctx, "USDC", chain).await) else { continue };
            let (fee, gain) = after_swap(usd, apy(&best));
            let place = if best["kind"] == "vault" {
                json!({ "tool": "build_vault_deposit", "arguments": { "chain": chain.to_string(), "vault": best["address"], "wallet": wallet, "amount": "max" }, "after": "the swap confirms" })
            } else {
                json!({ "tool": "build_lend", "arguments": { "chain": chain.to_string(), "token": best["tokenAddress"], "wallet": wallet, "amount": "max" }, "after": "the swap confirms" })
            };
            opportunities.push(json!({
                "type": "idle_stablecoin",
                "chain": t["chain"], "chainId": chain, "token": sym, "amount": t["balance"], "usd": r2(usd),
                "message": format!("{} {} on {} earns nothing, and no market here takes it. Swap it to USDC (fee about {}), then {} ({}) pays {}: about {} in the first year after the fee.", readable(t["balance"].as_str().unwrap_or("")), sym, chain_name(t["chain"].as_str().unwrap_or("")), money(fee), best["name"].as_str().unwrap_or(""), best["protocol"].as_str().unwrap_or(""), rate_words(&best), money(gain)),
                "swapTo": "USDC", "swapFeeUsd": r2(fee),
                "extraPerYearUsd": r2(gain),
                "to": market_brief(&best),
                "act": [{ "tool": "build_swap", "arguments": { "chain": chain.to_string(), "tokenIn": t["address"], "tokenOut": best["tokenAddress"], "amount": "max", "wallet": wallet } }, place],
            }));
            continue;
        }
        let Some(best) = found.as_ref() else { continue };
        let rate = apy(best);
        let token_addr = t["address"].as_str().unwrap_or(sym);
        let (tool, args) = if best["kind"] == "vault" {
            ("build_vault_deposit", json!({ "chain": chain.to_string(), "vault": best["address"], "wallet": wallet, "amount": "max" }))
        } else {
            ("build_lend", json!({ "chain": chain.to_string(), "token": token_addr, "wallet": wallet, "amount": "max" }))
        };
        opportunities.push(json!({
            "type": "idle_stablecoin",
            "chain": t["chain"], "chainId": chain, "token": sym, "amount": t["balance"], "usd": r2(usd),
            "message": format!("{} {} on {} earns nothing. {} ({}) pays {}: about {} a year.", readable(t["balance"].as_str().unwrap_or("")), sym, chain_name(t["chain"].as_str().unwrap_or("")), best["name"].as_str().unwrap_or(""), best["protocol"].as_str().unwrap_or(""), rate_words(best), money(usd * rate / 100.0)),
            "extraPerYearUsd": r2(usd * rate / 100.0),
            "to": market_brief(best),
            "act": [{ "tool": tool, "arguments": args }],
        }));
    }
    for (protocol, p) in &vaults {
        let (Some(chain), Some(sym), Some(addr)) = (p["chainId"].as_i64(), p["underlying"]["symbol"].as_str(), p["address"].as_str()) else { continue };
        if !is_stable(sym) || f(&p["usd"]) < idle_min {
            continue;
        }
        let markets = best_for(ctx, sym, chain).await;
        let current = markets.iter().find(|m| m["address"].as_str().map(|x| x.eq_ignore_ascii_case(addr)).unwrap_or(false));
        let usd_held = f(&p["usd"]);
        let Some(best) = markets
            .iter()
            .filter(|m| actionable(m) && fits(m, usd_held) && !m["address"].as_str().map(|x| x.eq_ignore_ascii_case(addr)).unwrap_or(false))
            .max_by(|x, y| apy(x).total_cmp(&apy(y)))
        else { continue };
        let now = current.map(apy);
        let gain = apy(best) - now.unwrap_or(0.0);
        if now.is_none() || gain < 0.75 {
            continue;
        }
        let usd = f(&p["usd"]);
        let deposit = if best["kind"] == "vault" {
            json!({ "tool": "build_vault_deposit", "arguments": { "chain": chain.to_string(), "vault": best["address"], "wallet": wallet, "amount": "max" }, "after": "the withdrawal confirms" })
        } else {
            json!({ "tool": "build_lend", "arguments": { "chain": chain.to_string(), "token": sym, "wallet": wallet, "amount": "max" }, "after": "the withdrawal confirms" })
        };
        opportunities.push(json!({
            "type": "better_vault",
            "chain": p["chain"], "chainId": chain, "token": sym, "usd": r2(usd),
            "message": format!("{} in {} {} on {} earns {}. {} ({}) pays {} on the same token: about {} more a year.", money(usd), protocol, p["symbol"].as_str().unwrap_or(""), chain_name(p["chain"].as_str().unwrap_or("")), current.map(rate_words).unwrap_or_default(), best["name"].as_str().unwrap_or(""), best["protocol"].as_str().unwrap_or(""), rate_words(best), money(usd * gain / 100.0)),
            "extraPerYearUsd": r2(usd * gain / 100.0),
            "from": current.map(market_brief), "to": market_brief(best),
            "act": [{ "tool": "build_vault_withdraw", "arguments": { "chain": chain.to_string(), "vault": addr, "wallet": wallet, "amount": "max" } }, deposit],
        }));
    }
    // Less than a dollar a year does not pay for the clicks.
    opportunities.retain(|x| x["extraPerYearUsd"].as_f64().is_none_or(|x| x >= 1.0));
    opportunities.sort_by(|x, y| f(&y["extraPerYearUsd"]).total_cmp(&f(&x["extraPerYearUsd"])));

    let net = protocols_usd - debt + lp_usd + wallet_usd;
    let defi_usd = protocols_usd + lp_usd;
    let gross_assets = (wallet_usd + defi_usd).max(0.0);
    let share = |part: f64| if gross_assets > 0.0 { r2(part / gross_assets * 100.0) } else { json!(0.0) };

    let mut raw_tokens: Vec<Value> = tokens["tokens"].as_array().cloned().unwrap_or_default().into_iter()
        .filter(|t| !counted.contains(&(t["chainId"].as_i64().unwrap_or(0), t["address"].as_str().unwrap_or("").to_lowercase())))
        .collect();
    raw_tokens.sort_by(|x, y| f(&y["usd"]).total_cmp(&f(&x["usd"])));
    let changes_24h = fetch_change_24h(ctx.http, &raw_tokens).await;

    let top_tokens: Vec<Value> = raw_tokens
        .into_iter()
        .take(80)
        .map(|t| {
            let cid = t["chainId"].as_i64().unwrap_or(0);
            let addr = t["address"].as_str().unwrap_or("").to_lowercase();
            let sym = t["symbol"].as_str().unwrap_or("");
            let chg = if is_stable(sym) {
                Some(0.0)
            } else {
                changes_24h.get(&(cid, addr)).copied()
            };
            json!({
                "chain": t["chain"], "chainId": t["chainId"], "symbol": t["symbol"], "name": t["name"],
                "address": t["address"], "decimals": t["decimals"], "amount": t["balance"],
                "priceUsd": t["priceUsd"], "usd": t["usd"], "change24hPct": chg,
            })
        })
        .collect();
    let (total_change_24h_usd, moved_most) = moved_today(&top_tokens);

    // Blended APY across earning protocol positions and LP positions.
    let mut weighted_apy = 0.0f64;
    let mut earning_usd = 0.0f64;
    let mut enriched_protocols: Vec<Value> = Vec::new();
    for g in portfolio["protocols"].as_array().into_iter().flatten() {
        let proto_name = g["protocol"].as_str().unwrap_or("").to_string();
        let mut group = g.clone();
        if let Some(ps) = group["positions"].as_array_mut() {
            for p in ps.iter_mut() {
                let usd_val = f(&p["usd"]).max(f(&p["suppliedUsd"]));
                let apy_val = position_apy(p).or_else(|| {
                    let sym = p["symbol"].as_str().unwrap_or("").to_uppercase();
                    if proto_name.to_lowercase().contains("lido") || sym == "STETH" || sym == "WSTETH" {
                        Some(3.1)
                    } else {
                        None
                    }
                });
                if let (Some(a_pct), Some(obj)) = (apy_val, p.as_object_mut()) {
                    obj.insert("apyPct".into(), r2(a_pct));
                    if usd_val > 0.0 {
                        weighted_apy += usd_val * a_pct;
                        earning_usd += usd_val;
                    }
                }
                if let Some(obj) = p.as_object_mut() {
                    if let Some(hf) = obj.get("healthFactor").and_then(|x| x.as_f64()).filter(|x| *x > 0.0) {
                        let drop_pct = ((1.0 - 1.0 / hf) * 100.0).max(0.0);
                        obj.insert("liquidationDropPct".into(), r2(drop_pct));
                    }
                }
            }
        }
        enriched_protocols.push(group);
    }
    for p in &lps {
        let usd_val = f(&p["valueUsd"]);
        if let Some(a_pct) = position_apy(p) {
            if usd_val > 0.0 {
                weighted_apy += usd_val * a_pct;
                earning_usd += usd_val;
            }
        }
    }
    let blended_apy = if earning_usd > 0.0 { weighted_apy / earning_usd } else { 0.0 };
    let change_24h_pct = if net > 0.0 { total_change_24h_usd / net * 100.0 } else { 0.0 };

    let mut out = json!({
        "wallet": wallet,
        "headline": "",
        "netWorthUsd": r2(net),
        "change24hUsd": r2(total_change_24h_usd),
        "change24hPct": r2(change_24h_pct),
        "blendedApyPct": r2(blended_apy),
        "movedMostToday": moved_most,
        "breakdown": {
            "protocolsUsd": r2(protocols_usd),
            "debtUsd": r2(debt),
            "liquidityPoolsUsd": r2(lp_usd),
            "defiUsd": r2(defi_usd),
            "walletUsd": r2(wallet_usd),
            "walletSharePct": share(wallet_usd),
            "defiSharePct": share(defi_usd),
            "borrowedSharePct": share(debt),
            "uncollectedFeesUsd": r2(fees),
            "stakingRewardsUsd": r2(rewards),
        },
        "warnings": warnings,
        "opportunities": opportunities,
        "holdings": {
            "protocols": enriched_protocols,
            "liquidityPools": lps.iter().map(|p| {
                let mut row = json!({ "chain": p["chain"], "dex": p["dex"], "pair": p["pair"], "valueUsd": p["valueUsd"], "inRange": p["inRange"], "uncollectedFeesUsd": p["uncollectedFeesUsd"], "autoManaged": auto_on(p), "heldBy": p["heldBy"], "tokenId": p["tokenId"], "feePct": p["feePct"], "apyPct": position_apy(p), "price": p["price"], "amounts": p["amounts"], "uncollectedFees": p["uncollectedFees"], "staked": p["staked"] });
                // What moves its value with the live price (reprice.rs) and the contract that holds it, where the read names them.
                for k in ["chainId", "pool", "token0", "token1", "positionManager"] {
                    if !p[k].is_null() {
                        row[k] = p[k].clone();
                    }
                }
                row
            }).collect::<Vec<_>>(),
            "walletTokens": top_tokens,
        },
        "swappable": tokens["tokens"].as_array().map(|a| a.iter().take(120).map(|t| json!({ "chain": t["chain"], "chainId": t["chainId"], "symbol": t["symbol"], "name": t["name"], "address": t["address"], "decimals": t["decimals"], "balance": t["balance"], "priceUsd": t["priceUsd"], "usd": t["usd"] })).collect::<Vec<_>>()).unwrap_or_default(),
        "sources": sources,
        "notRead": not_read,
        "howToAct": "Each opportunity's act list is the build calls to make, in order; each returns a signLink for the person. Nothing here signs or sends. Not financial advice.",
    });
    split(&mut out);
    out["headline"] = json!(headline(&out));
    Ok(out)
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "wallet_overview",
        "title": "Where a wallet stands, and what to do",
        "description": "Start here when someone asks about their portfolio (EVM or Solana address). One call: net worth across BTB's protocols (about 36 chains), liquidity pools and the wallet's own tokens, each counted once; warnings that need attention (Aave health factor low, pools out of range); and opportunities (idle stablecoins earning nothing, vaults well below the best rate on their chain), each with the yearly gain (on 7-day average rates, only into markets big enough to take the amount) and the exact build tool calls to act. Includes a one-line headline to show the person. Public on-chain data, read-only. Takes about 5 to 25 seconds.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "An EVM address (0x...) or a Solana address." },
            "idleMinUsd": { "type": "number", "minimum": 0, "description": "Smallest idle stablecoin balance worth suggesting a move for. Default 5." }
        }, "required": ["wallet"] },
        "annotations": read,
    })]
}

/// A Solana wallet: net worth, Pump creator fees to claim, loans, and idle stablecoins.
async fn solana_overview(ctx: &Ctx<'_>, wallet: &str) -> Result<Value, ToolError> {
    let p = crate::solana::portfolio(ctx.http, wallet).await.map_err(ToolError)?;
    let protocols = f(&p["totalUsd"]);
    let wallet_usd = f(&p["walletUsd"]);
    let debt = f(&p["debtUsd"]);
    let net = protocols + wallet_usd - debt;
    let mut opportunities = Vec::new();
    let fees = &p["pumpCreatorFees"];
    if f(&fees["usd"]) >= 0.5 {
        opportunities.push(json!({
            "type": "pump_creator_fees",
            "message": format!("{} SOL ({}) of Pump creator fees is waiting to be claimed.", fees["sol"], money(f(&fees["usd"]))),
            "usd": fees["usd"], "detail": fees, "act": [{ "tool": "build_pump_claim", "args": { "wallet": wallet } }],
            "howToAct": "build_pump_claim builds the claim (free). One transaction covers the wallet's own vaults and up to four shared coins; it says what is left for the next one.",
        }));
    }
    for t in p["walletTokens"].as_array().into_iter().flatten() {
        let sym = t["symbol"].as_str().unwrap_or("");
        if is_stable(sym) && f(&t["usd"]) >= 5.0 {
            opportunities.push(json!({
                "type": "idle_stablecoin", "chain": "Solana", "token": sym, "amount": t["amount"], "usd": t["usd"],
                "message": format!("{} {} on Solana earns nothing in the wallet.", t["amount"].as_str().unwrap_or(""), sym),
                "act": [{ "tool": "build_lend", "arguments": { "chain": "solana", "token": t["address"], "wallet": wallet, "amount": "max" } }], "howToAct": "build_lend lends it on Kamino; compare_yield with chain solana lists other places; build_add_liquidity opens an Orca, Raydium or Meteora position with it.",
            }));
        }
    }
    // LP positions out of range earn nothing until the price comes back.
    let mut warnings = Vec::new();
    let mut lp_usd = 0.0;
    for g in p["protocols"].as_array().into_iter().flatten() {
        for x in g["positions"].as_array().into_iter().flatten() {
            if let Some(h) = x["healthFactor"].as_f64().filter(|h| *h < HF_WARN) {
                warnings.push(json!({
                    "severity": if h < HF_DANGER { "danger" } else { "warning" }, "type": "loan_health", "protocol": g["protocol"], "chain": "Solana", "position": x["position"],
                    "message": format!("{} ({}): health factor {h:.2}. Below 1 the loan can be liquidated. Repay some of the {} borrowed or add collateral.", g["protocol"].as_str().unwrap_or(""), x["name"].as_str().unwrap_or(""), money(f(&x["borrowedUsd"]))),
                    "borrowedUsd": x["borrowedUsd"], "suppliedUsd": x["suppliedUsd"], "healthFactor": h,
                }));
            }
        }
        for pos in g["positions"].as_array().into_iter().flatten().filter(|x| x["kind"] == "lp") {
            lp_usd += f(&pos["usd"]);
            let d = &pos["detail"];
            if d["inRange"] == false && f(&d["valueUsd"]) >= 5.0 {
                warnings.push(json!({
                    "type": "lp_out_of_range", "chain": "Solana", "dex": d["dex"], "pair": d["pair"], "tokenId": d["tokenId"], "usd": d["valueUsd"],
                    "message": format!("{} {} position ({}) is out of range and earns no fees.", d["dex"].as_str().unwrap_or(""), d["pair"].as_str().unwrap_or(""), money(f(&d["valueUsd"]))),
                    "act": [{ "tool": "build_manage_position", "arguments": { "chain": "solana", "wallet": wallet, "tokenId": d["tokenId"], "action": "close" } }], "howToAct": "Close it with build_manage_position and open a new range around the price with build_add_liquidity.",
                }));
            }
        }
    }
    let gross = (protocols + wallet_usd).max(0.0);
    let share = |part: f64| if gross > 0.0 { r2(part / gross * 100.0) } else { json!(0.0) };
    let mut out = json!({
        "wallet": wallet, "chain": "Solana", "headline": "", "netWorthUsd": r2(net),
        "change24hUsd": 0.0, "change24hPct": 0.0, "blendedApyPct": 0.0, "movedMostToday": Value::Null,
        // As on EVM: pool positions are counted on their own line only, and `defiUsd` is both together.
        "breakdown": { "protocolsUsd": r2((protocols - lp_usd).max(0.0)), "debtUsd": r2(debt), "liquidityPoolsUsd": r2(lp_usd), "defiUsd": r2(protocols), "walletUsd": r2(wallet_usd), "walletSharePct": share(wallet_usd), "defiSharePct": share(protocols), "borrowedSharePct": share(debt) },
        "warnings": warnings, "opportunities": opportunities,
        "holdings": {
            "liquidityPools": p["protocols"].as_array().into_iter().flatten().flat_map(|g| g["positions"].as_array().cloned().unwrap_or_default()).filter(|x| x["kind"] == "lp").map(|x| x["detail"].clone()).collect::<Vec<_>>(),
            "protocols": p["protocols"].as_array().into_iter().flatten().filter(|g| !g["positions"].as_array().is_some_and(|ps| !ps.is_empty() && ps.iter().all(|x| x["kind"] == "lp"))).cloned().collect::<Vec<_>>(),
            "walletTokens": p["walletTokens"],
        },
        "sources": { "solana": if p["notRead"].as_array().is_some_and(|a| !a.is_empty()) { "partial" } else { "ok" } }, "notRead": p["notRead"],
        "howToAct": "On Solana BTB builds swaps (build_swap), Orca, Raydium and Meteora deposits (build_add_liquidity), Kamino loans (build_lend, build_withdraw, build_borrow, build_repay), Pump launches and fee claims. Not financial advice.",
    });
    split(&mut out);
    out["headline"] = json!(headline(&out));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_rate_and_the_swap_fee_is_counted() {
        // The Noon vault of 2027-01-02: compare said 9.55%, the overview 8.80%.
        let noon = json!({ "totalApyPct": 9.55, "baseApyPct": 6.69, "rewardApyPct": 2.85, "apy7dPct": 5.95 });
        let b = market_brief(&noon);
        assert_eq!((b["apyPct"].as_f64(), b["steadyApyPct"].as_f64()), (Some(9.55), Some(8.8)));
        assert_eq!(rate_words(&noon), "9.55% now, 8.80% on its 7 day average");
        assert_eq!(rate_words(&json!({ "totalApyPct": 2.8, "baseApyPct": 2.8 })), "2.80%");
        let (fee, gain) = after_swap(1308.69, 2.8);
        assert_eq!((format!("{fee:.2}"), format!("{gain:.2}")), ("13.09".into(), "23.19".into()));
        assert!(after_swap(163.0, 0.5).1 < 1.0, "not worth the fee, so it is not shown");
        assert!(bridged_usdc("USDC.e") && bridged_usdc("USDbC") && !bridged_usdc("USDC"));
    }

    #[test]
    fn an_overview_says_what_stands_on_each_network() {
        let mut o = json!({ "breakdown": { "walletUsd": 60.0, "protocolsUsd": 30.0, "liquidityPoolsUsd": 10.0 }, "holdings": {
            "walletTokens": [{ "chain": "ethereum", "usd": 40.0 }, { "chain": "bsc", "usd": 20.0 }],
            "liquidityPools": [{ "chain": "Base", "valueUsd": 10.0 }],
            "protocols": [{ "positions": [{ "chain": "Ethereum", "usd": 30.0 }, { "chain": "Base", "usd": null, "valueUsd": 30.0 }] }] } });
        split(&mut o);
        assert_eq!(o["byNetwork"], json!([{ "chain": "Ethereum", "usd": 70, "sharePct": 70 }, { "chain": "BNB Chain", "usd": 20, "sharePct": 20 }, { "chain": "Base", "usd": 10, "sharePct": 10 }]));
        assert_eq!((f(&o["breakdown"]["walletSharePct"]), f(&o["breakdown"]["protocolsSharePct"]), f(&o["breakdown"]["liquidityPoolsSharePct"])), (60.0, 30.0, 10.0));
        let mut empty = json!({ "breakdown": {}, "holdings": {} });
        split(&mut empty);
        assert_eq!(empty["byNetwork"], json!([]));
    }

    #[test]
    fn a_reward_in_a_coin_does_not_hide_the_coin() {
        assert!(!held_token(&json!({ "kind": "rewards", "address": "0xusdc" })));
        assert!(held_token(&json!({ "kind": "vault", "address": "0xv" })) && held_token(&json!({ "address": "0xa" })));
    }

    #[test]
    fn plain_coins_are_tokens_not_apps() {
        let p = |kind: &str, a: &str, usd: f64| json!({ "kind": kind, "chainId": 8453, "chain": "Base", "address": a, "symbol": a, "amount": "2", "usd": usd });
        let mut o = json!({ "totalUsd": 141.0, "protocols": [{ "protocol": "Circle", "usd": 28.0, "positions": [p("stablecoin", "0xUSDC", 28.0)] },
            { "protocol": "Yearn", "usd": 113.0, "positions": [p("vault", "0xv", 100.0), p("token", "0xYFI", 13.0)] }] });
        let mut t = json!({ "tokens": [{ "chainId": 8453, "address": "0xusdc", "usd": 28.1 }] });
        coins_to_wallet(&mut o, &mut t);
        assert_eq!((o["totalUsd"].as_f64(), o["protocols"].as_array().unwrap().len(), o["protocols"][0]["usd"].as_f64()), (Some(100.0), 1, Some(100.0)));
        let l = t["tokens"].as_array().unwrap();
        // USDC was in both reads and stays once, with its own price; the coin only the protocol read knew is added.
        assert_eq!((l.len(), l[0]["usd"].as_f64(), l[1]["address"].as_str(), l[1]["priceUsd"].as_f64()), (2, Some(28.1), Some("0xYFI"), Some(6.5)));
    }

    #[test]
    fn a_gap_in_any_source_reaches_the_overview() {
        let [p, t, l] = gaps(
            &json!({ "coverage": { "chainsFailed": [{ "chain": "Base", "notRead": ["Aave V3", "vaults"] }] } }),
            &json!({ "chainsRead": [{ "chain": "ethereum" }, { "chain": "polygon", "partial": "chain timed out" }] }),
            &json!({ "notRead": ["Ethereum Uniswap V4"] }),
        );
        assert_eq!(p, ["Base protocols (Aave V3, vaults)"]);
        assert_eq!(t, ["polygon wallet tokens (chain timed out)"]);
        assert_eq!(l, ["Ethereum Uniswap V4"]);
        let sol = gaps(&json!({ "notRead": ["Kamino loans", "Orca and Raydium"] }), &json!({}), &json!({ "notRead": ["Orca and Raydium"] }));
        assert_eq!((sol[0].as_slice(), sol[2].as_slice()), (["Kamino loans".to_string()].as_slice(), ["Orca and Raydium".to_string()].as_slice()));
        assert!(gaps(&json!({}), &json!({ "chainsRead": [{ "chain": "base" }] }), &json!({ "notRead": [] })).iter().all(|g| g.is_empty()));
    }

    #[test]
    fn a_day_change_counts_from_yesterdays_worth() {
        let (usd, most) = moved_today(&[json!({ "symbol": "A", "usd": 200.0, "change24hPct": 100.0 }), json!({ "symbol": "B", "usd": 50.0, "change24hPct": -50.0 }), json!({ "symbol": "C", "usd": 9.0, "change24hPct": null })]);
        assert_eq!((usd, most["symbol"].as_str()), (50.0, Some("A")));
        assert!(moved_today(&[]).1.is_null());
    }

    #[test]
    fn nothing_needs_attention_is_only_said_when_all_was_read() {
        assert_eq!(attention(0, 0, &[]), "Nothing needs attention. ");
        let s = attention(0, 0, &["Ethereum Uniswap V4".into()]);
        assert!(!s.contains("Nothing needs attention") && s.contains("Ethereum Uniswap V4"));
        let s = attention(1, 2, &["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(s.starts_with("1 urgent warning. ") && s.contains("a; b; c and 1 more"));
    }
}
