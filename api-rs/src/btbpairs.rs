//! `btb_pairs`: every Uniswap V2 style pair of the BTB pool token (OPOS, 1,000,000 per BTB) on Ethereum, what each
//! holds, the fees it has earned, who owns its LP, and the 1% tax the treasury collects. Pure reads, kept 10 minutes.
//!
//! Valuation needs no token prices: a V2 pool holds equal value on both sides, so a pair is worth twice its pool-token
//! side. Fees: sqrt(reserve0 * reserve1) per LP token only grows from the 0.3% swap fee and starts at 1, so the share of
//! a pool's value that is fees is 1 - totalSupply / sqrt(k). Pairs are found from Blockscout's holder list (every funded
//! pair holds the token); event history comes from Blockscout too, since public RPC log queries drop ranges.

use alloy_primitives::{hex, keccak256, U256};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const OPOS: &str = "0x88888805e7e3d5c7fb002ad98f08250e79c298dc";
const TREASURY: &str = "0x1ee9d27a62427a4a1c88518e34d04aadd52a2c7a";
/// The BTB Safe: owns the LP of the pairs it seeded.
const SAFE: &str = "0x98834162fe037a3d213a908162db5e2ded8cba77";
const DEAD: &str = "0x000000000000000000000000000000000000dead";
const ZERO: &str = "0x0000000000000000000000000000000000000000";
/// Our own seeding wallet: the tax it paid on its own deposits is not income.
const OWN: &str = "0xa6a1f137d07be21a0bf4d15b11d295a09df04d22";

fn dex_name(factory: &str) -> &'static str {
    match factory {
        "0x5c69bee701ef814a2b6a3edd4b1652cb9cc5aa6f" => "Uniswap V2",
        "0xc0aee478e3658e2610c5f7a4a2e1777ce9e4f2ac" => "SushiSwap",
        "0x1097053fd2ea711dad45caccc45eff7548fcb362" => "Pancake V2",
        _ => "V2 fork",
    }
}

fn sel(sig: &str) -> String {
    hex::encode(&keccak256(sig.as_bytes())[..4])
}
fn arg(a: &str) -> String {
    format!("{:0>64}", a.trim_start_matches("0x"))
}

/// Many eth_calls on Ethereum, 50 to a batch; None for a call that failed.
async fn calls(http: &reqwest::Client, list: &[(String, String)], block: &str) -> Vec<Option<String>> {
    let mut out = calls_once(http, list, block).await;
    // Some nodes refuse old state or drop a batch: ask again for what is missing (the pool tries other nodes).
    let missing: Vec<usize> = (0..out.len()).filter(|i| out[*i].is_none()).collect();
    if !missing.is_empty() && missing.len() < out.len() * 3 / 4 + 1 {
        let again = calls_once(http, &missing.iter().map(|i| list[*i].clone()).collect::<Vec<_>>(), block).await;
        for (j, i) in missing.iter().enumerate() {
            out[*i] = again[j].clone();
        }
    }
    out
}

async fn calls_once(http: &reqwest::Client, list: &[(String, String)], block: &str) -> Vec<Option<String>> {
    let mut out = vec![None; list.len()];
    for (ci, chunk) in list.chunks(50).enumerate() {
        let body: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(i, (to, data))| json!({ "jsonrpc": "2.0", "id": i, "method": "eth_call", "params": [{ "to": to, "data": format!("0x{data}") }, block] }))
            .collect();
        let Ok(v) = crate::rpcpool::post(http, 1, &Value::Array(body), Duration::from_secs(15)).await else { continue };
        for r in v.as_array().cloned().unwrap_or_default() {
            if let (Some(i), Some(res)) = (r["id"].as_u64(), r["result"].as_str()) {
                if res.len() > 2 {
                    out[ci * 50 + i as usize] = Some(res.trim_start_matches("0x").to_string());
                }
            }
        }
    }
    out
}

