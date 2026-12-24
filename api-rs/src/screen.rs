//! Free checks on addresses and tokens:
//! - `address_screen`: sanctions (OFAC lists, refreshed daily, plus the Chainalysis oracle on Ethereum) and known
//!   scam addresses (ScamSniffer's public list).
//! - `token_holders`: a token's top holders and how concentrated they are (Blockscout PRO where our key covers the
//!   chain, Ethplorer's public key on Ethereum, Jupiter and the Solana RPC on Solana).

use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "address_screen",
            "title": "Sanctions and scam check for an address",
            "description": "Check any address before sending to it or trusting it: on the OFAC sanctions lists (EVM, Bitcoin, Tron, Solana and more, refreshed daily), flagged by the Chainalysis sanctions oracle on Ethereum, or a known drainer or scam address (ScamSniffer). No match is not proof an address is safe. Public data, read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "address": { "type": "string", "description": "The address to check: 0x, ENS name, Bitcoin, Tron or Solana." }
                },
                "required": ["address"]
            },
            "annotations": read
        }),
        json!({
            "name": "token_holders",
            "title": "Token top holders and concentration",
            "description": "Who holds a token: the top holders with their share of supply, labelled as burn address, LP pool or contract where known, the holder count, and how much the top 10 hold with and without burn and pool addresses. Ethereum, Optimism, Arbitrum, Robinhood Chain, Arc, Ink and Solana. Public data, read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "token": { "type": "string", "description": "Token address (or Solana mint), or a symbol." },
                    "chain": { "type": "string", "description": "Chain, e.g. ethereum, arbitrum, solana." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "How many top holders to list. Default 20." }
                },
                "required": ["token", "chain"]
            },
            "annotations": read
        }),
    ]
}

// ---------------------------------------------------------------- address_screen

/// OFAC list files by currency, extracted daily from the SDN list (github.com/0xB10C/ofac-sanctioned-digital-currency-addresses).
const OFAC_LISTS: &[&str] = &["ETH", "USDT", "USDC", "ARB", "BSC", "ETC", "TRX", "XBT", "BCH", "BSV", "BTG", "LTC", "DASH", "ZEC", "XMR", "XRP", "XVG", "SOL"];
const OFAC_BASE: &str = "https://raw.githubusercontent.com/0xB10C/ofac-sanctioned-digital-currency-addresses/lists/sanctioned_addresses_";
const SCAMSNIFFER: &str = "https://raw.githubusercontent.com/scamsniffer/scam-database/main/blacklist/address.json";
const CHAINALYSIS_ORACLE: &str = "0x40C57923924B5c5c5455c48D93317139ADDaC8fb";
const LIST_TTL: Duration = Duration::from_hours(12);

struct Lists {
    at: Instant,
    /// Address (0x addresses lowercased) to the OFAC list currencies it appears on.
    ofac: HashMap<String, Vec<&'static str>>,
    scam: HashSet<String>,
}

static LISTS: LazyLock<RwLock<Option<std::sync::Arc<Lists>>>> = LazyLock::new(|| RwLock::new(None));
static LOADING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn key_of(a: &str) -> String {
    let a = a.trim();
    if a.starts_with("0x") || a.starts_with("0X") { a.to_lowercase() } else { a.to_string() }
}

async fn fetch_text(http: &reqwest::Client, url: &str) -> Option<String> {
    let r = http.get(url).header("user-agent", "btb-api").timeout(Duration::from_secs(20)).send().await.ok()?;
    r.status().is_success().then_some(())?;
    r.text().await.ok()
}

