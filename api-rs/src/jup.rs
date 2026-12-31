//! Solana in the core trading tools, through Jupiter: find_token, quote_swap, build_swap and quick_token_check
//! answer for chain "solana" the same way they do for EVM chains.
//!
//! Swaps carry the same 1% BTB fee as on EVM (Jupiter's platform fee, into the BTB Solana treasury's token account
//! for the output or input token). When the treasury has no account for either token, the swap is built without
//! the fee and says so, rather than failing.

use crate::tools::{bad, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const JUP: &str = "https://lite-api.jup.ag";
const FEE_BPS: u32 = 100;
const SOL: &str = "So11111111111111111111111111111111111111112";

/// A mint's icon link as Jupiter lists it (verified or not).
pub async fn icon(http: &reqwest::Client, mint: &str) -> Option<String> {
    let v = get(http, format!("{JUP}/tokens/v2/search?query={mint}")).await.ok()?;
    v.as_array()?.iter().find(|t| t["id"].as_str() == Some(mint)).and_then(|t| t["icon"].as_str()).filter(|u| u.starts_with("https://")).map(String::from)
}

/// Which of these mints Jupiter lists as verified (with each one's icon), 100 per call. None when Jupiter could not
/// be read at all.
pub async fn verified_mints(http: &reqwest::Client, mints: &[String]) -> Option<std::collections::HashMap<String, Option<String>>> {
    let mut out = std::collections::HashMap::new();
    let mut answered = false;
    for chunk in mints.chunks(100) {
        let Ok(v) = get(http, format!("{JUP}/tokens/v2/search?query={}", chunk.join(","))).await else { continue };
        answered = true;
        for t in v.as_array().into_iter().flatten() {
            if t["isVerified"] == true && let Some(id) = t["id"].as_str() {
                out.insert(id.to_string(), t["icon"].as_str().map(String::from));
            }
        }
    }
    answered.then_some(out)
}

pub fn is_solana(chain: &str) -> bool {
    matches!(chain.trim().to_lowercase().as_str(), "solana" | "sol")
}

async fn get(http: &reqwest::Client, url: String) -> Result<Value, String> {
    // The free Jupiter API limits bursts: wait and try again on 429.
    let mut tries = 0;
    let r = loop {
        let r = http.get(&url).timeout(Duration::from_secs(12)).send().await.map_err(|e| e.without_url().to_string())?;
        if r.status().as_u16() == 429 && tries < 3 {
            tries += 1;
            tokio::time::sleep(Duration::from_millis(700 * tries)).await;
            continue;
        }
        break r;
    };
    let ok = r.status().is_success();
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    if !ok {
        return Err(v["error"].as_str().or(v["message"].as_str()).unwrap_or("Jupiter refused").to_string());
    }
    Ok(v)
}

/// Jupiter's token search: verified and most liquid first.
pub(crate) async fn search(http: &reqwest::Client, q: &str) -> Vec<Value> {
    let trimmed = q.trim().trim_start_matches('$');
    let is_sol = trimmed.eq_ignore_ascii_case("sol") || trimmed.eq_ignore_ascii_case("native") || trimmed.eq_ignore_ascii_case("wsol") || trimmed == SOL;
    let q = if is_sol { SOL.to_string() } else { trimmed.to_string() };
    let mut v = get(http, format!("{JUP}/tokens/v2/search?query={q}")).await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let ql = q.to_lowercase();
    v.sort_by(|a, b| {
        let key = |t: &Value| (t["id"].as_str() == Some(q.as_str()) || is_symbol(t["symbol"].as_str().unwrap_or(""), &ql), t["isVerified"].as_bool().unwrap_or(false), t["liquidity"].as_f64().unwrap_or(0.0));
        let (x, y) = (key(a), key(b));
        y.0.cmp(&x.0).then(y.1.cmp(&x.1)).then(y.2.total_cmp(&x.2))
    });
    v
}

/// `search` for a search box: what is known within a moment, or None while Jupiter is still answering. The answer is
/// kept for ten minutes, so asking again a second later has it.
pub(crate) async fn search_soon(http: &reqwest::Client, q: &str) -> Option<Vec<Value>> {
    type Seen = HashMap<String, (Instant, Option<Vec<Value>>)>;
    static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);
    let key = if is_address_like(q) { q.to_string() } else { q.to_lowercase() };
    let fresh = |k: &str| SEEN.lock().unwrap().get(k).filter(|x| x.0.elapsed() < Duration::from_secs(if x.1.is_some() { 600 } else { 15 })).map(|x| x.1.clone());
    let started = match fresh(&key) {
        Some(Some(v)) => return Some(v),
        Some(None) => true,
        None => false,
    };
    if !started {
        {
            let mut s = SEEN.lock().unwrap();
            if s.len() > 5_000 {
                s.clear();
            }
            s.insert(key.clone(), (Instant::now(), None));
        }
        let (http, k) = (http.clone(), key.clone());
        tokio::spawn(async move {
            let v = search(&http, &k).await;
            SEEN.lock().unwrap().insert(k, (Instant::now(), Some(v)));
        });
    }
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Some(Some(v)) = fresh(&key) {
            return Some(v);
        }
    }
    None
}