fn word(hexs: &str, i: usize) -> U256 {
    hexs.get(i * 64..i * 64 + 64).and_then(|w| U256::from_str_radix(w, 16).ok()).unwrap_or_default()
}
fn addr(hexs: &str) -> String {
    format!("0x{}", hexs.get(24..64).unwrap_or(""))
}
fn f18(x: U256) -> f64 {
    x.to_string().parse::<f64>().unwrap_or(0.0) / 1e18
}
fn isqrt(n: U256) -> U256 {
    n.root(2)
}

/// Contracts holding the pool token (Blockscout's index).
async fn holder_contracts(http: &reqwest::Client) -> Vec<String> {
    let base = format!("https://eth.blockscout.com/api/v2/tokens/{OPOS}/holders");
    let mut out = Vec::new();
    let mut url = base.clone();
    for _ in 0..40 {
        let Ok(r) = http.get(&url).timeout(Duration::from_secs(15)).send().await else { break };
        let Ok(j) = r.json::<Value>().await else { break };
        for h in j["items"].as_array().cloned().unwrap_or_default() {
            if h["address"]["is_contract"] == true && let Some(a) = h["address"]["hash"].as_str() {
                out.push(a.to_lowercase());
            }
        }
        let Some(next) = j["next_page_params"].as_object().filter(|o| !o.is_empty()) else { break };
        let q: Vec<String> = next.iter().map(|(k, v)| format!("{k}={}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect();
        url = format!("{base}?{}", q.join("&"));
    }
    out
}

/// Tax the treasury received, in BTB: last day, last week, all time (Blockscout's indexed transfers).
async fn tax(http: &reqwest::Client) -> Option<Value> {
    let base = format!("https://eth.blockscout.com/api/v2/addresses/{TREASURY}/token-transfers?type=ERC-20&filter=to&token={OPOS}");
    let now = chrono::Utc::now().timestamp_millis();
    let (mut day, mut week, mut all, mut own) = (0.0, 0.0, 0.0, 0.0);
    let mut since: Option<i64> = None;
    let mut url = base.clone();
    for _ in 0..200 {
        let j: Value = http.get(&url).timeout(Duration::from_secs(15)).send().await.ok()?.json().await.ok()?;
        for t in j["items"].as_array().cloned().unwrap_or_default() {
            let v = t["total"]["value"].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) / 1e24;
            if t["from"]["hash"].as_str().map(str::to_lowercase).as_deref() == Some(OWN) {
                own += v;
                continue;
            }
            let ts = t["timestamp"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp_millis()).unwrap_or(now);
            all += v;
            if now - ts <= 86_400_000 {
                day += v;
            }
            if now - ts <= 7 * 86_400_000 {
                week += v;
            }
            since = Some(since.map_or(ts, |s| s.min(ts)));
        }
        let Some(next) = j["next_page_params"].as_object().filter(|o| !o.is_empty()) else { break };
        let q: Vec<String> = next.iter().map(|(k, v)| format!("{k}={}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect();
        url = format!("{base}&{}", q.join("&"));
    }
    Some(json!({ "lastDayBtb": day.round(), "lastWeekBtb": week.round(), "allTimeBtb": all.round(), "since": since.and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.to_rfc3339()), "ownSeedingTaxBtb": own.round() }))
}

static TAX: std::sync::LazyLock<std::sync::Mutex<Option<(Instant, Value)>>> = std::sync::LazyLock::new(Default::default);

/// Keeps the answer warm. The tax history is many Blockscout pages, so it is only ever read here, in the background;
/// answers use the last copy.
pub fn start(http: reqwest::Client) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            if let Some(t) = tax(&http).await {
                *TAX.lock().unwrap() = Some((Instant::now(), t));
            }
            let _ = btb_pairs(&http).await;
            tokio::time::sleep(Duration::from_secs(9 * 60)).await;
        }
    });
}