/// The lists, read once and refreshed every 12 hours; a failed refresh keeps the last good copy.
async fn lists(http: &reqwest::Client) -> Result<std::sync::Arc<Lists>, ToolError> {
    let fresh = |l: &Option<std::sync::Arc<Lists>>| l.as_ref().filter(|l| l.at.elapsed() < LIST_TTL).cloned();
    if let Some(l) = LISTS.read().ok().and_then(|g| fresh(&g)) {
        return Ok(l);
    }
    let _guard = LOADING.lock().await;
    if let Some(l) = LISTS.read().ok().and_then(|g| fresh(&g)) {
        return Ok(l);
    }
    let (ofac_files, scam) = futures::join!(
        futures::future::join_all(OFAC_LISTS.iter().map(|c| async move { (*c, fetch_text(http, &format!("{OFAC_BASE}{c}.txt")).await) })),
        fetch_text(http, SCAMSNIFFER)
    );
    let mut ofac: HashMap<String, Vec<&'static str>> = HashMap::new();
    let mut got_ofac = false;
    for (cur, text) in ofac_files {
        let Some(text) = text else { continue };
        got_ofac = true;
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            ofac.entry(key_of(line)).or_default().push(cur);
        }
    }
    let scam: HashSet<String> = scam.and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok()).unwrap_or_default().iter().map(|a| key_of(a)).collect();
    let old = LISTS.read().ok().and_then(|g| g.clone());
    let next = match old {
        // Keep what loaded before for any list that failed this time.
        Some(o) if !got_ofac || scam.is_empty() => Lists { at: Instant::now(), ofac: if got_ofac { ofac } else { o.ofac.clone() }, scam: if scam.is_empty() { o.scam.clone() } else { scam } },
        None if !got_ofac => return Err(ToolError("The sanctions lists could not be read just now. Retry in a minute.".into())),
        _ => Lists { at: Instant::now(), ofac, scam },
    };
    let next = std::sync::Arc::new(next);
    if let Ok(mut g) = LISTS.write() {
        *g = Some(next.clone());
    }
    Ok(next)
}

/// The Chainalysis sanctions oracle on Ethereum: Some(true) when it flags the address, None when it could not be read.
async fn oracle(http: &reqwest::Client, addr: &str) -> Option<bool> {
    let data = format!("0xdf592f7d000000000000000000000000{}", addr.trim_start_matches("0x").to_lowercase());
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": CHAINALYSIS_ORACLE, "data": data }, "latest"] });
    let v = crate::rpcpool::post(http, 1, &body, Duration::from_secs(8)).await.ok()?;
    let r = v["result"].as_str()?.trim_start_matches("0x");
    (r.len() == 64).then(|| r.ends_with('1'))
}

pub async fn address_screen(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let addr = opt_str(a, "address")?.or(opt_str(a, "wallet")?).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| bad("address is required"))?;
    if addr.len() < 20 || addr.len() > 100 || addr.contains(char::is_whitespace) {
        return Err(bad("address does not look like a wallet address"));
    }
    let evm = crate::launchpads::is_addr(&addr);
    let (l, flagged) = futures::join!(lists(http), async { if evm { oracle(http, &addr).await } else { None } });
    let l = l?;
    let k = key_of(&addr);
    let on_ofac = l.ofac.get(&k).cloned().unwrap_or_default();
    let scam = l.scam.contains(&k);
    let sanctioned = !on_ofac.is_empty() || flagged == Some(true);
    let verdict = if sanctioned { "sanctioned" } else if scam { "known scam address" } else { "no match" };
    Ok(json!({
        "address": addr,
        "verdict": verdict,
        "sanctioned": sanctioned,
        "knownScam": scam,
        "checks": {
            "ofacList": { "listed": !on_ofac.is_empty(), "lists": on_ofac, "addressesOnList": l.ofac.len() },
            "chainalysisOracle": if evm { json!({ "sanctioned": flagged, "chain": "Ethereum", "read": flagged.is_some() }) } else { json!({ "skipped": "EVM addresses only" }) },
            "scamSniffer": { "listed": scam, "addressesOnList": l.scam.len() }
        },
        "listsReadMinutesAgo": l.at.elapsed().as_secs() / 60,
        "advice": if sanctioned {
            "Do not send to or receive from this address: it is on a sanctions list."
        } else if scam {
            "Do not send to or approve this address: it is reported as a drainer or scam."
        } else {
            "No match on the sanctions or scam lists. That is not proof the address is safe."
        },
        "sources": ["OFAC SDN list (US Treasury), via github.com/0xB10C/ofac-sanctioned-digital-currency-addresses", "Chainalysis sanctions oracle on Ethereum", "ScamSniffer scam database"],
    }))
}

// ---------------------------------------------------------------- token_holders

/// Chains our Blockscout PRO key covers.
const BLOCKSCOUT_CHAINS: &[i64] = &[1, 10, 42161, 4663, 5042, 57073];