/// Solana addresses are case sensitive, names are not.
fn is_address_like(q: &str) -> bool {
    q.len() >= 32
}

/// "$WIF" is WIF: a real coin written with a dollar sign must not lose to copies written without one.
fn is_symbol(symbol: &str, typed_lower: &str) -> bool {
    symbol.trim_start_matches('$').to_lowercase() == typed_lower
}

pub(crate) fn brief(t: &Value) -> Value {
    json!({
        "address": t["id"], "symbol": t["symbol"], "name": t["name"], "decimals": t["decimals"], "priceUsd": t["usdPrice"],
        "verified": t["isVerified"], "liquidityUsd": t["liquidity"].as_f64().map(|x| crate::pools::num(x.round())), "holders": t["holderCount"], "logo": t["icon"],
        "tokenProgram": t["tokenProgram"],
    })
}

pub async fn find_token(q: &str, http: &reqwest::Client) -> Result<Value, ToolError> {
    let hits = search(http, q).await;
    if hits.is_empty() {
        return Ok(json!({ "chain": "solana", "tokens": [], "note": format!("No Solana token \"{q}\" found. Ask for its mint address.") }));
    }
    Ok(json!({ "chain": "solana", "tokens": hits.iter().take(3).map(brief).collect::<Vec<_>>(), "note": "Verified and most liquid first. Copies with little liquidity are often fakes: use the mint address." }))
}

/// One token by symbol or mint: the best match.
pub(crate) async fn token(http: &reqwest::Client, q: &str) -> Result<Value, ToolError> {
    let trimmed = q.trim().trim_start_matches('$');
    let ql = trimmed.to_lowercase();
    let is_sol = matches!(ql.as_str(), "sol" | "native" | "wsol") || trimmed == SOL;
    let hits = search(http, trimmed).await;
    if let Some(hit) = hits.into_iter().find(|t| {
        t["id"].as_str() == Some(trimmed)
            || (is_sol && t["id"].as_str() == Some(SOL))
            || (!is_sol && is_symbol(t["symbol"].as_str().unwrap_or(""), &ql))
    }) {
        return Ok(hit);
    }
    if is_sol {
        return Ok(json!({ "id": SOL, "symbol": "SOL", "name": "Solana", "decimals": 9, "isVerified": true }));
    }
    // A mint address works even when Jupiter's search is busy or rate limited: read the mint on chain.
    if crate::solana::is_address(trimmed) {
        if let Some(t) = mint_on_chain(http, trimmed).await {
            return Ok(t);
        }
    }
    Err(ToolError(format!("No Solana token \"{q}\". Use find_token with chain solana, or pass the mint address.")))
}

/// Well known mints, so the common pairs never depend on the search.
fn known(mint: &str) -> Option<(&'static str, &'static str)> {
    match mint {
        "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v" => Some(("USDC", "USD Coin")),
        "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB" => Some(("USDT", "USDT")),
        _ => None,
    }
}

/// A mint read from the chain: its decimals and token program (Token or Token-2022), or None if it is no mint.
async fn mint_on_chain(http: &reqwest::Client, mint: &str) -> Option<Value> {
    const TOKEN: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    const TOKEN_2022: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
    let r = crate::solana::rpc(http, "getAccountInfo", json!([mint, { "encoding": "base64" }])).await.ok()?;
    let v = &r["value"];
    let owner = v["owner"].as_str()?;
    if owner != TOKEN && owner != TOKEN_2022 {
        return None;
    }
    let data = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, v["data"][0].as_str()?).ok()?;
    // Mint layout: decimals at byte 44, initialized flag at 45.
    if data.len() < 82 || data[45] != 1 {
        return None;
    }
    let (symbol, name) = known(mint).map(|(s, n)| (s.to_string(), n.to_string())).unwrap_or_else(|| (format!("{}...{}", &mint[..4], &mint[mint.len() - 4..]), "Unlisted token".into()));
    Some(json!({ "id": mint, "symbol": symbol, "name": name, "decimals": data[44], "isVerified": known(mint).is_some(), "tokenProgram": owner }))
}