/// The whole answer, kept 10 minutes. Callers that arrive while it is being read wait for that one read.
pub async fn btb_pairs(http: &reqwest::Client) -> Result<Value, String> {
    static C: std::sync::LazyLock<std::sync::Mutex<Option<(Instant, Value)>>> = std::sync::LazyLock::new(Default::default);
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let fresh = || {
        C.lock().unwrap().clone().filter(|(at, _)| at.elapsed() < Duration::from_mins(10)).map(|x| {
            let mut v = x.1;
            v["tax"] = TAX.lock().unwrap().clone().map(|t| t.1).unwrap_or(Value::Null);
            v
        })
    };
    if let Some(v) = fresh() {
        return Ok(v);
    }
    let _guard = ONE.lock().await;
    if let Some(v) = fresh() {
        return Ok(v);
    }
    let mut out = read_pairs(http).await;
    // Nothing found means nothing could be read: the last answer stays, or it is said.
    if out["pairs"] == 0 {
        return C.lock().unwrap().clone().map(|x| x.1).ok_or_else(|| "The BTB pairs could not be read right now. Try again in a minute.".into());
    }
    out["tax"] = TAX.lock().unwrap().clone().map(|x| x.1).unwrap_or(Value::Null);
    *C.lock().unwrap() = Some((Instant::now(), out.clone()));
    Ok(out)
}

/// The pairs the DEX itself names for the coins BTB was paired with. The holder list of the explorer only adds to it: it
/// refused our reads from 2026-12-30 on, and the page then said there were no pairs.
async fn factory_pairs(http: &reqwest::Client) -> Vec<String> {
    let list: Vec<(String, String)> = include_str!("../data/btb-paired.txt").lines().filter(|l| l.starts_with("0x")).map(|t| (V2_FACTORY.to_string(), format!("{}{}{}", sel("getPair(address,address)"), arg(OPOS), arg(t)))).collect();
    calls(http, &list, "latest").await.iter().flatten().map(|p| addr(p)).filter(|p| p != ZERO).collect()
}