pub(crate) fn burn(a: &str) -> bool {
    let a = a.to_lowercase();
    a == "0x0000000000000000000000000000000000000000" || a == "0x000000000000000000000000000000000000dead" || a.ends_with("dead") && a.trim_start_matches("0x").trim_start_matches('0').len() <= 4
}

struct Holder {
    address: String,
    raw: f64,
    contract: Option<bool>,
    name: Option<String>,
}

struct TokenInfo {
    symbol: Option<String>,
    name: Option<String>,
    decimals: u32,
    supply_raw: f64,
    holders: Option<u64>,
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// One Blockscout read with its own short timeout: Err says what went wrong (status or timeout), never the key.
async fn bs_get(http: &reqwest::Client, url: &str) -> Result<Value, String> {
    let mut last = String::new();
    for attempt in 0..2 {
        match http.get(url).timeout(Duration::from_secs(12)).send().await {
            Ok(r) if r.status().is_success() => return r.json().await.map_err(|_| "Blockscout sent an unreadable answer".to_string()),
            Ok(r) => {
                let code = r.status().as_u16();
                last = format!("Blockscout answered HTTP {code}");
                if matches!(code, 400 | 401 | 402 | 403 | 404 | 422) {
                    break;
                }
            }
            Err(e) => last = if e.is_timeout() { "Blockscout did not answer within 12 seconds".into() } else { "Blockscout could not be reached".into() },
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    Err(last)
}

async fn blockscout_holders(http: &reqwest::Client, chain: i64, token: &str) -> Result<(TokenInfo, Vec<Holder>), String> {
    let key = crate::keys::get("BLOCKSCOUT_API_KEY").ok_or("no Blockscout key on this server")?;
    let base = format!("https://api.blockscout.com/{chain}/api/v2/tokens/{token}");
    let (info_url, list_url) = (format!("{base}?apikey={key}"), format!("{base}/holders?apikey={key}"));
    let (info, list) = futures::join!(bs_get(http, &info_url), bs_get(http, &list_url));
    let info = info?;
    let list = list?;
    let t = TokenInfo {
        symbol: info["symbol"].as_str().map(str::to_string),
        name: info["name"].as_str().map(str::to_string),
        decimals: num(&info["decimals"]).unwrap_or(18.0) as u32,
        supply_raw: num(&info["total_supply"]).unwrap_or(0.0),
        holders: num(&info["holders_count"]).or_else(|| num(&info["holders"])).map(|n| n as u64),
    };
    let holders = list["items"]
        .as_array()
        .ok_or("Blockscout sent no holder list")?
        .iter()
        .filter_map(|h| {
            Some(Holder {
                address: h["address"]["hash"].as_str()?.to_lowercase(),
                raw: num(&h["value"])?,
                contract: h["address"]["is_contract"].as_bool(),
                name: h["address"]["name"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
            })
        })
        .collect();
    Ok((t, holders))
}

async fn ethplorer_holders(http: &reqwest::Client, token: &str, limit: usize) -> Option<(TokenInfo, Vec<Holder>)> {
    let get = |u: String| async move { http.get(u).timeout(Duration::from_secs(12)).send().await.ok()?.json::<Value>().await.ok() };
    let (info, list) = futures::join!(
        get(format!("https://api.ethplorer.io/getTokenInfo/{token}?apiKey=freekey")),
        get(format!("https://api.ethplorer.io/getTopTokenHolders/{token}?apiKey=freekey&limit={limit}"))
    );
    let info = info.filter(|i| i.get("error").is_none())?;
    let list = list.filter(|l| l.get("error").is_none())?;
    let t = TokenInfo {
        symbol: info["symbol"].as_str().map(str::to_string),
        name: info["name"].as_str().map(str::to_string),
        decimals: num(&info["decimals"]).unwrap_or(18.0) as u32,
        supply_raw: num(&info["totalSupply"]).unwrap_or(0.0),
        holders: num(&info["holdersCount"]).map(|n| n as u64),
    };
    let holders = list["holders"]
        .as_array()?
        .iter()
        .filter_map(|h| Some(Holder { address: h["address"].as_str()?.to_lowercase(), raw: num(&h["rawBalance"]).or_else(|| num(&h["balance"]))?, contract: None, name: None }))
        .collect();
    Some((t, holders))
}

/// LP pools in the snapshot on this chain, by address.
fn pools_on(snap: &crate::snapshot::Snapshot, chain: i64) -> HashMap<String, String> {
    snap.pools
        .iter()
        .filter(|p| p.chain_id.map(|c| c as i64) == Some(chain) && p.id.starts_with("0x"))
        .map(|p| (p.id.to_lowercase(), format!("LP pool: {} on {}", p.pair, p.dex.clone().unwrap_or_else(|| p.project.clone()))))
        .collect()
}

fn summary(chain: &str, token: &str, t: &TokenInfo, holders: Vec<Holder>, labels: &HashMap<String, String>, limit: usize, source: &str) -> Value {
    let scale = 10f64.powi(t.decimals as i32);
    let share = |raw: f64| if t.supply_raw > 0.0 { raw / t.supply_raw * 100.0 } else { 0.0 };
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let mut top10 = 0.0;
    let mut top10_real = 0.0;
    let mut real_seen = 0;
    let mut rows = Vec::new();
    for (i, h) in holders.iter().enumerate() {
        let pct = share(h.raw);
        let label = if burn(&h.address) {
            Some("burn address".to_string())
        } else {
            labels.get(&h.address).cloned().or_else(|| h.name.clone()).or_else(|| (h.contract == Some(true)).then(|| "contract".to_string()))
        };
        let excluded = label.as_deref().is_some_and(|l| l == "burn address" || l.starts_with("LP pool"));
        if i < 10 {
            top10 += pct;
        }
        if !excluded && real_seen < 10 {
            top10_real += pct;
            real_seen += 1;
        }
        if rows.len() < limit {
            rows.push(json!({ "rank": i + 1, "address": h.address, "sharePct": r2(pct), "balance": r2(h.raw / scale), "label": label }));
        }
    }
    let risk = if top10_real >= 50.0 { "high" } else if top10_real >= 25.0 { "medium" } else { "low" };
    json!({
        "chain": chain,
        "token": token,
        "symbol": t.symbol,
        "name": t.name,
        "totalSupply": r2(t.supply_raw / scale),
        "holderCount": t.holders,
        "concentration": {
            "top10Pct": r2(top10),
            "top10ExcludingBurnAndPoolsPct": r2(top10_real),
            "level": risk,
            "meaning": "How much of the supply the ten largest real holders control, leaving out burn addresses and LP pools. Above 50% one sale can move the price a lot."
        },
        "topHolders": rows,
        "source": source,
    })
}

async fn solana_holders(http: &reqwest::Client, token: &str, limit: usize) -> Result<Value, ToolError> {
    // Jupiter: holder count, top holder share and authorities, free and keyless.
    let jup: Option<Value> = async {
        let v: Value = http.get(format!("https://lite-api.jup.ag/tokens/v2/search?query={token}")).timeout(Duration::from_secs(12)).send().await.ok()?.json().await.ok()?;
        v.as_array()?.iter().find(|t| t["id"].as_str() == Some(token)).or_else(|| v.as_array()?.first()).cloned()
    }
    .await;
    let Some(j) = jup else { return Err(ToolError(format!("Solana token {token} was not found."))) };
    let mint = j["id"].as_str().unwrap_or(token).to_string();
    // The top token accounts and their owners from the Solana RPC (keyed nodes answer this; public ones often refuse).
    let top: Option<Vec<Value>> = async {
        let largest = crate::solana::rpc_any(http, "getTokenLargestAccounts", json!([mint])).await.map_err(|e| tracing::warn!(error = %e, "solana top holders")).ok()?;
        let accts: Vec<(String, f64)> = largest["value"].as_array()?.iter().filter_map(|a| Some((a["address"].as_str()?.to_string(), a["uiAmount"].as_f64()?))).collect();
        let keys: Vec<&String> = accts.iter().map(|a| &a.0).collect();
        let owners = crate::solana::rpc(http, "getMultipleAccounts", json!([keys, { "encoding": "jsonParsed" }])).await.ok();
        let supply = num(&j["totalSupply"]).unwrap_or(0.0);
        Some(
            accts
                .iter()
                .enumerate()
                .take(limit)
                .map(|(i, (acct, amt))| {
                    let owner = owners.as_ref().and_then(|o| o["value"][i]["data"]["parsed"]["info"]["owner"].as_str()).map(str::to_string);
                    json!({ "rank": i + 1, "owner": owner, "tokenAccount": acct, "balance": amt, "sharePct": if supply > 0.0 { (amt / supply * 10000.0).round() / 100.0 } else { 0.0 } })
                })
                .collect(),
        )
    }
    .await;
    let audit = &j["audit"];
    let top_pct = num(&audit["topHoldersPercentage"]);
    Ok(json!({
        "chain": "Solana",
        "token": mint,
        "symbol": j["symbol"],
        "name": j["name"],
        "totalSupply": j["totalSupply"],
        "holderCount": j["holderCount"],
        "concentration": {
            "topHoldersPct": top_pct.map(|p| (p * 100.0).round() / 100.0),
            "level": top_pct.map(|p| if p >= 50.0 { "high" } else if p >= 25.0 { "medium" } else { "low" }),
            "meaning": "The share of supply the largest holders control (Jupiter's measure, which leaves out pools). Above 50% one sale can move the price a lot."
        },
        "mintAuthorityDisabled": audit["mintAuthorityDisabled"],
        "freezeAuthorityDisabled": audit["freezeAuthorityDisabled"],
        "topHolders": top.clone().unwrap_or_default(),
        "note": if top.is_none() { Some("The per-holder list could not be read from a Solana node just now; the holder count and concentration come from Jupiter.") } else { None },
        "source": "Jupiter token data and the Solana RPC",
    }))
}

pub async fn token_holders(a: &Map<String, Value>, ctx: &crate::tools::Ctx<'_>) -> Result<Value, ToolError> {
    let token = opt_str(a, "token")?.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| bad("token is required"))?;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let limit = opt_num(a, "limit")?.unwrap_or(20.0).clamp(1.0, 50.0) as usize;
    if crate::jup::is_solana(&chain_in) {
        return solana_holders(ctx.http, &token, limit).await;
    }
    let chain = crate::lite::token_chain_id(&chain_in).ok_or_else(|| bad(format!("Unknown chain \"{chain_in}\"")))?;
    let name = crate::portfolio::chain_label(chain);
    if !BLOCKSCOUT_CHAINS.contains(&chain) {
        return Err(ToolError(format!(
            "Holder lists on {name} need a paid index, so BTB does not have them yet. token_holders covers Ethereum, Optimism, Arbitrum, Robinhood Chain, Arc, Ink and Solana. For a quick risk read on {name}, use quick_token_check or token_safety."
        )));
    }
    let addr = crate::swap::resolve_token(ctx.http, ctx.tokens, &token, &chain.to_string()).await?.to_lowercase();
    if !crate::launchpads::is_addr(&addr) {
        return Err(bad("token must be an ERC-20 address or symbol, not the native coin"));
    }
    let (got, why) = match blockscout_holders(ctx.http, chain, &addr).await {
        Ok(x) => (Some((x, "Blockscout")), String::new()),
        Err(e) if chain == 1 => (ethplorer_holders(ctx.http, &addr, 50).await.map(|x| (x, "Ethplorer")), e),
        Err(e) => (None, e),
    };
    let Some(((info, holders), source)) = got else {
        return Err(ToolError(format!("The holder list for {addr} on {name} could not be read just now ({why}). Check the address, or retry in a minute.")));
    };
    let labels = pools_on(ctx.snap, chain);
    Ok(summary(&name, &addr, &info, holders, &labels, limit, source))
}

#[cfg(test)]
mod tests {
    #[test]
    fn burn_addresses() {
        assert!(super::burn("0x000000000000000000000000000000000000dEaD"));
        assert!(super::burn("0x0000000000000000000000000000000000000000"));
        assert!(!super::burn("0x1a9c8182c09f50c8318d769245bea52c32be35bc"));
    }

    #[test]
    fn keys_keep_case_off_evm() {
        assert_eq!(super::key_of("0xAbC0000000000000000000000000000000000001"), "0xabc0000000000000000000000000000000000001");
        assert_eq!(super::key_of("TXyzAbc"), "TXyzAbc");
    }
}