pub async fn token_check(mint: &str, http: &reqwest::Client) -> Result<Value, ToolError> {
    let t = match token(http, mint).await {
        Ok(t) => t,
        Err(e) if crate::solana::is_address(mint.trim()) => return mint_only(http, mint.trim()).await.ok_or(e),
        Err(e) => return Err(e),
    };
    let stable_or_major = t["tags"].as_array().is_some_and(|a| a.iter().any(|x| x == "stable")) || t["id"].as_str() == Some(SOL);
    let mut flags = Vec::new();
    if !stable_or_major && !t["mintAuthority"].is_null() && t["mintAuthority"].as_str().is_some_and(|s| !s.is_empty()) {
        flags.push("the mint authority is still set: more can be created".to_string());
    }
    if !stable_or_major && !t["freezeAuthority"].is_null() && t["freezeAuthority"].as_str().is_some_and(|s| !s.is_empty()) {
        flags.push("the freeze authority is still set: holders' tokens can be frozen".to_string());
    }
    if let Some(p) = t["audit"]["topHoldersPercentage"].as_f64() && p > 50.0 {
        flags.push(format!("the top holders own {:.0}% of the supply", p));
    }
    if let Some(p) = t["audit"]["devBalancePercentage"].as_f64() && p > 10.0 {
        flags.push(format!("the creator still holds {:.0}% of the supply", p));
    }
    if t["liquidity"].as_f64().unwrap_or(0.0) < 10_000.0 {
        flags.push("under $10k of liquidity: hard to sell".into());
    }
    if t["organicScoreLabel"].as_str() == Some("low") {
        flags.push("low organic trading score: much of the volume may be bots".into());
    }
    let n = flags.len();
    Ok(json!({
        "chain": "solana", "token": t["id"], "symbol": t["symbol"], "name": t["name"], "checked": true, "source": "Jupiter token data (free)",
        "verified": t["isVerified"], "liquidityUsd": t["liquidity"], "holders": t["holderCount"], "marketCapUsd": t["mcap"],
        "mintAuthority": t["mintAuthority"], "freezeAuthority": t["freezeAuthority"], "topHoldersPct": t["audit"]["topHoldersPercentage"],
        "organicScore": t["organicScoreLabel"], "createdAt": t["firstPool"]["createdAt"],
        "flags": flags,
        "verdict": if n == 0 { "no red flags in the basic check".to_string() } else { format!("{n} warning{}", if n > 1 { "s" } else { "" }) },
        "note": if stable_or_major { "A major asset or stablecoin: issuer controls such as a mint or freeze authority are normal for it." } else { "Basic and free. Mint and freeze authorities, holder concentration and liquidity are the common Solana rug signs." },
    }))
}

fn amount_raw(amount: &str, dec: u32) -> Result<String, ToolError> {
    let ok = amount.split_once('.').map_or(!amount.is_empty() && amount.chars().all(|c| c.is_ascii_digit()), |(i, f)| !i.is_empty() && (i.to_owned() + f).chars().all(|c| c.is_ascii_digit()));
    if !ok {
        return Err(bad("amount must be a plain number of whole units, e.g. \"1\" or \"0.25\""));
    }
    Ok(crate::swap::to_base_units(amount, dec))
}

/// The treasury's token account for one of the two mints, when it exists (Jupiter's fee goes there).
async fn fee_account(http: &reqwest::Client, mints: &[(&str, &str)]) -> Option<String> {
    let treasury = std::env::var("BTB_SOLANA_TREASURY").unwrap_or_else(|_| crate::solana::BTB_SOLANA_TREASURY.into());
    for (mint, program) in mints {
        let a = crate::solana::ata(&treasury, mint, program);
        let r = crate::solana::rpc(http, "getAccountInfo", json!([a, { "encoding": "base64" }])).await.ok()?;
        if !r["value"].is_null() {
            return Some(a);
        }
    }
    None
}

struct Quote {
    q: Value,
    tin: Value,
    tout: Value,
    fee: Option<String>,
}