async fn read_pairs(http: &reqwest::Client) -> Value {
    let (mut holders, found, price) = futures::join!(holder_contracts(http), factory_pairs(http), crate::btb::btb_price(http));
    holders.extend(found);
    holders.sort();
    holders.dedup();
    let per = ["getReserves()", "token0()", "token1()", "factory()", "totalSupply()"];
    let mut list = Vec::new();
    for h in &holders {
        for s in per {
            list.push((h.clone(), sel(s)));
        }
        for who in [SAFE, DEAD, ZERO] {
            list.push((h.clone(), format!("{}{}", sel("balanceOf(address)"), arg(who))));
        }
    }
    let bn = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] });
    let (now, latest) = futures::join!(calls(http, &list, "latest"), crate::rpcpool::post(http, 1, &bn, Duration::from_secs(10)));
    struct P { pair: String, token: String, dex: &'static str, r0: U256, r1: U256, opos_first: bool, ts: U256, safe: U256, burned: U256 }
    let mut raw = Vec::new();
    let mut unknown = 0;
    for (i, h) in holders.iter().enumerate() {
        let r = &now[i * 8..i * 8 + 8];
        if r[..5].iter().any(|x| x.is_none()) {
            unknown += 1;
            continue;
        }
        let (t0, t1) = (addr(r[1].as_ref().unwrap()), addr(r[2].as_ref().unwrap()));
        if t0 != OPOS && t1 != OPOS {
            unknown += 1;
            continue;
        }
        let res = r[0].as_ref().unwrap();
        let (r0, r1, ts) = (word(res, 0), word(res, 1), word(r[4].as_ref().unwrap(), 0));
        if ts.is_zero() || r0.is_zero() || r1.is_zero() {
            continue;
        }
        let g = |x: &Option<String>| x.as_ref().map(|v| word(v, 0)).unwrap_or_default();
        raw.push(P { pair: h.clone(), opos_first: t0 == OPOS, token: if t0 == OPOS { t1 } else { t0 }, dex: dex_name(&addr(r[3].as_ref().unwrap())), r0, r1, ts, safe: g(&r[5]), burned: g(&r[6]) + g(&r[7]) });
    }
    // Token symbols (string or bytes32).
    let sym_calls: Vec<(String, String)> = raw.iter().map(|p| (p.token.clone(), sel("symbol()"))).collect();
    let syms = calls(http, &sym_calls, "latest").await;
    // Fees over the last day: sqrt(k) per LP token now against 7,200 blocks ago (needs a node with old state).
    let then = latest.ok().and_then(|v| v["result"].as_str().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())).map(|b| format!("0x{:x}", b.saturating_sub(7_200)));
    let old_calls: Vec<(String, String)> = raw.iter().flat_map(|p| [(p.pair.clone(), sel("getReserves()")), (p.pair.clone(), sel("totalSupply()"))]).collect();
    let old = match &then {
        Some(b) => calls(http, &old_calls, b).await,
        None => vec![None; old_calls.len()],
    };
    let share = |b: U256, ts: U256| if ts.is_zero() { 0.0 } else { f18(b * U256::from(10u64).pow(U256::from(18u64)) / ts) };
    let mut pairs = Vec::new();
    let (mut total_side, mut total_fees, mut day_fees, mut day_safe, mut day_seen) = (0.0, 0.0, 0.0, 0.0, 0);
    for (i, p) in raw.iter().enumerate() {
        let side = f18(if p.opos_first { p.r0 } else { p.r1 }) / 1e6;
        let k = isqrt(p.r0 * p.r1);
        let fee_share = if k > p.ts { f18((k - p.ts) * U256::from(10u64).pow(U256::from(18u64)) / k) } else { 0.0 };
        let (safe, burned) = (share(p.safe, p.ts), share(p.burned, p.ts));
        let sym = syms[i].as_deref().map(decode_symbol).filter(|s| !s.is_empty()).unwrap_or_else(|| p.token[..8].to_string());
        let day = match (&old[i * 2], &old[i * 2 + 1]) {
            (Some(r), Some(t)) if !word(t, 0).is_zero() => {
                let a = f18(isqrt(word(r, 0) * word(r, 1))) / f18(word(t, 0));
                let b = f18(k) / f18(p.ts);
                day_seen += 1;
                Some(if b > a { 2.0 * side * (1.0 - a / b) } else { 0.0 })
            }
            _ => None,
        };
        if let Some(d) = day {
            day_fees += d;
            day_safe += d * safe;
        }
        total_side += side;
        total_fees += 2.0 * side * fee_share;
        pairs.push(json!({
            "symbol": sym, "token": p.token, "pair": p.pair, "dex": p.dex,
            "btbSide": side.round(), "valueBtb": (2.0 * side).round(), "valueUsd": price.map(|x| crate::pools::num((2.0 * side * x * 100.0).round() / 100.0)),
            "feesBtb": (2.0 * side * fee_share).round(), "fees24hBtb": day.map(|d| (d * 100.0).round() / 100.0),
            "lpSafe": (safe * 1000.0).round() / 10.0, "lpBurned": (burned * 1000.0).round() / 10.0, "lpOther": ((1.0 - safe - burned).max(0.0) * 1000.0).round() / 10.0,
        }));
    }
    pairs.sort_by(|a, b| b["btbSide"].as_f64().partial_cmp(&a["btbSide"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    let out = json!({
        "pairs": pairs.len(), "btbUsd": price,
        "totals": { "btbSide": total_side.round(), "valueBtb": (2.0 * total_side).round(), "valueUsd": price.map(|x| crate::pools::num((2.0 * total_side * x).round())),
            "feesBtb": total_fees.round(), "fees24hBtb": (day_seen > 0).then(|| (day_fees * 100.0).round() / 100.0), "fees24hSafeBtb": (day_seen > 0).then(|| (day_safe * 100.0).round() / 100.0) },
        "list": pairs, "otherHolders": unknown,
        "how": "Every BTB pool pair on Ethereum (Uniswap V2 style, found from the pool token's holders). A pair holds equal value on both sides, so it is worth twice its BTB side. Fees are what the 0.3% swap fee added since the pair opened; lpSafe is the BTB Safe's share of the LP, lpBurned is locked forever. The 1% tax on every pool-token transfer goes to the treasury and becomes the Friday BTB payout.",
    });
    out
}

/// An ERC-20 symbol() answer: an ABI string, or bytes32 (like MKR).
fn decode_symbol(h: &str) -> String {
    let bytes = hex::decode(h).unwrap_or_default();
    if bytes.len() >= 96 && word(h, 0) == U256::from(32u64) {
        let n = word(h, 1).to::<usize>().min(64);
        return String::from_utf8_lossy(&bytes[64..64 + n]).to_string();
    }
    String::from_utf8_lossy(&bytes[..bytes.len().min(32)]).trim_end_matches('\0').to_string()
}

// ── Seeding a new BTB pair (the old /opos-seed page, now a builder any wallet or the Safe can sign) ──────────

const USDC: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
const BTB: &str = "0x88888888c90cd71b35830dabfd24743dbc135b51";
const V2_FACTORY: &str = "0x5c69bee701ef814a2b6a3edd4b1652cb9cc5aa6f";
const V2_ROUTER: &str = "0x7a250d5630b4cf539739df2c5dac4c659f2488d";
/// A bot profits on a fresh pool only when its opening price is off by more than the round trip (1% tax and 0.3% fee
/// each way): price sources must agree inside this band, or the token waits.
const ARB_BAND: f64 = 0.013;
/// Our own buy must not move the token more than this.
const MAX_IMPACT: f64 = 0.005;
/// Pairs whose price sets the pool token's reference price (UNI, AAVE, LINK, PENDLE, LDO).
const REFERENCE: [&str; 5] = ["0x1f9840a85d5af5bf1d1762f925bdaddc4201f984", "0x7fc66500c84a76ad7e9c93437bfc5ac33e2ddae9", "0x514910771af9ca656af840dff83e8264ecf986ca", "0x808507121b80c02388fad14726482e061b8da827", "0x5a98fcbea516cf06857215779fd812ca3bef1b32"];

async fn llama(http: &reqwest::Client, tokens: &[&str]) -> std::collections::HashMap<String, f64> {
    let ids: Vec<String> = tokens.iter().map(|t| format!("ethereum:{t}")).collect();
    let v: Value = match http.get(format!("https://coins.llama.fi/prices/current/{}", ids.join(","))).timeout(Duration::from_secs(10)).send().await {
        Ok(r) => r.json().await.unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    v["coins"].as_object().map(|o| o.iter().filter_map(|(k, x)| Some((k.trim_start_matches("ethereum:").to_lowercase(), x["price"].as_f64()?))).collect()).unwrap_or_default()
}

fn units_of(x: f64, dec: u32) -> U256 {
    let s = format!("{:.*}", dec.min(18) as usize, x.max(0.0));
    crate::swap::to_base_units(&s, dec).parse::<U256>().unwrap_or_default()
}

/// The pool token's USD price from the reference pairs (median of what each implies), checked against BTB's own price.
async fn opos_usd(http: &reqwest::Client) -> Result<f64, String> {
    let mut list = Vec::new();
    for t in REFERENCE {
        list.push((V2_FACTORY.to_string(), format!("{}{}{}", sel("getPair(address,address)"), arg(OPOS), arg(t))));
    }
    let pairs = calls(http, &list, "latest").await;
    let pairs: Vec<(String, String)> = pairs.iter().zip(REFERENCE).filter_map(|(p, t)| Some((addr(p.as_ref()?), t.to_string()))).collect();
    let mut reads = Vec::new();
    for (p, t) in &pairs {
        reads.push((p.clone(), sel("getReserves()")));
        reads.push((p.clone(), sel("token0()")));
        reads.push((t.clone(), sel("decimals()")));
    }
    let (r, prices, btb) = futures::join!(calls(http, &reads, "latest"), llama(http, &REFERENCE), crate::btb::btb_price(http));
    let mut implied = Vec::new();
    for (i, (_, t)) in pairs.iter().enumerate() {
        let (Some(res), Some(t0), Some(dec), Some(px)) = (&r[i * 3], &r[i * 3 + 1], &r[i * 3 + 2], prices.get(t)) else { continue };
        let opos_first = addr(t0) == OPOS;
        let (r0, r1) = (word(res, 0), word(res, 1));
        let (o, other) = if opos_first { (r0, r1) } else { (r1, r0) };
        let d = word(dec, 0).to::<u32>();
        if o.is_zero() {
            continue;
        }
        let other_f = other.to_string().parse::<f64>().unwrap_or(0.0) / 10f64.powi(d as i32);
        implied.push(other_f * px / f18(o));
    }
    implied.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = *implied.get(implied.len() / 2).ok_or("could not read the reference pairs")?;
    if let Some(b) = btb {
        let gap = median / (b / 1e6) - 1.0;
        if gap.abs() > 0.10 {
            return Err(format!("The BTB price and the pairs disagree by {:.1}%: check the BTB pools first.", gap * 100.0));
        }
    }
    Ok(median)
}

/// `build_btb_pair_seed`: open a new BTB pair on Uniswap V2 with `usd` on each side, the LP to the BTB Safe. Buys the
/// token with USDC, mints the pool token from BTB, and adds liquidity, all in one link. Refuses a token whose prices
/// disagree or whose market is too thin, so a bot cannot take the difference.
pub async fn build_seed(a: &serde_json::Map<String, Value>, http: &reqwest::Client) -> Result<Value, crate::tools::ToolError> {
    use crate::tools::{bad, opt_str, ToolError};
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required (the wallet or Safe that pays)"))?.to_lowercase();
    let token = opt_str(a, "token")?.ok_or_else(|| bad("token is required (its Ethereum address)"))?.to_lowercase();
    let usd = a.get("usd").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(100.0);
    let ok_addr = |x: &str| x.len() == 42 && x.starts_with("0x") && x[2..].chars().all(|c| c.is_ascii_hexdigit());
    if !ok_addr(&wallet) || !ok_addr(&token) {
        return Err(bad("wallet and token must be 0x addresses"));
    }
    if !(10.0..=2_000.0).contains(&usd) {
        return Err(bad("usd must be between 10 and 2000 per side"));
    }
    let info = calls(http, &[(token.clone(), sel("decimals()")), (token.clone(), sel("symbol()")), (V2_FACTORY.to_string(), format!("{}{}{}", sel("getPair(address,address)"), arg(OPOS), arg(&token)))], "latest").await;
    let dec = info[0].as_ref().map(|d| word(d, 0).to::<u32>()).ok_or_else(|| ToolError("That is not a token on Ethereum.".into()))?;
    let symbol = info[1].as_deref().map(decode_symbol).unwrap_or_else(|| token[..8].to_string());
    if let Some(p) = info[2].as_ref().map(|x| addr(x)).filter(|p| p != ZERO) {
        let r = calls(http, &[(p.clone(), sel("getReserves()"))], "latest").await;
        if r[0].as_ref().is_some_and(|x| !word(x, 0).is_zero()) {
            return Err(ToolError(format!("BTB / {symbol} already has a funded pair ({p}). Adding to it at a different price would be arbitraged.")));
        }
    }
    // Three prices: a small and a full KyberSwap buy (market and our impact) and DefiLlama.
    let small = crate::swap::kyber_quote(http, 1, USDC, &token, "20000000", dec, 6, None).await.map_err(|e| ToolError(format!("No KyberSwap route for {symbol}: {e}")))?;
    let full_in = units_of(usd * 1.02, 6);
    let full = crate::swap::kyber_quote(http, 1, USDC, &token, &full_in.to_string(), dec, 6, None).await.map_err(ToolError)?;
    let one = [token.as_str()];
    let (ll, oposusd) = futures::join!(llama(http, &one), opos_usd(http));
    let oposusd = oposusd.map_err(ToolError)?;
    let tokf = |raw: &str| raw.parse::<f64>().unwrap_or(0.0) / 10f64.powi(dec as i32);
    let market = 20.0 / tokf(&small.amount_out);
    let paid = usd * 1.02 / tokf(&full.amount_out);
    let impact = paid / market - 1.0;
    let llp = ll.get(&token).copied();
    let agree = llp.map(|l| (market / l - 1.0).abs());
    let mut problems = Vec::new();
    match agree {
        Some(g) if g > ARB_BAND => problems.push(format!("KyberSwap (${market:.6}) and DefiLlama (${:.6}) disagree by {:.2}%", llp.unwrap_or(0.0), g * 100.0)),
        None => problems.push("DefiLlama has no price for it, so the price cannot be checked".to_string()),
        _ => {}
    }
    if impact.abs() > MAX_IMPACT {
        problems.push(format!("a ${usd:.0} buy moves it {:.2}%", impact * 100.0));
    }
    if !problems.is_empty() {
        return Err(ToolError(format!("Not seeding {symbol}: {}. A pair opened off price is arbitraged at once.", problems.join("; "))));
    }
    let token_amount = units_of(usd / market, dec);
    let treasury = wallet == TREASURY;
    // A sender other than the treasury pays the 1% tax on the way into the pair: send enough that the pair still gets the priced amount.
    let opos_amount = units_of(usd / oposusd, 18) * U256::from(10_000u64) / U256::from(if treasury { 10_000u64 } else { 9_900u64 });
    let btb_in = (opos_amount + U256::from(999_999u64)) / U256::from(1_000_000u64);
    let slug = crate::swap::kyber_slug(1).unwrap_or("ethereum");
    let built = crate::swap::kyber_fetch(http, &format!("{slug}/api/v1/route/build"), "", Some(&json!({ "routeSummary": full.route_summary, "sender": wallet, "recipient": wallet, "slippageTolerance": 100 }))).await.map_err(ToolError)?;
    let router = built["data"]["routerAddress"].as_str().map(str::to_lowercase).unwrap_or_else(|| full.router.to_lowercase());
    let swap_data = built["data"]["data"].as_str().ok_or_else(|| ToolError("KyberSwap did not build the buy".into()))?.to_string();
    let deadline = U256::from(chrono::Utc::now().timestamp() as u64 + 3_600);
    let min = |x: U256| x * U256::from(9_950u64) / U256::from(10_000u64);
    let approve = |spender: &str, amt: U256| format!("0x{}{}{}", sel("approve(address,uint256)"), arg(spender), format!("{amt:064x}"));
    let add = format!(
        "0x{}{}{}{:064x}{:064x}{:064x}{:064x}{}{:064x}",
        sel("addLiquidity(address,address,uint256,uint256,uint256,uint256,address,uint256)"), arg(OPOS), arg(&token), opos_amount, token_amount, min(opos_amount), min(token_amount), arg(SAFE), deadline
    );
    let steps: Vec<(String, String, String)> = vec![
        (format!("Approve {:.2} USDC for the buy", usd * 1.02), USDC.into(), approve(&router, full_in)),
        (format!("Buy {symbol} with USDC"), router.clone(), swap_data),
        (format!("Approve {} BTB for the pool token", btb_in / U256::from(10u64).pow(U256::from(18u64))), BTB.into(), approve(OPOS, btb_in)),
        ("Mint the pool token from BTB".into(), OPOS.into(), format!("0x{}{:064x}", sel("mint(uint256)"), btb_in)),
        (format!("Approve {symbol} for Uniswap"), token.clone(), approve(V2_ROUTER, token_amount)),
        ("Approve the pool token for Uniswap".into(), OPOS.into(), approve(V2_ROUTER, opos_amount)),
        (format!("Add BTB / {symbol} liquidity (LP to the BTB Safe)"), V2_ROUTER.into(), add),
    ];
    let plan: Vec<crate::sim::Step> = steps.iter().map(|(_, to, data)| crate::sim::Step { to, data, value: 0 }).collect();
    let sims = crate::sim::steps(http, 1, &wallet, &plan).await;
    let txs: Vec<Value> = steps.iter().enumerate().map(|(i, (label, to, data))| json!({ "step": i + 1, "label": label, "chainId": 1, "from": wallet, "to": to, "data": data, "value": "0x0" })).collect();
    let r = json!({
        "chainId": 1, "wallet": wallet, "token": token, "symbol": symbol,
        "prices": { "kyberUsd": market, "llamaUsd": llp, "ourBuyImpactPct": (impact * 10_000.0).round() / 100.0, "poolTokenUsd": oposusd },
        "perSideUsd": usd, "tokenAmount": crate::lite::format_units(&token_amount.to_string(), dec as usize), "btbIn": crate::lite::format_units(&btb_in.to_string(), 18),
        "lpTo": SAFE, "taxPaid": !treasury,
        "simulation": crate::sim::summary(&sims), "transactions": txs, "noXp": true,
        "notes": ["Seven steps, in order. The LP goes to the BTB Safe.", if treasury { "Sent from the treasury: no tax on the way in." } else { "Sent from a wallet other than the treasury: 1% tax on the pool token is added so the pair gets the priced amount." }, "Nothing was signed or sent."],
    });
    let per: Vec<Option<Value>> = sims.iter().map(|s| Some(s.clone())).collect();
    Ok(crate::signlink::with_sign_link(r, &format!("Seed BTB / {symbol} pair"), &wallet, &per, None))
}

pub fn definitions() -> Vec<Value> {
    vec![json!({
        "name": "build_btb_pair_seed",
        "description": "Treasury tool: open a new BTB pool pair on Uniswap V2 (Ethereum) with `usd` on each side (default 100), LP to the BTB Safe. Buys the token with USDC, mints the pool token from BTB, adds liquidity; one sign link, dry run step by step. Refuses a token whose prices disagree by more than 1.3% or whose buy moves it more than 0.5%, and a token that already has a funded pair.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "description": "The wallet or Safe that pays (holds USDC and BTB)." },
            "token": { "type": "string", "description": "The token's Ethereum address." },
            "usd": { "type": "number", "description": "USD per side, 10 to 2000. Default 100." } }, "required": ["wallet", "token"], "additionalProperties": false },
        "annotations": { "readOnlyHint": true, "openWorldHint": true },
    }), json!({
        "name": "btb_pairs",
        "description": "Every BTB pool pair on Ethereum: what each holds (in BTB and USD), the swap fees it earned since it opened and in the last day, who owns its LP (the BTB Safe, burned, others), and the 1% pool-token tax the treasury collected (last day, week, all time) that becomes the Friday BTB payout.",
        "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        "annotations": { "readOnlyHint": true, "openWorldHint": true },
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn symbols_and_math() {
        let s = format!("{:064x}{:064x}{}", 32, 3, format!("{:0<64}", hex::encode("UNI")));
        assert_eq!(decode_symbol(&s), "UNI");
        assert_eq!(decode_symbol(&format!("{:0<64}", hex::encode("MKR"))), "MKR");
        assert_eq!(isqrt(U256::from(144u64)), U256::from(12u64));
    }
}