async fn quote_inner(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Quote, ToolError> {
    let tin = opt_str(a, "tokenIn")?.ok_or_else(|| bad("tokenIn is required"))?;
    let tout = opt_str(a, "tokenOut")?.ok_or_else(|| bad("tokenOut is required"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let (ti, to) = futures::join!(token(http, &tin), token(http, &tout));
    let (ti, to) = (ti?, to?);
    let raw = amount_raw(&amount, ti["decimals"].as_u64().unwrap_or(9) as u32)?;
    let slippage = a.get("slippageBps").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 3000);
    let prog = |t: &Value| t["tokenProgram"].as_str().unwrap_or(crate::solana::TOKEN_PROGRAM).to_string();
    let (pi, po) = (prog(&ti), prog(&to));
    let fee = fee_account(http, &[(to["id"].as_str().unwrap_or(""), po.as_str()), (ti["id"].as_str().unwrap_or(""), pi.as_str())]).await;
    let fee_q = if fee.is_some() { format!("&platformFeeBps={FEE_BPS}") } else { String::new() };
    let q = get(http, format!("{JUP}/swap/v1/quote?inputMint={}&outputMint={}&amount={raw}&slippageBps={slippage}{fee_q}", ti["id"].as_str().unwrap_or(""), to["id"].as_str().unwrap_or(""))).await.map_err(|e| ToolError(format!("Jupiter found no route: {e}")))?;
    Ok(Quote { q, tin: ti, tout: to, fee })
}

fn quote_json(q: &Quote) -> Value {
    let dec_o = q.tout["decimals"].as_u64().unwrap_or(9) as usize;
    let dec_i = q.tin["decimals"].as_u64().unwrap_or(9) as usize;
    let out = crate::lite::format_units(q.q["outAmount"].as_str().unwrap_or("0"), dec_o);
    let min = crate::lite::format_units(q.q["otherAmountThreshold"].as_str().unwrap_or("0"), dec_o);
    let inn = crate::lite::format_units(q.q["inAmount"].as_str().unwrap_or("0"), dec_i);
    let usd = |amt: &str, t: &Value| t["usdPrice"].as_f64().map(|p| crate::pools::num((amt.parse::<f64>().unwrap_or(0.0) * p * 100.0).round() / 100.0));
    let impact = q.q["priceImpactPct"].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) * 100.0;
    let route: Vec<String> = q.q["routePlan"].as_array().into_iter().flatten().filter_map(|r| r["swapInfo"]["label"].as_str().map(String::from)).collect();
    let mut m = json!({
        "chain": "solana",
        "sell": { "amount": inn, "symbol": q.tin["symbol"], "usd": usd(&inn, &q.tin) },
        "get": { "amount": out, "symbol": q.tout["symbol"], "usd": usd(&out, &q.tout) },
        "minReceived": min,
        "priceImpactPct": crate::pools::num((impact * 100.0).round() / 100.0),
        "route": route.join(" · "),
        "btbFeePct": if q.fee.is_some() { 1 } else { 0 },
        "note": if q.fee.is_some() { "After the 1% BTB fee (shared with BTB users every Friday). Through Jupiter." } else { "Through Jupiter. No BTB fee on this pair (BTB has no account for either token yet)." },
    });
    if impact > 4.0 {
        m["warning"] = json!(format!("Price impact {:.1}%: the pools are thin for this size. Suggest a smaller amount.", impact));
    }
    m
}

pub async fn quote(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    Ok(quote_json(&quote_inner(http, a).await?))
}

pub async fn build_swap(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required (the Solana address that signs)"))?;
    if !crate::solana::is_address(wallet.trim()) {
        return Err(bad("wallet must be a Solana address for a Solana swap"));
    }
    let q = quote_inner(http, a).await?;
    let mut body = json!({ "quoteResponse": q.q, "userPublicKey": wallet.trim(), "wrapAndUnwrapSol": true, "dynamicComputeUnitLimit": true, "prioritizationFeeLamports": { "priorityLevelWithMaxLamports": { "priorityLevel": "high", "maxLamports": 2_000_000 } } });
    if let Some(f) = &q.fee {
        body["feeAccount"] = json!(f);
    }
    let r = http.post(format!("{JUP}/swap/v1/swap")).json(&body).timeout(Duration::from_secs(15)).send().await.map_err(|e| ToolError(e.to_string()))?;
    let v: Value = r.json().await.map_err(|e| ToolError(e.to_string()))?;
    let tx = v["swapTransaction"].as_str().ok_or_else(|| ToolError(format!("Jupiter could not build the swap: {}", v["error"].as_str().map(String::from).unwrap_or_else(|| v.to_string().chars().take(300).collect()))))?.to_string();
    let sim = crate::solana::simulate(http, &tx).await;
    let mut out = quote_json(&q);
    let title = format!("Swap {} {} for {}", out["sell"]["amount"].as_str().unwrap_or(""), q.tin["symbol"].as_str().unwrap_or(""), q.tout["symbol"].as_str().unwrap_or(""));
    out["wallet"] = json!(wallet.trim());
    out["simulation"] = sim;
    out["transaction"] = json!({ "encoding": "base64", "format": "v0", "signer": wallet.trim(), "data": tx, "lastValidBlockHeight": v["lastValidBlockHeight"], "expires": "About a minute after it was built: sign right away, or build again." });
    out["tokenOutSafety"] = token_check(q.tout["id"].as_str().unwrap_or(""), http).await.ok().map(|c| json!({ "flags": c["flags"], "verdict": c["verdict"], "verified": c["verified"] })).unwrap_or(Value::Null);
    let mut args = a.clone();
    args.insert("chain".into(), json!("solana"));
    Ok(crate::signlink::with_solana_sign_link(out, &title, wallet.trim(), &title, "build_swap", Value::Object(args)))
}

/// One SPL token's (or SOL's) balance for a Solana wallet.
pub async fn balance(http: &reqwest::Client, wallet: &str, q: &str) -> Result<Value, ToolError> {
    let t = token(http, q).await?;
    let mint = t["id"].as_str().unwrap_or("");
    let amount = if mint == SOL {
        let r = crate::solana::rpc(http, "getBalance", json!([wallet])).await.map_err(ToolError)?;
        r["value"].as_f64().unwrap_or(0.0) / 1e9
    } else {
        let r = crate::solana::rpc(http, "getTokenAccountsByOwner", json!([wallet, { "mint": mint }, { "encoding": "jsonParsed" }])).await.map_err(ToolError)?;
        r["value"].as_array().into_iter().flatten().filter_map(|a| a["account"]["data"]["parsed"]["info"]["tokenAmount"]["uiAmount"].as_f64()).sum()
    };
    let usd = t["usdPrice"].as_f64().map(|p| crate::pools::num((amount * p * 100.0).round() / 100.0));
    Ok(json!({ "wallet": wallet, "chain": "solana", "token": brief(&t), "balance": amount, "usd": usd }))
}

/// Whether a Solana transaction landed.
pub async fn tx_status(http: &reqwest::Client, sig: &str) -> Result<Value, ToolError> {
    let r = crate::solana::rpc(http, "getTransaction", json!([sig, { "encoding": "json", "maxSupportedTransactionVersion": 0, "commitment": "confirmed" }])).await.map_err(ToolError)?;
    let link = format!("https://solscan.io/tx/{sig}");
    if r.is_null() {
        return Ok(json!({ "chain": "solana", "signature": sig, "status": "not_found", "note": "Not found (yet): if it was just sent, check again in a few seconds; Solana drops transactions that expire unsigned.", "link": link }));
    }
    let err = &r["meta"]["err"];
    Ok(json!({
        "chain": "solana", "signature": sig, "status": if err.is_null() { "confirmed" } else { "failed" }, "error": err,
        "slot": r["slot"], "time": r["blockTime"].as_i64().and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.to_rfc3339()),
        "feeSol": r["meta"]["fee"].as_f64().map(|f| f / 1e9), "link": link,
    }))
}

/// A mint Jupiter does not list: its authorities and supply straight from the chain. Not listed at all is itself a
/// warning: nothing trades it in the places Jupiter routes through.
async fn mint_only(http: &reqwest::Client, mint: &str) -> Option<Value> {
    let r = crate::solana::rpc(http, "getAccountInfo", json!([mint, { "encoding": "jsonParsed" }])).await.ok()?;
    let info = &r["value"]["data"]["parsed"]["info"];
    if info.is_null() {
        return Some(json!({ "chain": "solana", "token": mint, "checked": false, "verdict": "not a token mint", "note": "This address is not an SPL token mint (it may be a wallet or a program)." }));
    }
    let mut flags = vec!["Jupiter does not list it: no liquid market to sell it in".to_string()];
    if info["mintAuthority"].as_str().is_some() {
        flags.push("the mint authority is still set: more can be created".into());
    }
    if info["freezeAuthority"].as_str().is_some() {
        flags.push("the freeze authority is still set: holders' tokens can be frozen".into());
    }
    Some(json!({ "chain": "solana", "token": mint, "checked": true, "source": "Solana chain data", "supply": info["supply"], "decimals": info["decimals"],
        "mintAuthority": info["mintAuthority"], "freezeAuthority": info["freezeAuthority"], "flags": flags,
        "verdict": format!("{} warning{}", flags.len(), if flags.len() > 1 { "s" } else { "" }),
        "note": "Tokens airdropped unasked with no market are usually spam or bait for a scam site: do not visit links in their names, and do not try to sell them on unknown sites." }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dollar_sign_does_not_hide_the_real_coin() {
        assert!(is_symbol("$WIF", "wif") && is_symbol("WIF", "wif") && !is_symbol("WIFC", "wif"));
    }
}
