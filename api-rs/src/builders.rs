//! Transactions built for a wallet to sign: swaps (KyberSwap), Aave V3 lend and withdraw, vault deposit and
//! withdraw, and cross-chain swaps (LI.FI). Ports of src/lib/mcp/build.ts, aave.ts, vaults.ts and bridge.ts: same
//! steps, labels, dry runs and sign links. Nothing here signs or sends.

use crate::lite::{format_units, token_chain_id};
use crate::pools::{js_round, num};
use crate::signlink::with_sign_link;
use crate::swap::{self, kyber_fetch, kyber_slug, to_base_units, Catalog};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::time::Duration;

// ---- encoding and chain reads ----

fn pad_addr(a: &str) -> String {
    format!("{:0>64}", a.trim_prefix("0x").to_lowercase())
}
pub(crate) fn pad_u(x: u128) -> String {
    format!("{x:064x}")
}
pub(crate) fn is_addr(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}
fn hex_u128(h: &str) -> u128 {
    let t = h.trim_prefix("0x").trim_start_matches('0');
    if t.len() > 32 { u128::MAX } else { u128::from_str_radix(if t.is_empty() { "0" } else { t }, 16).unwrap_or(0) }
}
pub(crate) fn units(raw: u128, dec: u32) -> String {
    format_units(&raw.to_string(), dec as usize)
}
pub(crate) fn parse_units(amount: &str, dec: u32) -> Result<u128, ToolError> {
    to_base_units(amount, dec).parse::<u128>().map_err(|_| ToolError("amount is too large".into()))
}
pub(crate) fn is_decimal(s: &str) -> bool {
    let (i, f) = s.split_once('.').unwrap_or((s, "0"));
    !i.is_empty() && !f.is_empty() && i.chars().chain(f.chars()).all(|c| c.is_ascii_digit())
}

async fn read_u(http: &reqwest::Client, chain: i64, to: &str, data: String) -> Result<u128, ToolError> {
    swap::eth_call(http, chain, to, &data, None).await.map(|h| hex_u128(&h)).map_err(ToolError)
}
async fn read_addr(http: &reqwest::Client, chain: i64, to: &str, data: &str) -> Result<String, ToolError> {
    let h = swap::eth_call(http, chain, to, data, None).await.map_err(ToolError)?;
    let h = h.trim_prefix("0x");
    if h.len() < 64 {
        return Err(ToolError("unexpected answer from the contract".into()));
    }
    Ok(format!("0x{}", &h[24..64]))
}
pub(crate) async fn balance_of(http: &reqwest::Client, chain: i64, token: &str, owner: &str) -> Result<u128, ToolError> {
    read_u(http, chain, token, format!("0x70a08231{}", pad_addr(owner))).await
}
pub(crate) async fn allowance(http: &reqwest::Client, chain: i64, token: &str, owner: &str, spender: &str) -> Result<u128, ToolError> {
    read_u(http, chain, token, format!("0xdd62ed3e{}{}", pad_addr(owner), pad_addr(spender))).await
}
pub(crate) async fn decimals(http: &reqwest::Client, chain: i64, token: &str) -> Result<u32, ToolError> {
    read_u(http, chain, token, "0x313ce567".into()).await.map(|d| d as u32)
}
pub(crate) async fn symbol(http: &reqwest::Client, chain: i64, token: &str) -> String {
    swap::eth_call(http, chain, token, "0x95d89b41", None).await.ok().and_then(|h| swap::decode_string(&h)).unwrap_or_else(|| "?".into())
}
pub(crate) async fn native_balance(http: &reqwest::Client, chain: i64, owner: &str) -> u128 {
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBalance", "params": [owner, "latest"] }), Duration::from_secs(12)).await.ok();
    r.and_then(|v| v["result"].as_str().map(hex_u128)).unwrap_or(0)
}
pub(crate) fn approve_data(spender: &str, amount: u128) -> String {
    format!("0x095ea7b3{}{}", pad_addr(spender), pad_u(amount))
}

/// A dry run of the final step from the wallet (build.ts simulate), worded like viem's messages.
/// Dry run of every step in order (sim::steps); the result goes on the last step.
pub(crate) async fn flow(http: &reqwest::Client, chain: i64, wallet: &str, calls: &[Call]) -> Value {
    let steps: Vec<crate::sim::Step> = calls.iter().map(|c| crate::sim::Step { to: &c.to, data: &c.data, value: c.value }).collect();
    crate::sim::summary(&crate::sim::steps(http, chain, wallet, &steps).await)
}

pub(crate) struct Call {
    pub(crate) to: String,
    pub(crate) data: String,
    pub(crate) value: u128,
    pub(crate) gas: Option<String>,
    pub(crate) label: String,
}

pub(crate) fn tx_out(calls: &[Call], chain: i64, from: &str) -> Value {
    Value::Array(
        calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut m = Map::new();
                m.insert("step".into(), json!(i + 1));
                m.insert("label".into(), json!(c.label));
                m.insert("chainId".into(), json!(chain));
                m.insert("from".into(), json!(from));
                m.insert("to".into(), json!(c.to));
                m.insert("data".into(), json!(c.data));
                m.insert("value".into(), json!(format!("0x{:x}", c.value)));
                if let Some(g) = &c.gas {
                    m.insert("gas".into(), json!(g));
                }
                Value::Object(m)
            })
            .collect(),
    )
}

fn round2(x: f64) -> Value {
    num(js_round(x * 100.0) / 100.0)
}
pub(crate) fn wallet_arg(a: &Map<String, Value>) -> Result<String, ToolError> {
    let w = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
    if !is_addr(&w) {
        return Err(bad("wallet must be a 0x address"));
    }
    Ok(w)
}
fn last_sim(n: usize, sim: &Value) -> Vec<Option<Value>> {
    (0..n).map(|i| (i + 1 == n).then(|| sim.clone())).collect()
}

// ---- build_swap ----

pub async fn build_swap(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let token_in = opt_str(a, "tokenIn")?.ok_or_else(|| bad("tokenIn is required"))?;
    let token_out = opt_str(a, "tokenOut")?.ok_or_else(|| bad("tokenOut is required"))?;
    // Symbols ("USDC") are looked up on the chain, so people and agents need not find addresses first.
    let (token_in, token_out) = futures::join!(crate::swap::resolve_token(http, ctx.tokens, &token_in, &chain_in), crate::swap::resolve_token(http, ctx.tokens, &token_out, &chain_in));
    let (token_in, token_out) = (token_in?, token_out?);
    let mut amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let wallet = wallet_arg(a)?;
    let recipient = opt_str(a, "recipient")?.unwrap_or_else(|| wallet.clone());
    let slippage = a.get("slippageBps").and_then(|v| v.as_f64()).unwrap_or(50.0).clamp(1.0, 3000.0) as u32;
    let native = |t: &str| matches!(t.to_lowercase().as_str(), "eth" | "bnb" | "native" | "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee");
    let chain = token_chain_id(&chain_in).filter(|c| kyber_slug(*c).is_some()).ok_or_else(|| {
        ToolError(format!("Swaps are not available on \"{chain_in}\". Chains: ethereum, bsc, polygon, arbitrum, optimism, base, avalanche, linea, berachain, ronin, unichain, hyperevm, plasma, etherlink, monad, megaeth, robinhood, arc."))
    })?;
    let (in_native, out_native) = (native(&token_in), native(&token_out));
    if !in_native && !is_addr(&token_in) {
        return Err(ToolError("tokenIn must be a token address or \"ETH\" for the native coin.".into()));
    }
    if !out_native && !is_addr(&token_out) {
        return Err(ToolError("tokenOut must be a token address or \"ETH\" for the native coin.".into()));
    }
    if amount == "max" {
        if in_native {
            return Err(ToolError("\"max\" is for tokens: the native coin also pays gas, so give an amount.".into()));
        }
        let bal = balance_of(http, chain, &token_in, &wallet).await?;
        if bal == 0 {
            return Err(ToolError("The wallet holds none of tokenIn on this chain. Check wallet_tokens for where it is.".into()));
        }
        amount = units(bal, decimals(http, chain, &token_in).await?);
    } else if !is_decimal(&amount) {
        return Err(bad("amount must be a number of whole units or \"max\""));
    }
    let dec_in = if in_native { 18 } else { decimals(http, chain, &token_in).await? };
    let dec_out = if out_native { 18 } else { decimals(http, chain, &token_out).await? };
    let raw = parse_units(&amount, dec_in)?;
    if raw == 0 {
        return Err(ToolError("amount must be above zero.".into()));
    }
    let rl = recipient.to_lowercase();
    if !is_addr(&recipient) {
        return Err(bad("recipient must be a 0x address."));
    }
    if rl == "0x0000000000000000000000000000000000000000" || rl.ends_with("dead") && rl.trim_start_matches("0x").trim_end_matches("dead").chars().all(|c| c == '0') {
        return Err(ToolError("recipient is a burn address: anything sent there is gone for good. BTB does not build that.".into()));
    }
    // ETH <-> its wrapped token is 1:1 on the token contract itself: no route, no fee.
    let weth = crate::tokens::wrapped_native(chain);
    if let Some(w) = weth.filter(|w| (in_native && token_out.eq_ignore_ascii_case(w)) || (out_native && token_in.eq_ignore_ascii_case(w))) {
        let wrap = in_native;
        let data = if wrap { "0xd0e30db0".to_string() } else { format!("0x2e1a7d4d{}", pad_u(raw)) };
        let label = if wrap { format!("Wrap {amount} ETH into WETH (1:1, no fee)") } else { format!("Unwrap {amount} WETH into ETH (1:1, no fee)") };
        let calls = vec![Call { to: w.to_string(), data, value: if wrap { raw } else { 0 }, gas: None, label: label.clone() }];
        let have = if wrap { native_balance(http, chain, &wallet).await } else { balance_of(http, chain, w, &wallet).await? };
        let sim = if have >= raw { flow(http, chain, &wallet, &calls).await } else { json!({ "status": "skipped", "reason": format!("The wallet holds {}, less than {amount}.", units(have, 18)) }) };
        if recipient.to_lowercase() != wallet.to_lowercase() {
            return Err(ToolError("Wrapping and unwrapping pay the sender's own wallet; leave recipient out.".into()));
        }
        let r = json!({
            "chainId": chain, "wallet": wallet, "recipient": recipient,
            "quote": { "amountIn": amount, "symbolIn": if wrap { "ETH" } else { "WETH" }, "amountOut": amount, "symbolOut": if wrap { "WETH" } else { "ETH" }, "minReceived": amount, "priceImpactPct": 0, "btbFeePct": 0, "route": "WETH contract (wrap and unwrap 1:1)" },
            "balanceOk": have >= raw, "simulation": sim, "transactions": tx_out(&calls, chain, &wallet), "warnings": [],
            "notes": ["Wrapping is not a trade: the WETH contract holds ETH 1:1. No BTB fee.", "Nothing was signed or sent."],
        });
        let sims = last_sim(1, &r["simulation"]);
        return Ok(with_sign_link(r, &label, &wallet, &sims, None));
    }
    let tin = if in_native { "ETH" } else { token_in.as_str() };
    let tout = if out_native { "ETH" } else { token_out.as_str() };
    let q = swap::kyber_quote(http, chain, tin, tout, &raw.to_string(), dec_out, dec_in, Some(swap::BTB_SWAP_FEE_BPS)).await.map_err(ToolError)?;
    let slug = kyber_slug(chain).unwrap_or("");
    let built = kyber_fetch(http, &format!("{slug}/api/v1/route/build"), "", Some(&json!({ "routeSummary": q.route_summary, "sender": wallet, "recipient": recipient, "slippageTolerance": slippage }))).await.map_err(|e| ToolError(format!("KyberSwap build {e}")))?;
    if built["code"].as_i64() != Some(0) {
        return Err(ToolError(built["message"].as_str().unwrap_or("Build error").to_string()));
    }
    let d = &built["data"];
    let router = d["routerAddress"].as_str().map(String::from).unwrap_or_else(|| q.router.clone());
    let value: u128 = d["transactionValue"].as_str().or(d["value"].as_str()).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut calls = Vec::new();
    let mut balance_ok;
    let bal_in: u128;
    let mut symbol_in = swap::native_symbol(chain).to_string();
    if in_native {
        bal_in = native_balance(http, chain, &wallet).await;
        balance_ok = bal_in >= raw;
    } else {
        let (sym, bal, allow) = futures::join!(symbol(http, chain, &token_in), balance_of(http, chain, &token_in, &wallet), allowance(http, chain, &token_in, &wallet, &router));
        symbol_in = sym;
        bal_in = bal?;
        balance_ok = bal_in >= raw;
        if allow? < raw {
            calls.push(Call { to: token_in.clone(), data: approve_data(&router, raw), value: 0, gas: None, label: format!("Approve exactly {amount} {symbol_in} for the KyberSwap router") });
        }
    }
    let swap_data = d["data"].as_str().unwrap_or("0x").to_string();
    calls.push(Call { to: router.clone(), data: swap_data.clone(), value, gas: d["gas"].as_str().map(String::from).or_else(|| d["gas"].as_u64().map(|g| g.to_string())), label: format!("Swap {amount} {symbol_in} on KyberSwap ({})", q.route) });
    let sim = if balance_ok { flow(http, chain, &wallet, &calls).await } else { json!({ "status": "skipped", "reason": "The wallet does not hold enough of tokenIn." }) };
    if !balance_ok {
        balance_ok = false;
    }
    let (symbol_out, grade) = futures::join!(
        async { if out_native { swap::native_symbol(chain).to_string() } else { let s = symbol(http, chain, &token_out).await; if s == "?" { "?".into() } else { s } } },
        async { if out_native { None } else { crate::tools::token_grade(ctx, Some(chain), &token_out).await } }
    );
    let fee = swap::BTB_SWAP_FEE_BPS as f64 / 100.0;
    let mut warnings: Vec<String> = Vec::new();
    if q.amount_out_usd > 0.0 && q.gas_usd / q.amount_out_usd > 0.05 {
        warnings.push(format!("Gas (about ${}) is {}% of what this swap returns (about ${}). A bigger amount, or a cheaper chain, wastes less.", crate::pools::num_text(js_round(q.gas_usd * 100.0) / 100.0), js_round(q.gas_usd / q.amount_out_usd * 100.0), crate::pools::num_text(js_round(q.amount_out_usd * 100.0) / 100.0)));
    }
    if rl != wallet.to_lowercase() {
        warnings.push(format!("The output goes to {recipient}, not to the signing wallet. Check that address with the person before they sign."));
    }
    // Price impact against market prices, leaving out the 1% fee (KyberSwap's own figure is often 0).
    let (pin, pout) = futures::join!(swap::token_meta(http, ctx.tokens, chain, tin), swap::token_meta(http, ctx.tokens, chain, tout));
    let (pin, pout) = (pin.ok().and_then(|m| m.2), pout.ok().and_then(|m| m.2));
    let in_usd = pin.map(|p| amount.parse::<f64>().unwrap_or(0.0) * p);
    let out_human = q.amount_out.parse::<f64>().unwrap_or(0.0) / 10f64.powi(dec_out as i32);
    let out_usd = pout.map(|p| out_human * p).or(Some(q.amount_out_usd).filter(|x| *x > 0.0));
    let impact = match (in_usd, out_usd) {
        (Some(i), Some(o)) if i > 0.0 && o > 0.0 => (js_round((1.0 - o / (1.0 - fee / 100.0) / i) * 1000.0) / 10.0).max(0.0),
        _ => q.price_impact,
    };
    if impact > 4.0 {
        warnings.push(format!("Price impact {}%: the pools are thin for this size and the person gets that much less than market value. Suggest a smaller amount.", crate::pools::num_text(impact)));
    }
    let min_raw = q.amount_out.parse::<u128>().unwrap_or(0) * (10_000 - slippage as u128) / 10_000;
    // No paid scan: the free GoPlus check stands in.
    let grade = match grade {
        Some(g) => Some(json!({ "score": g.score.map(num), "honeypot": g.honeypot, "flags": g.flags, "source": "btb.finance scan" })),
        None if !out_native => {
            let mut qa = Map::new();
            qa.insert("chain".into(), json!(chain.to_string()));
            qa.insert("token".into(), json!(token_out));
            crate::lite::quick_token_check(&qa, http).await.ok().map(|c| json!({ "honeypot": c["honeypot"], "flags": c["flags"], "verdict": c["verdict"], "source": "GoPlus (free check)" }))
        }
        None => None,
    };
    let warnings = json!(warnings);
    let n = calls.len();
    let r = json!({
        "chainId": chain, "wallet": wallet, "recipient": recipient,
        "quote": {
            "amountIn": amount, "symbolIn": symbol_in, "amountOut": q.amount_out_formatted, "symbolOut": symbol_out, "amountOutRaw": q.amount_out,
            "amountOutExact": units(q.amount_out.parse::<u128>().unwrap_or(0), dec_out), "minReceived": units(min_raw, dec_out),
            "amountInUsd": round2(in_usd.unwrap_or(0.0)), "amountOutUsd": round2(out_usd.unwrap_or(q.amount_out_usd)), "priceImpactPct": num(impact), "gasUsd": round2(q.gas_usd), "route": q.route, "slippageBps": slippage,
            "btbFeePct": num(fee), "btbFeeNote": format!("{}% of the output goes to BTB and is shared with BTB users every Friday. Already deducted from amountOut.", crate::pools::num_text(fee)),
        },
        "tokenOutSafety": grade,
        "warnings": warnings,
        "balanceOk": balance_ok,
        "balanceIn": units(bal_in, dec_in),
        "simulation": sim,
        "transactions": tx_out(&calls, chain, &wallet),
        "expiresInSeconds": 120,
        "notes": [
            "Sign and send the transactions in step order from the wallet; wait for each to confirm.",
            "The sign link reads the price again when it is signed. Sending these transactions yourself instead? Do it within two minutes, or build again.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    let title = format!("Swap {amount} {} for {}", r["quote"]["symbolIn"].as_str().unwrap_or(""), r["quote"]["symbolOut"].as_str().unwrap_or(""));
    let sims = last_sim(n, &r["simulation"]);
    let swap_params = json!({ "chainId": chain, "tokenIn": token_in, "tokenOut": token_out, "amount": amount, "slippageBps": slippage, "minReceived": r["quote"]["minReceived"], "symbolOut": r["quote"]["symbolOut"] });
    Ok(with_sign_link(r, &title, &wallet, &sims, Some(swap_params)))
}

// ---- Aave V3 ----

const SECONDS_PER_YEAR: f64 = 31_536_000.0;
fn apy_pct(ray: f64) -> f64 {
    js_round(((1.0 + ray / 1e27 / SECONDS_PER_YEAR).powf(SECONDS_PER_YEAR) - 1.0) * 10_000.0) / 100.0
}

/// JavaScript's Number.prototype.toPrecision(3).
fn to_precision3(x: f64) -> String {
    if x == 0.0 {
        return "0.00".into();
    }
    let e = x.abs().log10().floor() as i32;
    if e < -6 || e >= 3 {
        let s = format!("{x:.2e}");
        let (m, ex) = s.split_once('e').unwrap_or((&s, "0"));
        let exn: i32 = ex.parse().unwrap_or(0);
        return format!("{m}e{}{}", if exn >= 0 { "+" } else { "-" }, exn.abs());
    }
    let decimals = (2 - e).max(0) as usize;
    format!("{x:.decimals$}")
}

/// Aave's own contract that takes the chain's coin (ETH, BNB, POL, AVAX) as it is: WrappedTokenGatewayV3, core market first.
fn aave_gateway(chain: i64) -> Option<String> {
    let mut a = Map::new();
    a.insert("protocol".into(), json!("aave-v3"));
    a.insert("chain".into(), json!(crate::tokens::chain_name(chain)));
    let p = crate::registry::detail(&a).ok()?;
    let found = p["contracts"].as_array()?.iter().find(|c| c["chainId"].as_i64() == Some(chain) && c["name"].as_str().is_some_and(|n| n.starts_with("WrappedTokenGatewayV3")))?;
    found["address"].as_str().map(String::from)
}

/// The chain's own coin.
fn coin(chain: i64) -> &'static str {
    match chain {
        56 => "BNB",
        137 => "POL",
        43114 => "AVAX",
        _ => "ETH",
    }
}
/// The chain's own coin, when Aave takes it in place of `asset`, its wrapped form.
pub fn lends_coin(chain: i64, asset: &str) -> Option<&'static str> {
    crate::tokens::wrapped_native(chain).filter(|w| w.eq_ignore_ascii_case(asset)).and_then(|_| aave_gateway(chain)).map(|_| coin(chain))
}
fn is_coin(token: &str, chain: i64) -> bool {
    token.eq_ignore_ascii_case("native") || token.eq_ignore_ascii_case(coin(chain))
}

/// What a wallet can put into a market of `asset`: the token, and the chain's coin when `asset` is its wrapped form.
/// Each is (symbol, balance, the most that can be spent keeping gas).
pub async fn payable(http: &reqwest::Client, chain: i64, asset: &str, sym: &str, wallet: &str) -> Vec<(String, String, String)> {
    let wrapped = crate::tokens::wrapped_native(chain).is_some_and(|w| w.eq_ignore_ascii_case(asset));
    let (bal, dec, nat) = futures::join!(balance_of(http, chain, asset, wallet), decimals(http, chain, asset), async { if wrapped { native_balance(http, chain, wallet).await } else { 0 } });
    let mut out = Vec::new();
    if wrapped {
        let b = units(nat, 18);
        let max = spend_max(&chain.to_string(), "native", &b);
        out.push((coin(chain).to_string(), b, max));
    }
    if let (Ok(b), Ok(d)) = (bal, dec) {
        let b = units(b, d);
        out.push((sym.to_string(), b.clone(), b));
    }
    out
}

/// Lend the chain's coin on Aave V3 in one transaction, through Aave's own gateway: nothing to wrap, nothing to approve.
async fn build_lend_coin(chain: i64, amount_in: &str, wallet: &str, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let (http, sym) = (ctx.http, coin(chain));
    let none = || ToolError(format!("Aave has no {sym} deposit on chain {chain}."));
    let (gate, asset) = (aave_gateway(chain).ok_or_else(none)?, crate::tokens::wrapped_native(chain).ok_or_else(none)?);
    let pool = aave_pool(chain).await?;
    let (res, bal, acct) = futures::join!(reserve(http, chain, &pool, asset), native_balance(http, chain, wallet), account(http, chain, &pool, wallet));
    let (res, (has_debt, hf)) = (res?, acct?);
    if !res.active || res.frozen || res.paused {
        return Err(ToolError(format!("Aave is not taking new {sym} deposits on this chain right now.")));
    }
    let amount = parse_units(&if amount_in == "max" { spend_max(&chain.to_string(), "native", &units(bal, 18)) } else { amount_in.to_string() }, 18)?;
    if amount == 0 {
        return Err(ToolError(format!("The wallet has no {sym} to spare on this chain (a little is kept for gas).")));
    }
    let human = units(amount, 18);
    // depositETH(pool, onBehalfOf, referralCode): the aTokens go to the wallet itself.
    let calls = vec![Call { to: gate.clone(), data: format!("0x474cf53d{}{}{}", pad_addr(&pool), pad_addr(wallet), pad_u(0)), value: amount, gas: None, label: format!("Lend {human} {sym} on Aave") }];
    let short = bal <= amount;
    let sim = if short { json!({ "status": "skipped", "reason": format!("The wallet holds {} {sym}, which does not cover {human} and gas.", units(bal, 18)) }) } else { flow(http, chain, wallet, &calls).await };
    let yearly = human.parse::<f64>().unwrap_or(0.0) * res.supply_apy / 100.0;
    let r = json!({
        "chainId": chain, "protocol": "Aave V3", "action": "lend", "pool": pool, "gateway": gate, "token": { "address": asset, "symbol": sym, "decimals": 18 },
        "amount": human, "supplyApyPct": num(res.supply_apy),
        "position": { "healthFactor": hf.map(num), "hasDebt": has_debt, "earnPerYearAtCurrentRate": format!("{} {sym}", to_precision3(yearly)) },
        "simulation": sim, "transactions": tx_out(&calls, chain, wallet),
        "warnings": if short { json!([format!("Not enough {sym}: the wallet holds {} and also needs some for gas.", units(bal, 18))]) } else { json!([]) },
    });
    let sims = last_sim(1, &r["simulation"]);
    Ok(with_sign_link(r, &format!("Lend {human} {sym} on Aave"), wallet, &sims, None))
}

async fn aave_pool(chain: i64) -> Result<String, ToolError> {
    let mut a = Map::new();
    a.insert("protocol".into(), json!("aave-v3"));
    a.insert("chain".into(), json!(crate::tokens::chain_name(chain)));
    let p = crate::registry::detail(&a)?;
    p["contracts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["chainId"].as_i64() == Some(chain) && c["role"].as_str() == Some("pool"))
        .and_then(|c| c["address"].as_str().map(String::from))
        .ok_or_else(|| ToolError(format!("Aave V3 is not in the BTB registry on chain {chain}. Chains: Ethereum, Base, Arbitrum, Optimism, Polygon, Avalanche, BNB Chain.")))
}

pub(crate) async fn resolve_token(http: &reqwest::Client, cat: &Catalog, chain: i64, token: &str) -> Result<(String, String, u32), ToolError> {
    if token.eq_ignore_ascii_case("eth") || token.eq_ignore_ascii_case("native") {
        return Err(ToolError("Aave lends the wrapped coin: use WETH (or WBNB, WPOL), swapping ETH to it first with build_swap if needed.".into()));
    }
    let token = swap::official(chain, token).unwrap_or(token);
    let found = swap::find_one(http, cat, token, &chain.to_string()).await?;
    swap::one_meaning(&found, token, &chain.to_string())?;
    let t = found["tokens"].get(0).cloned().unwrap_or(Value::Null);
    let addr = t["address"].as_str().unwrap_or("");
    if !is_addr(addr) {
        return Err(ToolError(format!("No token \"{token}\" on chain {chain}. Pass its address.")));
    }
    Ok((addr.to_string(), t["symbol"].as_str().unwrap_or(token).to_string(), t["decimals"].as_u64().unwrap_or(18) as u32))
}

struct Reserve {
    a_token: String,
    supply_apy: f64,
    active: bool,
    frozen: bool,
    paused: bool,
}
async fn reserve(http: &reqwest::Client, chain: i64, pool: &str, asset: &str) -> Result<Reserve, ToolError> {
    let h = swap::eth_call(http, chain, pool, &format!("0x35ea6a75{}", pad_addr(asset)), None).await.map_err(ToolError)?;
    let h = h.trim_prefix("0x");
    let w = |i: usize| &h[i * 64..(i + 1) * 64];
    if h.len() < 64 * 9 {
        return Err(ToolError("unexpected answer from Aave".into()));
    }
    let a_token = format!("0x{}", &w(8)[24..]);
    if a_token.trim_prefix("0x").chars().all(|c| c == '0') {
        return Err(ToolError("This token is not listed on Aave V3 on this chain. lending_rates shows what is.".into()));
    }
    let cfg = u128::from_str_radix(&w(0)[32..], 16).unwrap_or(0);
    let bit = |n: u32| (cfg >> n) & 1 == 1;
    let rate = u128::from_str_radix(&w(2)[32..], 16).unwrap_or(0) as f64;
    Ok(Reserve { a_token, supply_apy: apy_pct(rate), active: bit(56), frozen: bit(57), paused: bit(60) })
}
async fn account(http: &reqwest::Client, chain: i64, pool: &str, wallet: &str) -> Result<(bool, Option<f64>), ToolError> {
    let h = swap::eth_call(http, chain, pool, &format!("0xbf92857c{}", pad_addr(wallet)), None).await.map_err(ToolError)?;
    let h = h.trim_prefix("0x");
    if h.len() < 64 * 6 {
        return Err(ToolError("unexpected answer from Aave".into()));
    }
    let debt = hex_u128(&h[64..128]);
    let hf = hex_u128(&h[320..384]);
    Ok((debt > 0, (debt > 0).then(|| js_round(hf as f64 / 1e18 * 100.0) / 100.0)))
}

pub async fn build_lend(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if crate::kamino::asked(a) {
        return crate::kamino::lend(ctx.http, a).await.map_err(ToolError);
    }
    if opt_str(a, "protocol")?.map(|p| p.to_lowercase().replace([' ', '_'], "-")).as_deref().is_some_and(|p| p == "aave-v4" || p == "v4") {
        return build_lend_v4(a, ctx).await;
    }
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required"))?;
    let amount_in = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let wallet = wallet_arg(a)?;
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    if is_coin(&token_in, chain) {
        return build_lend_coin(chain, &amount_in, &wallet, ctx).await;
    }
    let pool = aave_pool(chain).await?;
    let (asset, sym, dec) = resolve_token(http, ctx.tokens, chain, &token_in).await?;
    let (res, bal, allow, acct) = futures::join!(reserve(http, chain, &pool, &asset), balance_of(http, chain, &asset, &wallet), allowance(http, chain, &asset, &wallet, &pool), account(http, chain, &pool, &wallet));
    let (res, bal, allow, (has_debt, hf)) = (res?, bal?, allow?, acct?);
    if !res.active || res.frozen || res.paused {
        return Err(ToolError(format!("Aave is not taking new {sym} deposits on this chain right now ({}).", if res.paused { "paused" } else if res.frozen { "frozen" } else { "inactive" })));
    }
    let amount = if amount_in == "max" { bal } else { parse_units(&amount_in, dec)? };
    if amount == 0 {
        return Err(ToolError(format!("The wallet holds no {sym} on this chain.")));
    }
    let human = units(amount, dec);
    let mut calls = Vec::new();
    if allow < amount {
        calls.push(Call { to: asset.clone(), data: approve_data(&pool, amount), value: 0, gas: None, label: format!("Approve exactly {human} {sym} for Aave") });
    }
    let data = format!("0x617ba037{}{}{}{}", pad_addr(&asset), pad_u(amount), pad_addr(&wallet), pad_u(0));
    calls.push(Call { to: pool.clone(), data: data.clone(), value: 0, gas: None, label: format!("Lend {human} {sym} on Aave") });
    let sim = if bal < amount {
        json!({ "status": "skipped", "reason": format!("The wallet holds {} {sym}, less than {human}.", units(bal, dec)) })
    } else {
        flow(http, chain, &wallet, &calls).await
    };
    let yearly = human.parse::<f64>().unwrap_or(0.0) * res.supply_apy / 100.0;
    let n = calls.len();
    let r = json!({
        "chainId": chain, "protocol": "Aave V3", "action": "lend", "pool": pool, "token": { "address": asset, "symbol": sym, "decimals": dec },
        "amount": human, "supplyApyPct": num(res.supply_apy),
        "position": { "healthFactor": hf.map(num), "hasDebt": has_debt, "earnPerYearAtCurrentRate": format!("{} {sym}", to_precision3(yearly)) },
        "simulation": sim, "transactions": tx_out(&calls, chain, &wallet),
        "warnings": if bal < amount { json!([format!("Not enough {sym}: the wallet holds {}.", units(bal, dec))]) } else { json!([]) },
    });
    let title = format!("Lend {human} {sym} on Aave");
    let sims = last_sim(n, &r["simulation"]);
    Ok(with_sign_link(r, &title, &wallet, &sims, None))
}

/// Aave V4 Main Spoke and its Core Hub per chain (registry aave-v4).
fn aave_v4(chain: i64) -> Option<(&'static str, &'static str)> {
    match chain {
        1 => Some(("0x94e7A5dCbE816e498b89aB752661904E2F56c485", "0xCca852Bc40e560adC3b1Cc58CA5b55638ce826c9")),
        43114 => Some(("0x435272CefF93a1E657E8ABfdf0A13e95900A3a56", "0xd07369fAE4A5BB13c9Ce446B052c7867B1AbDf6e")),
        _ => None,
    }
}

/// Lend on Aave V4: approve the Spoke, then Spoke.supply(reserveId, amount, wallet). reserveId comes from the Hub's
/// asset id for the token (Hub.getAssetId, Spoke.getReserveId).
async fn build_lend_v4(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required"))?;
    let amount_in = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let wallet = wallet_arg(a)?;
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    let (spoke, hub) = aave_v4(chain).ok_or_else(|| ToolError("Aave V4 lending is built for ethereum and avalanche (the Core markets).".into()))?;
    let (asset, sym, dec) = resolve_token(http, ctx.tokens, chain, &token_in).await?;
    let asset_id = swap::eth_call(http, chain, hub, &format!("0x{}{}", crate::launchpads::selector("getAssetId(address)"), pad_addr(&asset)), None)
        .await
        .map_err(|_| ToolError(format!("Aave V4 does not list {sym} on this chain's Core market.")))?;
    let reserve_id = read_u(http, chain, spoke, format!("0x{}{}{}", crate::launchpads::selector("getReserveId(address,uint256)"), pad_addr(hub), asset_id.trim_prefix("0x"))).await
        .map_err(|_| ToolError(format!("Aave V4's main market does not take {sym} on this chain.")))?;
    let (bal, allow) = futures::join!(balance_of(http, chain, &asset, &wallet), allowance(http, chain, &asset, &wallet, spoke));
    let (bal, allow) = (bal?, allow?);
    let amount = if amount_in == "max" { bal } else { parse_units(&amount_in, dec)? };
    if amount == 0 {
        return Err(ToolError(format!("The wallet holds no {sym} on this chain.")));
    }
    let human = units(amount, dec);
    let mut calls = Vec::new();
    if allow < amount {
        calls.push(Call { to: asset.clone(), data: approve_data(spoke, amount), value: 0, gas: None, label: format!("Approve exactly {human} {sym} for Aave V4") });
    }
    let data = format!("0x{}{}{}{}", crate::launchpads::selector("supply(uint256,uint256,address)"), pad_u(reserve_id), pad_u(amount), pad_addr(&wallet));
    calls.push(Call { to: spoke.to_string(), data: data.clone(), value: 0, gas: None, label: format!("Lend {human} {sym} on Aave V4") });
    let sim = if bal < amount {
        json!({ "status": "skipped", "reason": format!("The wallet holds {} {sym}, less than {human}.", units(bal, dec)) })
    } else {
        flow(http, chain, &wallet, &calls).await
    };
    // Today's rate for this market, from the same feed as lending_rates.
    let mut q = Map::new();
    q.insert("token".into(), json!(sym));
    q.insert("protocol".into(), json!("aave"));
    let chain_name = if chain == 1 { "Ethereum" } else { "Avalanche" };
    let apy = crate::rates::lending(&q, ctx.rates, http).await.ok().and_then(|v| {
        v["markets"].as_array()?.iter().filter(|m| m["protocol"] == "Aave V4" && m["chain"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(chain_name)))
            .max_by(|x, y| x["tvlUsd"].as_f64().unwrap_or(0.0).total_cmp(&y["tvlUsd"].as_f64().unwrap_or(0.0)))
            .and_then(|m| m["supplyApyPct"].as_f64())
    });
    let yearly = apy.map(|p| to_precision3(human.parse::<f64>().unwrap_or(0.0) * p / 100.0));
    let n = calls.len();
    let r = json!({
        "chainId": chain, "protocol": "Aave V4", "action": "lend", "spoke": spoke, "hub": hub, "reserveId": reserve_id.to_string(),
        "token": { "address": asset, "symbol": sym, "decimals": dec }, "amount": human, "supplyApyPct": apy.map(num),
        "position": { "earnPerYearAtCurrentRate": yearly.map(|y| format!("{y} {sym}")) },
        "simulation": sim, "transactions": tx_out(&calls, chain, &wallet),
        "warnings": if bal < amount { json!([format!("Not enough {sym}: the wallet holds {}.", units(bal, dec))]) } else { json!([]) },
    });
    let title = format!("Lend {human} {sym} on Aave V4");
    let sims = last_sim(n, &r["simulation"]);
    Ok(with_sign_link(r, &title, &wallet, &sims, None))
}

pub async fn build_withdraw(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if crate::kamino::asked(a) {
        return crate::kamino::withdraw(ctx.http, a).await.map_err(ToolError);
    }
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required"))?;
    let amount_in = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let wallet = wallet_arg(a)?;
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    let pool = aave_pool(chain).await?;
    let (asset, sym, dec) = resolve_token(http, ctx.tokens, chain, &token_in).await?;
    let res = reserve(http, chain, &pool, &asset).await?;
    let (supplied, liquidity, acct) = futures::join!(balance_of(http, chain, &res.a_token, &wallet), balance_of(http, chain, &asset, &res.a_token), account(http, chain, &pool, &wallet));
    let (supplied, liquidity, (has_debt, hf)) = (supplied?, liquidity?, acct?);
    if supplied == 0 {
        return Err(ToolError(format!("This wallet has no {sym} lent on Aave on this chain.")));
    }
    let all = amount_in == "max";
    let amount = if all { supplied } else { parse_units(&amount_in, dec)? };
    let human = units(amount, dec);
    let data = format!("0x69328dec{}{}{}", pad_addr(&asset), if all { "f".repeat(64) } else { pad_u(amount) }, pad_addr(&wallet));
    let label = if all { format!("Withdraw all {sym} from Aave (about {human})") } else { format!("Withdraw {human} {sym} from Aave") };
    let calls = vec![Call { to: pool.clone(), data: data.clone(), value: 0, gas: None, label }];
    let sim = flow(http, chain, &wallet, &calls).await;
    let mut warnings = Vec::new();
    if amount > liquidity {
        warnings.push(format!("Aave holds only {} {sym} right now (the rest is lent out); withdraw less, or wait for repayments.", units(liquidity, dec)));
    }
    if has_debt {
        warnings.push(format!("This wallet has borrowed on Aave (health factor {}). Withdrawing collateral lowers it; below 1 the position can be liquidated.", hf.map(crate::pools::num_text).unwrap_or_else(|| "null".into())));
    }
    let r = json!({
        "chainId": chain, "protocol": "Aave V3", "action": "withdraw", "pool": pool, "token": { "address": asset, "symbol": sym, "decimals": dec },
        "amount": human, "supplyApyPct": num(res.supply_apy),
        "position": { "suppliedNow": units(supplied, dec), "withdrawableNow": units(liquidity.min(supplied), dec), "healthFactor": hf.map(num), "hasDebt": has_debt },
        "simulation": sim, "transactions": tx_out(&calls, chain, &wallet), "warnings": warnings,
    });
    let title = format!("Withdraw {sym} from Aave");
    let sims = vec![Some(r["simulation"].clone())];
    Ok(with_sign_link(r, &title, &wallet, &sims, None))
}

// ---- standard vaults (ERC-4626): Morpho's, and those of any other maker (src/vaults.rs) ----

async fn morpho_vault(http: &reqwest::Client, chain: i64, vault: &str) -> Option<(String, String)> {
    for version in ["v2", "v1"] {
        if let Ok(r) = http.get(format!("https://api.morpho.org/v0/vaults-{version}/{chain}:{vault}")).timeout(Duration::from_secs(6)).send().await
            && r.status().is_success()
            && let Ok(b) = r.json::<Value>().await
            && b["data"].is_object()
        {
            return Some((b["data"]["name"].as_str().unwrap_or("Morpho vault").to_string(), version.to_string()));
        }
    }
    // Fallback when api.morpho.org is rate-limited (429): verify ERC-4626 interface directly on-chain.
    let asset = read_addr(http, chain, vault, "0x38d52e0f").await.ok()?;
    if asset == "0x0000000000000000000000000000000000000000" {
        return None;
    }
    // totalAssets() = 0x01e1d114 must succeed on any valid ERC-4626 vault.
    let _ = read_u(http, chain, vault, "0x01e1d114".into()).await.ok()?;
    let name = swap::eth_call(http, chain, vault, "0x06fdde03", None)
        .await
        .ok()
        .and_then(|h| swap::decode_string(&h))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Vault".to_string());
    // Not from Morpho's list: another project's vault, or Morpho did not answer. maxDeposit is not believed for these
    // (Morpho V2 always says 0), the dry run decides.
    Some((name, "standard".to_string()))
}

struct Vault {
    chain: i64,
    vault: String,
    asset: String,
    sym: String,
    dec: u32,
    share_dec: u32,
    name: String,
    /// "v1" or "v2" for Morpho's own, "standard" for every other.
    version: String,
    /// Who made it, when BTB knows.
    maker: Option<String>,
}
impl Vault {
    fn unverified(&self) -> Option<String> {
        self.maker.is_none().then(|| format!("Unverified vault. {}", crate::vaults::UNVERIFIED))
    }
    fn morpho(&self) -> Option<&str> {
        (self.version != "standard").then_some(self.version.as_str())
    }
}
async fn open_vault(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<(Vault, String), ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let vault = opt_str(a, "vault")?.ok_or_else(|| bad("vault is required"))?;
    let wallet = wallet_arg(a)?;
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    if !is_addr(&vault) {
        return Err(ToolError("vault must be the vault address (compare_yield or find_vaults gives it).".into()));
    }
    let vault = vault.to_lowercase();
    let (name, version) = morpho_vault(http, chain, &vault).await.ok_or_else(|| ToolError("This is not a standard vault (ERC-4626) on this chain. Use compare_yield or find_vaults for vault addresses, or build_tx for other contracts.".into()))?;
    let maker = async { if version == "standard" { crate::vaults::maker(ctx, chain, &vault).await } else { Some("Morpho".to_string()) } };
    let (asset, share_dec, maker) = futures::join!(read_addr(http, chain, &vault, "0x38d52e0f"), decimals(http, chain, &vault), maker);
    let asset = asset?;
    if asset.eq_ignore_ascii_case(crate::vaults::GAS_COIN) {
        return Err(ToolError("This vault takes the chain's own coin, not a token. BTB does not build that yet: use the project's own site.".into()));
    }
    let (sym, dec) = futures::join!(symbol(http, chain, &asset), decimals(http, chain, &asset));
    let sym = if sym == "?" { "tokens".to_string() } else { sym };
    Ok((Vault { chain, vault, asset, sym, dec: dec?, share_dec: share_dec?, name, version, maker }, wallet))
}

/// Why BTB does not build a deposit into a vault nobody is known for: only one that took a pretended deposit and gave
/// money back passes.
fn refuse_unverified(t: crate::vaults::Tried) -> Option<&'static str> {
    use crate::vaults::Tried;
    match t {
        Tried::Back(b) if b > 0.0 => None,
        Tried::Back(_) => Some("a pretended deposit went in but nothing came back out"),
        Tried::Refused => Some("it refused a pretended deposit"),
        Tried::Open => Some("a deposit and withdrawal could not be tried on a node now"),
    }
}

/// Said whenever more than 1% would be gone, or out of reach, right after the deposit.
fn loss_warning(t: crate::vaults::Tried) -> Option<String> {
    match t {
        crate::vaults::Tried::Back(b) if b <= 0.0 => Some("Nothing came back when a withdrawal right after the deposit was tried: this vault makes you wait, or has nothing free now. Read its withdrawal rules first.".into()),
        crate::vaults::Tried::Back(b) if b < 0.99 => Some(format!("You would lose {:.1}% at once: a withdrawal right after the deposit gives back only {:.1}% of the money.", (1.0 - b) * 100.0, b * 100.0)),
        _ => None,
    }
}

pub async fn build_vault_deposit(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let amount_in = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let (v, wallet) = open_vault(a, ctx).await?;
    let (bal, allow, max_dep) = futures::join!(
        balance_of(http, v.chain, &v.asset, &wallet),
        allowance(http, v.chain, &v.asset, &wallet, &v.vault),
        read_u(http, v.chain, &v.vault, format!("0x402d267d{}", pad_addr(&wallet)))
    );
    let (bal, allow) = (bal?, allow?);
    // payWith ETH: a vault of the wrapped coin takes the coin itself, wrapped 1:1 in a first step.
    let pay_coin = match opt_str(a, "payWith")? {
        Some(p) if is_coin(&p, v.chain) => {
            if !crate::tokens::wrapped_native(v.chain).is_some_and(|w| w.eq_ignore_ascii_case(&v.asset)) {
                return Err(ToolError(format!("{} takes {}, not {}.", v.name, v.sym, coin(v.chain))));
            }
            true
        }
        _ => false,
    };
    let bal = if pay_coin { parse_units(&spend_max(&v.chain.to_string(), "native", &units(native_balance(http, v.chain, &wallet).await, 18)), 18)? } else { bal };
    let pay_sym = if pay_coin { coin(v.chain).to_string() } else { v.sym.clone() };
    let amount = if amount_in == "max" { bal } else { parse_units(&amount_in, v.dec)? };
    if amount == 0 {
        return Err(ToolError(format!("The wallet holds no {pay_sym} on this chain.")));
    }
    // Morpho V2 vaults always report maxDeposit 0 (they check caps and gates inside deposit): only V1's answer counts.
    if v.version == "v1" && max_dep.as_ref().ok() == Some(&0) {
        return Err(ToolError(format!("{} is not taking deposits from this wallet right now (it may be full or gated).", v.name)));
    }
    // In and out again, pretended: whether the money would come back, before anyone puts it in.
    let (shares, tried) = futures::join!(read_u(http, v.chain, &v.vault, format!("0xef8b30f7{}", pad_u(amount))), crate::vaults::try_now(http, v.chain, &v.vault, &v.asset, amount, Duration::from_secs(if v.maker.is_some() { 4 } else { 12 })));
    let shares = shares?;
    if v.maker.is_none() && let Some(why) = refuse_unverified(tried) {
        return Err(ToolError(format!("{} is an unverified vault and {why}, so BTB builds no deposit into it. {}", v.name, crate::vaults::UNVERIFIED)));
    }
    let human = units(amount, v.dec);
    let mut calls = Vec::new();
    if pay_coin {
        calls.push(Call { to: v.asset.clone(), data: "0xd0e30db0".into(), value: amount, gas: None, label: format!("Wrap {human} {pay_sym} into {} (1:1, no fee)", v.sym) });
    }
    if allow < amount {
        calls.push(Call { to: v.asset.clone(), data: approve_data(&v.vault, amount), value: 0, gas: None, label: format!("Approve exactly {human} {} for {}", v.sym, v.name) });
    }
    let data = format!("0x6e553f65{}{}", pad_u(amount), pad_addr(&wallet));
    calls.push(Call { to: v.vault.clone(), data: data.clone(), value: 0, gas: None, label: format!("Deposit {human} {} into {}", v.sym, v.name) });
    let sim = if bal < amount {
        json!({ "status": "skipped", "reason": format!("The wallet can spend {} {pay_sym}, less than {human}.", units(bal, v.dec)) })
    } else {
        flow(http, v.chain, &wallet, &calls).await
    };
    let n = calls.len();
    // What the vault pays on top (Merkl campaigns), so the person knows what they sign up for.
    let incentives: Vec<Value> = crate::merkl::for_address(http, v.chain, &v.vault).await.iter().map(|o| json!({ "rewardAprPct": num(js_round(o.apr * 100.0) / 100.0), "rewards": o.rewards, "what": o.name, "onlySomeUsers": o.restricted })).collect();
    let r = json!({
        "chainId": v.chain, "wallet": wallet, "vault": v.vault, "vaultName": v.name, "morphoVersion": v.morpho(), "madeBy": v.maker, "unverified": v.maker.is_none(),
        "moneyBackNowPct": if let crate::vaults::Tried::Back(b) = tried { round2(b * 100.0) } else { Value::Null }, "token": { "address": v.asset, "symbol": v.sym },
        "deposit": human, "sharesAbout": units(shares, v.share_dec),
        "rewardsOnTop": incentives,
        "simulation": sim, "transactions": tx_out(&calls, v.chain, &wallet),
        "warnings": v.unverified().into_iter().chain((bal < amount).then(|| format!("Not enough {pay_sym}: the wallet can spend {}.", units(bal, v.dec)))).chain(loss_warning(tried)).chain(crate::vaults::doubted(v.chain, &v.vault).map(|d| format!("Do not rely on this vault's numbers: {d}."))).collect::<Vec<_>>(),
        "notes": ["The shares grow in value as the vault earns; withdraw any time with build_vault_withdraw (subject to the vault having liquidity).", "Vaults carry smart-contract and curator risk. Not financial advice."],
    });
    let title = format!("Deposit {human} {} into {}", v.sym, v.name);
    let sims = last_sim(n, &r["simulation"]);
    Ok(with_sign_link(r, &title, &wallet, &sims, None))
}

pub async fn build_vault_withdraw(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let amount_in = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let (v, wallet) = open_vault(a, ctx).await?;
    let (shares, max_w) = futures::join!(balance_of(http, v.chain, &v.vault, &wallet), read_u(http, v.chain, &v.vault, format!("0xce96cb77{}", pad_addr(&wallet))));
    let shares = shares?;
    if shares == 0 {
        return Err(ToolError(format!("This wallet has nothing in {}.", v.name)));
    }
    let (value, get) = futures::join!(read_u(http, v.chain, &v.vault, format!("0x07a2d13a{}", pad_u(shares))), read_u(http, v.chain, &v.vault, format!("0x4cdad506{}", pad_u(shares))));
    let value = value?;
    // What the vault says it pays out for all shares against what they are worth: a fee for leaving shows here.
    let fee = get.ok().filter(|g| *g > 0 && value > 0).map(|g| 1.0 - g as f64 / value as f64).filter(|f| *f > 0.01);
    let all = amount_in == "max";
    let amount = if all { value } else { parse_units(&amount_in, v.dec)? };
    let human = units(amount, v.dec);
    let (data, label) = if all {
        (format!("0xba087652{}{}{}", pad_u(shares), pad_addr(&wallet), pad_addr(&wallet)), format!("Withdraw everything from {} (about {human} {})", v.name, v.sym))
    } else {
        (format!("0xb460af94{}{}{}", pad_u(amount), pad_addr(&wallet), pad_addr(&wallet)), format!("Withdraw {human} {} from {}", v.sym, v.name))
    };
    let calls = vec![Call { to: v.vault.clone(), data: data.clone(), value: 0, gas: None, label }];
    let sim = flow(http, v.chain, &wallet, &calls).await;
    // Morpho V2 vaults always report maxWithdraw 0 (liquidity is checked inside withdraw): the dry run decides there.
    let withdrawable = if v.version == "v1" { max_w.ok() } else { None };
    let r = json!({
        "chainId": v.chain, "wallet": wallet, "vault": v.vault, "vaultName": v.name, "madeBy": v.maker, "unverified": v.maker.is_none(), "token": { "address": v.asset, "symbol": v.sym },
        "withdraw": human,
        "position": { "worthNow": units(value, v.dec), "withdrawableNow": withdrawable.map(|w| json!(units(w, v.dec))).unwrap_or(json!("see the dry run")) },
        "simulation": sim, "transactions": tx_out(&calls, v.chain, &wallet),
        "warnings": withdrawable.filter(|w| amount > *w).map(|w| format!("Only {} {} can be withdrawn right now (the rest is lent out). Withdraw less, or wait.", units(w, v.dec), v.sym)).into_iter()
            .chain(fee.map(|f| format!("Leaving costs {:.1}%: the vault pays out less than the shares are worth.", f * 100.0)))
            .chain(v.unverified()).collect::<Vec<_>>(),
    });
    let title = format!("Withdraw {human} {} from {}", v.sym, v.name);
    let sims = vec![Some(r["simulation"].clone())];
    Ok(with_sign_link(r, &title, &wallet, &sims, None))
}

// ---- build_bridge (LI.FI: all mainnet EVM chains here, Solana and Sui in crosschain.rs) ----

#[derive(Clone, Debug)]
pub struct LifiChain {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub native_symbol: String,
    pub native_decimals: u32,
    pub rpc_urls: Vec<String>,
}

fn norm_chain_str(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

fn lifi_fallback_chains() -> Vec<LifiChain> {
    [
        (8453, "bas", "Base", "ETH", 18),
        (1, "eth", "Ethereum", "ETH", 18),
        (42161, "arb", "Arbitrum", "ETH", 18),
        (10, "opt", "OP Mainnet", "ETH", 18),
        (137, "pol", "Polygon", "POL", 18),
        (56, "bsc", "BNB Chain", "BNB", 18),
        (43114, "ava", "Avalanche", "AVAX", 18),
        (4663, "out", "Robinhood Chain", "ETH", 18),
        (59144, "lna", "Linea", "ETH", 18),
        (130, "uni", "Unichain", "ETH", 18),
        (146, "son", "Sonic", "S", 18),
        (80094, "ber", "Berachain", "BERA", 18),
        (999, "hyp", "HyperEVM", "HYPE", 18),
        (143, "mon", "Monad", "MON", 18),
        (57073, "ink", "Ink", "ETH", 18),
        (534352, "scl", "Scroll", "ETH", 18),
        (324, "era", "zkSync", "ETH", 18),
        (5000, "mnt", "Mantle", "MNT", 18),
        (100, "dai", "Gnosis", "xDAI", 18),
    ]
    .into_iter()
    .map(|(id, key, name, native, dec)| LifiChain {
        id,
        key: key.into(),
        name: name.into(),
        native_symbol: native.into(),
        native_decimals: dec,
        rpc_urls: Vec::new(),
    })
    .collect()
}

/// Every mainnet EVM chain LI.FI supports (cached 6 hours, popular chains pinned first).
pub async fn lifi_chains(http: &reqwest::Client) -> Vec<LifiChain> {
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<LifiChain>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, list)) = lock.lock().unwrap().as_ref()
        && at.elapsed() < Duration::from_secs(6 * 3600)
        && !list.is_empty()
    {
        return list.clone();
    }
    let mut out = Vec::new();
    if let Ok(r) = http
        .get("https://li.quest/v1/chains?chainTypes=EVM")
        .header("user-agent", "Mozilla/5.0")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        && r.status().is_success()
        && let Ok(v) = r.json::<Value>().await
    {
        for c in v["chains"].as_array().into_iter().flatten() {
            if c["mainnet"].as_bool() == Some(false) {
                continue;
            }
            let Some(id) = c["id"].as_i64().filter(|x| *x > 0) else { continue };
            let key = c["key"].as_str().unwrap_or("").to_lowercase();
            let mut name = c["name"].as_str().unwrap_or("").to_string();
            if id == 56 && name == "BSC" {
                name = "BNB Chain".into();
            } else if id == 10 && name == "OP Mainnet" {
                name = "Optimism".into();
            }
            if name.is_empty() {
                name = format!("Chain {id}");
            }
            let native_symbol = c["nativeToken"]["symbol"].as_str().unwrap_or("ETH").to_string();
            let native_decimals = c["nativeToken"]["decimals"].as_u64().unwrap_or(18) as u32;
            let rpc_urls: Vec<String> = c["metamask"]["rpcUrls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|u| u.as_str())
                .filter(|u| u.starts_with("https://") && !u.contains("${"))
                .take(3)
                .map(String::from)
                .collect();
            out.push(LifiChain { id, key, name, native_symbol, native_decimals, rpc_urls });
        }
    }
    if out.is_empty() {
        return lifi_fallback_chains();
    }
    const PINNED: &[i64] = &[8453, 1, 42161, 10, 137, 56, 43114, 4663, 59144, 130, 146, 80094, 999, 143, 57073, 534352, 324, 5000, 100];
    out.sort_by(|a, b| {
        let pa = PINNED.iter().position(|&x| x == a.id).unwrap_or(usize::MAX);
        let pb = PINNED.iter().position(|&x| x == b.id).unwrap_or(usize::MAX);
        pa.cmp(&pb).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    *lock.lock().unwrap() = Some((Instant::now(), out.clone()));
    out
}

/// Resolve any LI.FI EVM chain by numeric ID, LI.FI short key (`scl`, `era`, `mnt`, ...), or name (`scroll`, `zksync`, `base`, ...).
pub async fn resolve_lifi_chain(http: &reqwest::Client, input: &str) -> Option<LifiChain> {
    let chains = lifi_chains(http).await;
    let trimmed = input.trim();
    if let Ok(id) = trimmed.parse::<i64>() {
        if let Some(c) = chains.iter().find(|c| c.id == id) {
            return Some(c.clone());
        }
    }
    if let Some(id) = token_chain_id(trimmed) {
        if let Some(c) = chains.iter().find(|c| c.id == id) {
            return Some(c.clone());
        }
    }
    let norm = norm_chain_str(trimmed);
    let alias = match norm.as_str() {
        "bnb" | "bnbchain" | "bsc" => "bsc",
        "op" | "opmainnet" | "optimism" => "optimism",
        "matic" | "polygon" | "pol" => "polygon",
        "robinhood" | "robinhoodchain" => "robinhoodchain",
        "avax" | "avalanche" => "avalanche",
        "arb" | "arbitrum" | "arbitrumone" => "arbitrum",
        "zksyncera" | "zksync" => "zksync",
        "world" | "worldchain" => "worldchain",
        "xdai" | "gnosis" | "gnosischain" => "gnosis",
        other => other,
    };
    chains
        .iter()
        .find(|c| c.key == norm || norm_chain_str(&c.name) == norm || norm_chain_str(&c.name) == alias || c.key == alias)
        .cloned()
}

async fn bridge_rpc_post(http: &reqwest::Client, chain: &LifiChain, body: &Value) -> Result<Value, String> {
    if crate::rpcpool::has_chain(chain.id) {
        return crate::rpcpool::post(http, chain.id, body, Duration::from_secs(12)).await;
    }
    for url in &chain.rpc_urls {
        if let Ok(r) = http.post(url).json(body).timeout(Duration::from_secs(8)).send().await
            && r.status().is_success()
            && let Ok(v) = r.json::<Value>().await
            && v.get("result").is_some()
        {
            return Ok(v);
        }
    }
    Err(format!("No RPC available for {}", chain.name))
}

async fn bridge_eth_call(http: &reqwest::Client, chain: &LifiChain, to: &str, data: &str) -> Result<String, String> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": to, "data": data }, "latest"] });
    let v = bridge_rpc_post(http, chain, &body).await?;
    v["result"].as_str().map(String::from).ok_or_else(|| "missing eth_call result".into())
}

async fn lifi_token_lookup(http: &reqwest::Client, chain_id: i64, q: &str) -> Option<(String, u32)> {
    let url = format!("https://li.quest/v1/token?chain={chain_id}&token={}", swap::urlencode(q));
    let r = http.get(url).timeout(Duration::from_secs(8)).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let t: Value = r.json().await.ok()?;
    let addr = t["address"].as_str()?;
    let dec = t["decimals"].as_u64().unwrap_or(18) as u32;
    if is_addr(addr) { Some((addr.to_lowercase(), dec)) } else { None }
}

async fn lifi_resolve_token(
    http: &reqwest::Client,
    tokens: &swap::Catalog,
    chain: &LifiChain,
    raw: &str,
) -> Result<(String, u32), ToolError> {
    const ZERO: &str = "0x0000000000000000000000000000000000000000";
    let t = raw.trim();
    let tl = t.to_lowercase();
    let nat = chain.native_symbol.to_lowercase();
    if tl == "native"
        || tl == ZERO
        || tl == "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
        || tl == nat
        || (tl == "eth" && nat == "eth")
        || (tl == "matic" && nat == "pol")
    {
        return Ok((ZERO.to_string(), chain.native_decimals));
    }
    let t = swap::official(chain.id, t).unwrap_or(t);
    let tl = t.to_lowercase();
    if is_addr(t) {
        if let Some((a, dec)) = lifi_token_lookup(http, chain.id, t).await {
            return Ok((a, dec));
        }
        let dec = bridge_eth_call(http, chain, t, "0x313ce567").await.map(|h| hex_u128(&h) as u32).unwrap_or(18);
        return Ok((tl, dec));
    }
    let cs = chain.id.to_string();
    if swap::may_be_shared(http, tokens, chain.id, t).await {
        swap::one_meaning(&swap::find_one(http, tokens, t, &cs).await?, t, &cs)?;
    }
    if let Some((a, dec)) = lifi_token_lookup(http, chain.id, t).await {
        return Ok((a, dec));
    }
    let resolved = swap::resolve_token(http, tokens, t, &cs).await?;
    if matches!(resolved.to_lowercase().as_str(), "eth" | "bnb" | "native" | "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee") {
        return Ok((ZERO.to_string(), chain.native_decimals));
    }
    if is_addr(&resolved) {
        let dec = bridge_eth_call(http, chain, &resolved, "0x313ce567").await.map(|h| hex_u128(&h) as u32).unwrap_or(18);
        return Ok((resolved.to_lowercase(), dec));
    }
    Err(ToolError(format!("Could not find token \"{t}\" on {}.", chain.name)))
}

pub(crate) struct BridgeAsk<'a> {
    pub from: &'a LifiChain,
    pub to: &'a LifiChain,
    pub token_in: &'a str,
    pub token_out: &'a str,
    pub raw: u128,
    pub wallet: &'a str,
    pub payee: &'a str,
    pub slippage: f64,
}

/// What an answer says about a route, whoever signs it.
pub(crate) struct BridgeTold {
    pub quote: Value,
    pub warnings: Vec<String>,
    pub sym_in: String,
    pub sym_out: String,
    pub out: String,
    pub min: String,
    pub out_decimals: u32,
}

pub(crate) fn bridge_slippage(a: &Map<String, Value>) -> f64 {
    a.get("slippageBps").and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok())).unwrap_or(100.0).clamp(10.0, 3000.0)
}

fn bridge_integrator() -> String {
    std::env::var("LIFI_INTEGRATOR").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "btb-finance".into())
}

fn bridge_fee() -> Option<f64> {
    std::env::var("LIFI_FEE").ok().and_then(|f| f.parse::<f64>().ok()).filter(|f| *f > 0.0 && *f < 1.0)
}

fn no_route(msg: &str) -> ToolError {
    let l = msg.to_lowercase();
    let hint = if l.contains("amount") || l.contains("too low") { " A bigger amount may find one." } else { "" };
    ToolError(format!("No bridge route from LI.FI: {msg}.{hint}"))
}

/// LI.FI's best route with its transaction.
pub(crate) async fn bridge_quote(http: &reqwest::Client, k: &BridgeAsk<'_>) -> Result<Value, ToolError> {
    let mut url = format!("https://li.quest/v1/quote?fromChain={}&toChain={}&fromToken={}&toToken={}&fromAmount={}&fromAddress={}&toAddress={}&slippage={}&order=FASTEST&integrator={}", k.from.id, k.to.id, swap::urlencode(k.token_in), swap::urlencode(k.token_out), k.raw, k.wallet, k.payee, k.slippage / 10_000.0, bridge_integrator());
    if let Some(fee) = bridge_fee() {
        url.push_str(&format!("&fee={fee}"));
    }
    let r = http.get(&url).timeout(Duration::from_secs(20)).send().await.map_err(|e| ToolError(e.without_url().to_string()))?;
    let (ok, status) = (r.status().is_success(), r.status().as_u16());
    let q: Value = r.json().await.unwrap_or(Value::Null);
    if !ok || !q["transactionRequest"].is_object() {
        return Err(no_route(&q["message"].as_str().map(String::from).unwrap_or_else(|| format!("HTTP {status}"))));
    }
    // The money must go where it was asked to go.
    if q["action"]["toAddress"].as_str().is_some_and(|x| !x.eq_ignore_ascii_case(k.payee)) {
        return Err(ToolError("The bridge answered with another recipient, so nothing was built.".into()));
    }
    Ok(q)
}

/// The same route without a transaction, in the shape of a quote: for a wallet that cannot pay, where LI.FI builds nothing.
pub(crate) async fn bridge_price(http: &reqwest::Client, k: &BridgeAsk<'_>) -> Result<Value, ToolError> {
    let mut options = json!({ "order": "FASTEST", "slippage": k.slippage / 10_000.0, "integrator": bridge_integrator() });
    if let Some(fee) = bridge_fee() { options["fee"] = json!(fee); }
    let body = json!({ "fromChainId": k.from.id, "toChainId": k.to.id, "fromTokenAddress": k.token_in, "toTokenAddress": k.token_out, "fromAmount": k.raw.to_string(), "options": options });
    let r = http.post("https://li.quest/v1/advanced/routes").json(&body).timeout(Duration::from_secs(20)).send().await.map_err(|e| ToolError(e.without_url().to_string()))?;
    let v: Value = r.json().await.unwrap_or(Value::Null);
    let route = v["routes"].as_array().and_then(|l| l.iter().find(|x| x["steps"].as_array().is_some_and(|s| s.len() == 1))).ok_or_else(|| no_route(v["message"].as_str().unwrap_or("no route for these two tokens and this amount")))?;
    Ok(route["steps"][0].clone())
}

pub(crate) fn bridge_told(q: &Value, ask: &BridgeAsk<'_>, human: &str) -> BridgeTold {
    let from_sym = q["action"]["fromToken"]["symbol"].as_str().unwrap_or("").to_string();
    let to_sym = q["action"]["toToken"]["symbol"].as_str().unwrap_or("").to_string();
    let to_dec = q["action"]["toToken"]["decimals"].as_u64().unwrap_or(18) as usize;
    let out = format_units(q["estimate"]["toAmount"].as_str().unwrap_or("0"), to_dec);
    let min = format_units(q["estimate"]["toAmountMin"].as_str().unwrap_or("0"), to_dec);
    let btb_fee = bridge_fee();
    let usd = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).map(|x| js_round(x * 100.0) / 100.0);
    let in_usd = usd(&q["estimate"]["fromAmountUSD"]);
    let out_usd = usd(&q["estimate"]["toAmountUSD"]);
    let sum = |k: &str| q["estimate"][k].as_array().into_iter().flatten().map(|f| f["amountUSD"].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0)).sum::<f64>();
    let (fees, gas) = (sum("feeCosts"), sum("gasCosts"));
    let mut warnings = Vec::new();
    if let (Some(i), Some(o)) = (in_usd, out_usd) && i != 0.0 && o != 0.0 && o < i * 0.95 {
        warnings.push(format!("You receive about ${} for ${} sent ({}% less, after fees and price impact). A bigger amount or another route may lose less.", crate::pools::num_text(o), crate::pools::num_text(i), js_round((1.0 - o / i) * 100.0)));
    }
    if let Some(i) = in_usd.filter(|i| *i != 0.0) && gas + fees > i * 0.1 {
        warnings.push(format!("Fees and gas (about ${}) are more than 10% of what you send.", crate::pools::num_text(js_round((gas + fees) * 100.0) / 100.0)));
    }
    let quote = json!({
            "send": format!("{human} {from_sym} on {}", ask.from.name), "receive": format!("{out} {to_sym}"), "receiveAtLeast": format!("{min} {to_sym}"),
            "onChain": ask.to.name, "route": q["tool"], "sendUsd": in_usd.map(num), "receiveUsd": out_usd.map(num),
            "feesUsd": num(js_round(fees * 100.0) / 100.0), "gasUsd": num(js_round(gas * 100.0) / 100.0),
            "estimatedSeconds": q["estimate"]["executionDuration"].clone(),
            "eta": match q["estimate"]["executionDuration"].as_f64().unwrap_or(0.0) { d if d < 60.0 => "under a minute once the source transaction confirms".to_string(), d if d < 3600.0 => format!("about {} minutes", (d / 60.0).round()), d => format!("about {} hours", (d / 3600.0).round()) },
            "slippageBps": ask.slippage as u32,
            "btbFeePct": num(btb_fee.map(|f| f * 100.0).unwrap_or(0.0)),
            "feeNote": match btb_fee { Some(f) => format!("feesUsd includes the bridge's own fees and a {}% BTB fee.", crate::pools::num_text(f * 100.0)), None => "feesUsd is the bridge's own fees; BTB takes nothing on bridges.".to_string() },
        });
    BridgeTold { quote, warnings, sym_in: from_sym, sym_out: to_sym, out, min, out_decimals: to_dec as u32 }
}

/// A token where the money arrives, as LI.FI wants it, with its decimals.
pub(crate) async fn bridge_token(ctx: &Ctx<'_>, chain: &LifiChain, token: &str) -> Result<(String, u32), ToolError> {
    match crate::crosschain::kind(chain.id) {
        crate::crosschain::Kind::Evm => lifi_resolve_token(ctx.http, ctx.tokens, chain, token).await,
        k => crate::crosschain::token(ctx.http, k, token).await.map(|t| (t.at, t.decimals)),
    }
}

/// How much of a token (LI.FI's address of it) somebody holds on a chain.
pub(crate) async fn bridge_held(http: &reqwest::Client, chain: &LifiChain, token: &str, who: &str) -> Option<u128> {
    use crate::crosschain as cc;
    let k = cc::kind(chain.id);
    if k != cc::Kind::Evm {
        let t = cc::Token { at: token.into(), decimals: 0, native: token == crate::solana::SYSTEM_PROGRAM };
        return cc::held(http, k, who, &t).await.ok().map(|x| x.0);
    }
    if token == "0x0000000000000000000000000000000000000000" {
        return bridge_rpc_post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBalance", "params": [who, "latest"] })).await.ok().and_then(|v| v["result"].as_str().map(hex_u128));
    }
    bridge_eth_call(http, chain, token, &format!("0x70a08231{}", pad_addr(who))).await.ok().map(|h| hex_u128(&h))
}

/// The code at an address, "0x" for a plain wallet. None when no node answered.
pub(crate) async fn bridge_code(http: &reqwest::Client, chain: &LifiChain, who: &str) -> Option<String> {
    let v = bridge_rpc_post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getCode", "params": [who, "latest"] })).await.ok()?;
    v["result"].as_str().map(String::from)
}

pub async fn build_bridge(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    use crate::crosschain as cc;
    let http = ctx.http;
    let from_in = opt_str(a, "fromChain")?.ok_or_else(|| bad("fromChain is required"))?;
    let to_in = opt_str(a, "toChain")?.ok_or_else(|| bad("toChain is required"))?;
    let (from_c, to_c) = futures::join!(cc::chain(http, &from_in), cc::chain(http, &to_in));
    let (Some(from_c), Some(to_c)) = (from_c, to_c) else {
        return Err(ToolError("Unknown chain. Use solana, sui, or any LI.FI EVM chain name, key, or numeric chain ID (e.g. base, ethereum, arbitrum, scroll, zksync, mantle, sonic, berachain).".into()));
    };
    let (from, to) = (from_c.id, to_c.id);
    if from == to {
        return Err(ToolError("Same chain: use build_swap instead.".into()));
    }
    // From Solana or Sui: one ready-made transaction (src/crosschain.rs).
    if cc::kind(from) != cc::Kind::Evm {
        return cc::build(a, ctx, from_c, to_c).await;
    }
    let tin = opt_str(a, "tokenIn")?.ok_or_else(|| bad("tokenIn is required"))?;
    let tout = opt_str(a, "tokenOut")?.ok_or_else(|| bad("tokenOut is required"))?;
    let amount_in = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let wallet = wallet_arg(a)?;
    const ZERO: &str = "0x0000000000000000000000000000000000000000";
    let (rin, rout, get) = futures::join!(
        lifi_resolve_token(http, ctx.tokens, &from_c, &tin),
        bridge_token(ctx, &to_c, &tout),
        cc::receiver(http, a, &wallet, cc::Kind::Evm, &to_c)
    );
    let get = get?;
    let (token_in, dec) = rin.map_err(|e| ToolError(format!("tokenIn on {}: {}", from_c.name, e.0)))?;
    let (token_out, _) = rout.map_err(|e| ToolError(format!("tokenOut on {}: {}", to_c.name, e.0)))?;
    let slippage = bridge_slippage(a);
    let raw = if amount_in == "max" {
        if token_in == ZERO {
            return Err(ToolError("\"max\" is for tokens: the native coin also pays gas, so give an amount.".into()));
        }
        let b = bridge_eth_call(http, &from_c, &token_in, &format!("0x70a08231{}", pad_addr(&wallet)))
            .await
            .map(|h| hex_u128(&h))
            .map_err(|_| ToolError(format!("Could not read wallet balance on {}; pass an explicit amount.", from_c.name)))?;
        if b == 0 {
            return Err(ToolError("The wallet holds none of tokenIn on this chain.".into()));
        }
        b
    } else {
        if !is_decimal(&amount_in) {
            return Err(ToolError("amount must be a plain number of whole units, or \"max\".".into()));
        }
        parse_units(&amount_in, dec)?
    };
    let payee = get.as_ref().map_or(cc::kind(to).nobody(), |r| &r.to);
    let ask = BridgeAsk { from: &from_c, to: &to_c, token_in: &token_in, token_out: &token_out, raw, wallet: &wallet, payee, slippage };
    let q = bridge_quote(http, &ask).await?;
    let human = units(raw, dec);
    let BridgeTold { quote, mut warnings, sym_in: from_sym, sym_out: to_sym, out, min, out_decimals } = bridge_told(&q, &ask, &human);
    if let Some(r) = &get { warnings.extend(r.warnings.clone()); }
    let approval = q["estimate"]["approvalAddress"].as_str().unwrap_or("").to_string();
    let mut calls = Vec::new();
    let mut balance_ok = true;
    let mut bal_in: Option<u128> = None;
    if token_in != ZERO {
        let allow_data = format!("0xdd62ed3e{}{}", pad_addr(&wallet), pad_addr(&approval));
        let bal_data = format!("0x70a08231{}", pad_addr(&wallet));
        let (allow, bal) = futures::join!(
            bridge_eth_call(http, &from_c, &token_in, &allow_data),
            bridge_eth_call(http, &from_c, &token_in, &bal_data)
        );
        if let Ok(bh) = bal {
            let b = hex_u128(&bh);
            bal_in = Some(b);
            balance_ok = b >= raw;
        }
        let need_approve = allow.map(|ah| hex_u128(&ah) < raw).unwrap_or(true);
        if need_approve && is_addr(&approval) {
            calls.push(Call { to: token_in.clone(), data: approve_data(&approval, raw), value: 0, gas: None, label: format!("Approve exactly {human} {from_sym} for the LI.FI router") });
        }
    } else if let Ok(v) = bridge_rpc_post(http, &from_c, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBalance", "params": [wallet, "latest"] })).await {
        if let Some(bh) = v["result"].as_str() {
            let b = hex_u128(bh);
            bal_in = Some(b);
            balance_ok = b >= raw;
        }
    }
    let tr = &q["transactionRequest"];
    let tx_to = tr["to"].as_str().unwrap_or("").to_string();
    let tx_data = tr["data"].as_str().unwrap_or("0x").to_string();
    let tx_value = hex_u128(tr["value"].as_str().unwrap_or("0x0"));
    let out_short = {
        let v = out.parse::<f64>().unwrap_or(0.0);
        let s = format!("{:.*e}", 5, v);
        let rounded: f64 = s.parse().unwrap_or(v);
        crate::pools::num_text(rounded)
    };
    calls.push(Call { to: tx_to.clone(), data: tx_data.clone(), value: tx_value, gas: None, label: format!("Bridge {human} {from_sym} to about {out_short} {to_sym} on {} (via {})", to_c.name, q["tool"].as_str().unwrap_or("")) });
    let sim = if !balance_ok {
        json!({ "status": "skipped", "reason": format!("The wallet holds less than {human} {from_sym}.") })
    } else if crate::rpcpool::has_chain(from) {
        flow(http, from, &wallet, &calls).await
    } else {
        json!({ "status": "skipped", "reason": format!("Dry run simulation is not configured for {}.", from_c.name) })
    };
    let n = calls.len();
    // What the receiver already holds of it where it arrives.
    let bal_out = match &get { Some(r) => bridge_held(http, &to_c, &token_out, &r.to).await, None => None };
    let mut r = json!({
        "chainId": from, "toChainId": cc::our_id(to), "wallet": wallet, "recipient": get.as_ref().map(|r| &r.to),
        "quote": quote,
        "balanceOk": balance_ok, "balanceIn": bal_in.map(|b| units(b, dec)), "balanceOut": bal_out.map(|b| units(b, out_decimals)), "simulation": sim, "warnings": warnings,
        "transactions": tx_out(&calls, from, &wallet),
        "notes": [
            if get.as_ref().is_some_and(|r| !r.other) { "Sign on the source chain; the tokens arrive in the same wallet on the destination chain, usually within the estimated time." } else { "Sign on the source chain; the tokens arrive at the recipient on the destination chain, usually within the estimated time." },
            "sign_status follows the delivery too (or bridge_status with the source transaction hash). The sign page asks for a fresh quote right before the signature, and stops if it got worse.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    let title = format!("Send {human} {from_sym} on {} to {} as {to_sym}", from_c.name, to_c.name);
    if get.is_none() {
        // A price only: without an address there is nothing that may be signed.
        r["preview"] = crate::preview::build(&r, &title);
        r["signLinkWithheld"] = json!(cc::no_recipient(&to_c));
        r["transactions"] = json!([]);
        return Ok(r);
    }
    let sims = last_sim(n, &r["simulation"]);
    let mut again = bridge_info(&r);
    for (k, v) in [("kind", json!("bridge")), ("fromChain", json!(from.to_string())), ("toChain", json!(to.to_string())), ("tokenIn", json!(tin)), ("tokenOut", json!(tout)), ("amount", json!(human)), ("slippageBps", json!(slippage as u32)), ("minReceived", json!(min)), ("symbolOut", json!(to_sym))] { again[k] = v; }
    let other = get.as_ref().filter(|g| g.other);
    if let Some(g) = other { again["recipient"] = json!(g.to); }
    let mut r = with_sign_link(r, &title, &wallet, &sims, Some(again));
    if other.is_some() { cc::follow(&mut r, other); }
    Ok(r)
}

/// What a link needs to follow a bridge: where it goes and what should arrive.
pub fn bridge_info(r: &Value) -> Value {
    json!({ "toChainId": r["toChainId"], "to": r["quote"]["onChain"], "from": r["quote"]["send"].as_str().and_then(|s| s.split_once(" on ")).map(|x| x.1), "receive": r["quote"]["receive"] })
}

pub fn definitions() -> Vec<Value> {
    let w = json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": false, "openWorldHint": true });
    let wallet = json!({ "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" });
    vec![
        json!({ "name": "build_add_liquidity", "title": "Build an LP deposit (unsigned)",
            "description": "The unsigned transactions to open a concentrated liquidity position in a pool: exact approvals if needed, then the mint, sized from an amount of one of its tokens with the matching amount of the other, for a range around the price, with wallet balances and a dry run. On Solana: Orca Whirlpools, Raydium concentrated pools, Meteora DLMM and Meteora DAMM v2 (by pool address, one range for everybody), in one transaction with a Solana wallet (SOL is wrapped for you). Meteora ranges are rows of price bins with the value spread evenly: there is no full range, and pool_price gives widestRangePct, the widest range one deposit covers. On EVM: Uniswap V3 and its forks (PancakeSwap, SushiSwap, Giga) on Ethereum, Base, BNB Chain, Arbitrum, Optimism, Polygon, Avalanche, Unichain, Robinhood Chain and Arc, Aerodrome and Aero Slipstream, UP and Ramses; Uniswap V4 pools without hooks on Ethereum, Base, BNB Chain, Unichain, Robinhood Chain and Arc, by their 32-byte pool id (\"ethereum:0x...\" works even for pools not listed), with native ETH sent as value and Permit2 approvals. Pools listed by DefiLlama id are found through the DEX's factory. Returns a signLink for the person. Nothing is signed or sent.",
            "inputSchema": { "type": "object", "properties": {
                "pool": { "type": "string", "description": "Pool key from top_pools or search_pools (\"base:0x...\"), or its address or id." },
                "chain": { "type": "string", "description": "Chain, when pool is a bare address or id." },
                "wallet": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "The wallet that signs: a 0x address, or a Solana address for a Solana pool." },
                "token": { "type": "string", "description": "Which of the pool's two tokens amount is in: its address or symbol (WETH), or \"ETH\" to pay that side with ETH itself: no wrapping, no approval for it, and what is not used comes back." },
                "payWith": { "type": "string", "enum": ["native", "wrapped", "auto"], "description": "EVM: how to pay the wrapped side (WETH). native: with ETH itself. wrapped: with WETH, and ETH's balance is shown too. auto: with ETH only when the wallet lacks the WETH. Default: the wrapped token, unless token is ETH." },
                "amount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$", "description": "Amount of that token in whole units. The other token's amount is computed for the range." },
                "rangePct": { "type": "number", "minimum": 0, "maximum": 500, "description": "Half width of the range around the price in %, e.g. 5 for 5% each way. 0 (or null) = full range. Default 5." },
                "rangeTicks": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "The range as this many of the pool's own price steps around the price, instead of rangePct. 1 is the tightest there is, for stable pairs." },
                "oneSide": { "type": "string", "enum": ["above", "below"], "description": "Deposit one token only: the chosen range is cut at the step closest to the price. above: token0 only (it is sold as the price rises); below: token1 only (it buys as the price falls). It earns nothing until the price moves into the range." },
                "minPrice": { "type": "number", "description": "Lower edge of a custom range, as the price of token0 in token1 (e.g. USDC per WETH). Give with maxPrice; replaces rangePct." },
                "maxPrice": { "type": "number", "description": "Upper edge of a custom range, same unit as minPrice." },
                "slippageBps": { "type": "integer", "minimum": 1, "maximum": 3000, "description": "Slippage tolerance in bps. Default 50 (500 on Robinhood Chain)." },
                "positionMint": { "type": "string", "description": "Solana only, optional: the address of a fresh key you made for the position NFT. The transaction then comes back unsigned by it: have the wallet sign first, then add that key's signature and send. Leave out and BTB makes and signs with a one-time key (some wallets, Phantom included, warn about a transaction another key signed first)." }
            }, "required": ["pool", "wallet", "token", "amount"] },
            "annotations": w.clone() }),
        json!({ "name": "build_swap", "title": "Build a swap (unsigned)",
            "description": "On Solana (chain \"solana\", a Solana wallet) the route is Jupiter and one transaction comes back. A swap ready to sign: the best KyberSwap price on that chain, an exact-amount approval if needed, then the swap, with the quote, price impact, BTB fee, a safety grade for the token bought and a dry run. For a person, give them the signLink (opens btb.finance with the steps to sign in their wallet); an agent with its own wallet can sign the transactions itself. Use this, not just quote_swap, whenever someone wants to swap.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id, e.g. \"base\", \"ethereum\", \"bnb\", \"arbitrum\", 8453." },
                "tokenIn": { "type": "string", "description": "Token to sell: its address, its symbol on that chain (\"USDC\"), or \"ETH\" for the chain's native coin." },
                "tokenOut": { "type": "string", "description": "Token to buy: its address, its symbol on that chain (\"WETH\"), or \"ETH\" for the native coin." },
                "amount": { "type": "string", "pattern": "^(\\d+(\\.\\d+)?|max)$", "description": "Amount of tokenIn in whole units, e.g. \"250\" or \"0.5\", or \"max\" for the wallet's whole balance of a token (not the native coin, which also pays gas)." },
                "wallet": { "type": "string", "description": "The wallet that signs: 0x address, or a Solana address with chain \"solana\" (swaps through Jupiter)." }, "recipient": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "Who receives tokenOut. Default: wallet." },
                "slippageBps": { "type": "integer", "minimum": 1, "maximum": 3000, "description": "Slippage tolerance in bps. Default 50 (0.5%)." }
            }, "required": ["chain", "tokenIn", "tokenOut", "amount", "wallet"] }, "annotations": w }),
        json!({ "name": "build_lend", "title": "Lend on Aave or Kamino (ready to sign)",
            "description": "Lend a token on Aave V3, or Aave V4 with protocol \"aave-v4\" (the Core markets on ethereum and avalanche): the exact approval only if needed, then the supply, as ONE signLink for the person, with the live supply APY, what the amount earns a year, the wallet's health factor (V3) and a dry run. Use this, not build_tx, for Aave deposits. With chain \"solana\" it lends on Kamino's main market.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id: ethereum, base, arbitrum, optimism, polygon, avalanche, bnb, or solana (Kamino)." },
                "protocol": { "type": "string", "enum": ["aave-v3", "aave-v4", "kamino"], "description": "Default aave-v3; on solana always kamino. aave-v4 lends in Aave V4's Core market (ethereum, avalanche)." },
                "token": { "type": "string", "description": "Symbol or address, e.g. \"USDC\", \"WETH\". On V3 the chain's own coin (ETH, BNB, POL, AVAX) works too, in one transaction with nothing to wrap or approve." },
                "wallet": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "The wallet that signs: 0x address, or a Solana address with chain \"solana\"." }, "amount": { "type": "string", "pattern": "^(\\d+(\\.\\d+)?|max)$", "description": "Whole units, e.g. \"10\", or \"max\" for the whole balance." }
            }, "required": ["chain", "token", "wallet", "amount"] }, "annotations": w }),
        json!({ "name": "build_withdraw", "title": "Withdraw from Aave or Kamino (ready to sign)",
            "description": "Take a lent token back from Aave V3, or from Kamino's main market with chain \"solana\", as a signLink for the person: how much is supplied, how much can be withdrawn right now, the health factor (if the wallet borrows) and a dry run. amount \"max\" takes everything including interest.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id: ethereum, base, arbitrum, optimism, polygon, avalanche, bnb, or solana (Kamino)." },
                "token": { "type": "string", "description": "Symbol or address, e.g. \"USDC\", \"WETH\". Aave takes the wrapped coin, not native ETH." },
                "wallet": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "The wallet that signs: 0x address, or a Solana address with chain \"solana\"." }, "amount": { "type": "string", "pattern": "^(\\d+(\\.\\d+)?|max)$", "description": "Whole units, or \"max\" for all of it." }
            }, "required": ["chain", "token", "wallet", "amount"] }, "annotations": w }),
        json!({ "name": "build_vault_deposit", "title": "Deposit into a vault (ready to sign)",
            "description": "Deposit into a vault: Morpho (V1 or V2) or any other standard vault (ERC-4626). The exact approval only if needed, then the deposit, as ONE signLink, with the shares you get and a dry run. Before that a deposit and a withdrawal are pretended: a loss of more than 1% or money that cannot come back at once is said in the warnings. A vault whose maker BTB does not know carries a plain warning, show it first; one that fails the test is not built. Get the vault address from compare_yield or find_vaults.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id." }, "vault": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The vault address, from compare_yield or find_vaults." },
                "wallet": wallet.clone(), "amount": { "type": "string", "pattern": "^(\\d+(\\.\\d+)?|max)$", "description": "Whole units of the vault's token, or \"max\" for the whole balance." },
                "payWith": { "type": "string", "description": "ETH (or the chain's own coin) pays into a WETH vault from the coin itself, wrapped 1:1 in a first step. Default: the vault's token." }
            }, "required": ["chain", "vault", "wallet", "amount"] }, "annotations": w }),
        json!({ "name": "build_vault_withdraw", "title": "Withdraw from a vault (ready to sign)",
            "description": "Take tokens back from a vault, Morpho (V1 or V2) or any other standard vault (ERC-4626): an amount, or \"max\" to redeem every share including interest, as a signLink, with what the position is worth, what can be withdrawn right now and a dry run.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id." }, "vault": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The vault address, from compare_yield or find_vaults." },
                "wallet": wallet.clone(), "amount": { "type": "string", "pattern": "^(\\d+(\\.\\d+)?|max)$", "description": "Whole units of the token, or \"max\" for everything." }
            }, "required": ["chain", "vault", "wallet", "amount"] }, "annotations": w }),
        json!({ "name": "build_bridge", "title": "Swap across chains (ready to sign)",
            "description": "Sell a token on one chain and receive any token on another chain across Solana, Sui and all EVM chains LI.FI supports (e.g. Base, Ethereum, Arbitrum, Optimism, Polygon, BNB, Avalanche, Scroll, zkSync, Mantle, Sonic, Berachain, Monad, Ink, Robinhood Chain, etc.): an exact approval if needed, then the bridge transaction, as ONE signLink, with what arrives (and the minimum), fees, gas, the estimated time and a dry run. Tokens arrive in the same wallet; between networks with different addresses (EVM, Solana, Sui) give recipient, the address there. Without it you get a price and no link. From Solana or Sui it is one transaction without approvals.",
            "inputSchema": { "type": "object", "properties": {
                "fromChain": { "type": "string", "description": "solana, sui, or any LI.FI EVM chain name, key, or chain ID (e.g. \"base\", \"scroll\", \"5000\")." }, "toChain": { "type": "string", "description": "solana, sui, or any LI.FI EVM chain name, key, or chain ID (e.g. \"ethereum\", \"sonic\")." },
                "tokenIn": { "type": "string", "description": "\"ETH\" (SOL, SUI) for the native coin, a symbol on fromChain (\"USDC\"), or the token address there." },
                "tokenOut": { "type": "string", "description": "\"ETH\" (SOL, SUI) for the native coin, a symbol on toChain (\"USDC\", \"USDG\" on Robinhood Chain), or the token address there." },
                "amount": { "type": "string", "pattern": "^(\\d+(\\.\\d+)?|max)$", "description": "Whole units of tokenIn, or \"max\" for the whole balance of a token." },
                "slippageBps": { "type": "integer", "minimum": 10, "maximum": 3000, "description": "Slippage tolerance in bps. Default 100 (1%)." },
                "wallet": { "type": "string", "pattern": "^(0x([0-9a-fA-F]{40}|[0-9a-fA-F]{64})|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "The wallet that signs on fromChain: a 0x address, a Solana address, or a Sui address (0x and 64 digits)." },
                "recipient": { "type": "string", "pattern": "^(0x([0-9a-fA-F]{40}|[0-9a-fA-F]{64})|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "Who receives on toChain. Needed when that network has another kind of address than wallet; else the default is wallet. Read it back to the person." }
            }, "required": ["fromChain", "toChain", "tokenIn", "tokenOut", "amount", "wallet"] }, "annotations": w }),
    ]
}

// ---- add liquidity (concentrated pools: Uniswap V3 and forks, Slipstream, Ramses) ----
// A port of src/lib/mcp/build.ts buildAddLiquidity and the V3 math in src/protocols/dexs/uniswap/v3/math.ts, extended to
// every chain where BTB knows the position manager, and to pools listed by DefiLlama id (resolved through the factory).

use crate::positions::Layout;
use ruint::aliases::U512 as W;

/// A position manager BTB can mint with.
#[derive(Clone)]
pub(crate) struct LpDep {
    pub(crate) chain: i64,
    pub(crate) label: String,
    pub(crate) protocol: String,
    pub(crate) npm: String,
    pub(crate) factory: String,
    pub(crate) layout: Layout,
}

/// The LP table in positions.rs, plus Uniswap V3 on every chain the registry lists a position manager for.
pub(crate) fn lp_deployments() -> &'static [LpDep] {
    static D: std::sync::LazyLock<Vec<LpDep>> = std::sync::LazyLock::new(|| {
        let mut out: Vec<LpDep> = crate::positions::DEXES.iter().map(|d| LpDep { chain: d.chain, label: d.label.into(), protocol: d.protocol.into(), npm: d.npm.to_lowercase(), factory: d.factory.to_lowercase(), layout: d.layout }).collect();
        if let Some(u) = crate::registry::protocols().iter().find(|p| p["slug"] == "uniswap") {
            let cs: Vec<&Value> = u["contracts"].as_array().into_iter().flatten().collect();
            for npm in cs.iter().filter(|c| c["name"].as_str().is_some_and(|n| n.contains("NonfungiblePositionManager"))) {
                let (Some(chain), Some(addr)) = (npm["chainId"].as_i64(), npm["address"].as_str()) else { continue };
                if out.iter().any(|d| d.chain == chain && d.protocol == "uniswap-v3") {
                    continue;
                }
                let Some(factory) = cs.iter().find(|c| c["chainId"].as_i64() == Some(chain) && c["name"].as_str() == Some("UniswapV3Factory")).and_then(|c| c["address"].as_str()) else { continue };
                out.push(LpDep { chain, label: "Uniswap V3".into(), protocol: "uniswap-v3".into(), npm: addr.to_lowercase(), factory: factory.to_lowercase(), layout: Layout::V3 });
            }
        }
        out
    });
    &D
}

fn pool_chain_id(p: &crate::pools::Pool) -> Option<i64> {
    p.chain_id.map(|c| c as i64).or_else(|| crate::lite::token_chain_id(&p.chain.to_lowercase())).or_else(|| match p.chain.to_lowercase().as_str() {
        "bnb chain" => Some(56),
        "robinhood chain" => Some(4663),
        _ => None,
    })
}

/// The position managers a pool could be minted with, by brand (the pool's own factory decides at build time).
pub(crate) fn lp_candidates(p: &crate::pools::Pool) -> Vec<LpDep> {
    let Some(chain) = pool_chain_id(p) else { return vec![] };
    let v4 = p.version.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("v4")) || (p.id.len() == 66 && p.id.starts_with("0x"));
    if v4 || p.tokens().len() != 2 {
        return vec![];
    }
    let brand = format!("{} {}", p.project, p.dex.as_deref().unwrap_or("")).to_lowercase();
    let want: &[&str] = if brand.contains("pancake") { &["pancakeswap-v3"] }
        else if brand.contains("sushi") { &["sushiswap-v3"] }
        else if brand.contains("aerodrome") || brand.contains("slipstream") { &["aerodrome-cl"] }
        else if brand.starts_with("aero") { &["aero-cl"] }
        else if brand.contains("giga") { &["giga-v3"] }
        else if brand.contains("ramses") { &["ramses-v3"] }
        else if brand.starts_with("up") { &["up-v3"] }
        else if brand.contains("uniswap") { &["uniswap-v3"] }
        else { &[] };
    lp_deployments().iter().filter(|d| d.chain == chain && want.contains(&d.protocol.as_str()) && d.layout != Layout::Algebra).cloned().collect()
}

// V3 math, exact (as the TypeScript bigint version), in 512-bit words so no product overflows.
fn q96() -> W {
    W::from(1u8) << 96
}
fn max256() -> W {
    (W::from(1u8) << 256) - W::from(1u8)
}
const MIN_TICK: i32 = -887272;
const MAX_TICK: i32 = 887272;

fn sqrt_ratio_at_tick(tick: i32) -> W {
    const M: [&str; 19] = [
        "fff97272373d413259a46990580e213a", "fff2e50f5f656932ef12357cf3c7fdcc", "ffe5caca7e10e4e61c3624eaa0941cd0", "ffcb9843d60f6159c9db58835c926644",
        "ff973b41fa98c081472e6896dfb254c0", "ff2ea16466c96a3843ec78b326b52861", "fe5dee046a99a2a811c461f1969c3053", "fcbe86c7900a88aedcffc83b479aa3a4",
        "f987a7253ac413176f2b074cf7815e54", "f3392b0822b70005940c7a398e4b70f3", "e7159475a2c29b7443b29c7fa6e889d9", "d097f3bdfd2022b8845ad8f792aa5825",
        "a9f746462d870fdf8a65dc1f90e061e5", "70d869a156d2a1b890bb3df62baf32f7", "31be135f97d08fd981231505542fcfa6", "9aa508b5b7a84e1c677de54f3e99bc9",
        "5d6af8dedb81196699c329225ee604", "2216e584f5fa1ea926041bedfe98", "48a170391f7dc42444e8fa2",
    ];
    let abs = tick.unsigned_abs();
    let mut ratio = if abs & 1 != 0 { W::from_str_radix("fffcb933bd6fad37aa2d162d1a594001", 16).unwrap() } else { W::from(1u8) << 128 };
    for (i, m) in M.iter().enumerate() {
        if abs & (2 << i) != 0 {
            ratio = (ratio * W::from_str_radix(m, 16).unwrap()) >> 128;
        }
    }
    if tick > 0 {
        ratio = max256() / ratio;
    }
    let rem: W = ratio % (W::from(1u8) << 32usize);
    (ratio >> 32) + if rem.is_zero() { W::ZERO } else { W::from(1u8) }
}
fn ord(a: W, b: W) -> (W, W) {
    if a > b { (b, a) } else { (a, b) }
}
fn amount0(a: W, b: W, l: W) -> W {
    let (a, b) = ord(a, b);
    if a.is_zero() { W::ZERO } else { ((l << 96) * (b - a)) / b / a }
}
fn amount1(a: W, b: W, l: W) -> W {
    let (a, b) = ord(a, b);
    (l * (b - a)) / q96()
}
fn liq0(a: W, b: W, x: W) -> W {
    let (a, b) = ord(a, b);
    (x * ((a * b) / q96())) / (b - a)
}
fn liq1(a: W, b: W, x: W) -> W {
    let (a, b) = ord(a, b);
    (x * q96()) / (b - a)
}
fn liq_for(sp: W, tl: i32, tu: i32, a0: W, a1: W) -> W {
    let (lo, hi) = ord(sqrt_ratio_at_tick(tl), sqrt_ratio_at_tick(tu));
    if sp <= lo {
        liq0(lo, hi, a0)
    } else if sp >= hi {
        liq1(lo, hi, a1)
    } else {
        liq0(sp, hi, a0).min(liq1(lo, sp, a1))
    }
}
fn amounts_for(sp: W, tl: i32, tu: i32, l: W) -> (W, W) {
    let (lo, hi) = ord(sqrt_ratio_at_tick(tl), sqrt_ratio_at_tick(tu));
    if sp <= lo {
        (amount0(lo, hi, l), W::ZERO)
    } else if sp < hi {
        (amount0(sp, hi, l), amount1(lo, sp, l))
    } else {
        (W::ZERO, amount1(lo, hi, l))
    }
}
/// The other token's amount for a deposit of `amount` on `side`, at the price and range.
fn add_amounts(sp: W, tl: i32, tu: i32, side: u8, amount: W) -> (W, W) {
    let (lo, hi) = ord(sqrt_ratio_at_tick(tl), sqrt_ratio_at_tick(tu));
    if sp <= lo {
        return (if side == 0 { amount } else { W::ZERO }, W::ZERO);
    }
    if sp >= hi {
        return (W::ZERO, if side == 1 { amount } else { W::ZERO });
    }
    if side == 0 {
        let l = liq0(sp, hi, amount);
        (amount, amount1(lo, sp, l))
    } else {
        let l = liq1(lo, sp, amount);
        (amount0(sp, hi, l), amount)
    }
}
/// Minimums that hold when the price moves by the slippage either way (removeMinimums / addMinimums).
fn add_minimums(sp: W, tl: i32, tu: i32, a0: W, a1: W, bps: u32) -> (W, W) {
    let l = liq_for(sp, tl, tu, a0, a1);
    let f = |x: f64| W::from((x.sqrt() * 1e9).floor() as u128);
    let scale = W::from(1_000_000_000u64);
    let up = sp * f(1.0 + bps as f64 / 10_000.0) / scale;
    let down = sp * f(1.0 - bps as f64 / 10_000.0) / scale;
    let m0 = amounts_for(up, tl, tu, l).0;
    let m1 = amounts_for(down, tl, tu, l).1;
    (m0.min(a0), m1.min(a1))
}
/// The largest deposit a range takes from what is held (base units), and the least of each it may end up using.
pub(crate) fn fit_deposit(sqrt_price: f64, ticks: [i32; 2], have: [u128; 2], bps: u32) -> ([u128; 2], [u128; 2]) {
    let sp = W::saturating_from(sqrt_price);
    let (h0, h1) = (W::from(have[0]), W::from(have[1]));
    let (mut a0, mut a1) = add_amounts(sp, ticks[0], ticks[1], 0, h0);
    if a0.is_zero() || a1 > h1 {
        (a0, a1) = add_amounts(sp, ticks[0], ticks[1], 1, h1);
        a0 = a0.min(h0);
    }
    if a0.is_zero() && a1.is_zero() {
        return ([0, 0], [0, 0]);
    }
    let (m0, m1) = add_minimums(sp, ticks[0], ticks[1], a0, a1, bps);
    let u = |x: W| x.saturating_to::<u128>();
    ([u(a0), u(a1)], [u(m0), u(m1)])
}

/// A pool BTB's list does not have, read from its contract: any pool of a DEX BTB can mint on.
async fn unlisted_pool(http: &reqwest::Client, chain: i64, addr: &str) -> Option<crate::pools::Pool> {
    let r = crate::positions::mc(http, chain, &["factory()", "token0()", "token1()"].map(|f| (addr.to_string(), bytes(&sel_hex(f))))).await;
    let a = |i: usize| r.get(i).cloned().flatten().and_then(|b| a_word(&b, 0));
    let (factory, t0, t1) = (a(0)?, a(1)?, a(2)?);
    let d = lp_deployments().iter().find(|d| d.chain == chain && d.factory == factory && d.layout != Layout::Algebra)?;
    let (s0, s1) = futures::join!(symbol(http, chain, &t0), symbol(http, chain, &t1));
    Some(crate::pools::Pool { id: addr.to_lowercase(), project: d.protocol.clone(), dex: Some(d.label.clone()), chain: crate::portfolio::chain_label(chain), chain_id: Some(chain as f64), pair: format!("{s0}-{s1}"), underlying_tokens: Some(vec![t0, t1]), ..Default::default() })
}

fn usable(tick: i32, spacing: i32) -> i32 {
    let r = ((tick as f64) / spacing as f64).round() as i32 * spacing;
    if r < MIN_TICK { r + spacing } else if r > MAX_TICK { r - spacing } else { r }
}
/// The chosen range (`tl` to `tu`) turned into what `rangeTicks` and `oneSide` ask for. rangeTicks: that many of the
/// pool's own steps around the price. oneSide: the range cut at the step closest to the price, so it takes one token
/// only: "above" holds token0, "below" token1. A range with nothing on that side is mirrored to it.
pub fn shape_range(a: &Map<String, Value>, tick: i32, spacing: i32, tl: i32, tu: i32) -> Result<(i32, i32), String> {
    let (min, max) = (usable(MIN_TICK, spacing), usable(MAX_TICK, spacing));
    let here = tick.div_euclid(spacing) * spacing;
    let n = a.get("rangeTicks").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|x| x.parse().ok())));
    let (tl, tu) = match n {
        None | Some(0) => (tl, tu),
        Some(n) if (1..=1000).contains(&n) => { let lo = here - (n as i32 - 1) / 2 * spacing; (lo, lo + n as i32 * spacing) }
        Some(_) => return Err("rangeTicks must be 1 to 1000".into()),
    };
    let wide = (tu - tl).max(spacing);
    let (tl, tu) = match a.get("oneSide").and_then(|v| v.as_str()).unwrap_or("").trim() {
        "" => (tl, tu),
        "above" => { let lo = tl.max(here + spacing); (lo, if tu > lo { tu } else { lo + wide }) }
        "below" => { let hi = tu.min((tick - 1).div_euclid(spacing) * spacing); (if tl < hi { tl } else { hi - wide }, hi) }
        _ => return Err("oneSide must be above (token0 only) or below (token1 only)".into()),
    };
    let (tl, tu) = (tl.max(min), tu.min(max));
    if tu <= tl { Err("The price is at the edge of what this pool allows, so there is no range on that side.".into()) } else { Ok((tl, tu)) }
}

/// Completes a deposit's `range`: how it was chosen (`kind`), and how far its two ends really are from the price now.
/// `rangePct` stays only when the range was asked for that way; it was the default 5 on custom ranges before.
pub fn describe_range(a: &Map<String, Value>, r: &mut Value, custom: bool, now: f64, unit: String) {
    let one = a.get("oneSide").and_then(|v| v.as_str()).is_some_and(|x| !x.trim().is_empty());
    let ticks = a.get("rangeTicks").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).is_some_and(|n| n > 0);
    let kind = if one { "oneSided" } else if ticks { "ticks" } else if custom { "custom" } else if r["rangePct"].is_number() { "percent" } else { "full" };
    r["kind"] = json!(kind);
    r["unit"] = json!(unit);
    if kind != "percent" {
        r["rangePct"] = Value::Null;
    }
    if now > 0.0 {
        r["priceNow"] = json!(now);
        if kind != "full" {
            for (end, out) in [("priceLow", "lowPct"), ("priceHigh", "highPct")] {
                r[out] = r[end].as_f64().map(|p| json!(((p / now - 1.0) * 10_000.0).round() / 100.0)).unwrap_or(Value::Null);
            }
        }
    }
}

/// The range in words, for a step's label.
pub fn range_words(a: &Map<String, Value>, pct: Option<f64>, custom: bool) -> String {
    let n = a.get("rangeTicks").and_then(|v| v.as_i64()).filter(|n| *n > 0);
    let w = match (custom, n, pct) {
        (_, Some(n), _) => format!("{n} tick{}", if n > 1 { "s" } else { "" }),
        (true, ..) => "custom range".into(),
        (_, _, None) => "full range".into(),
        (_, _, Some(x)) => format!("{}% range each way", (x * 100.0).round() / 100.0),
    };
    match a.get("oneSide").and_then(|v| v.as_str()).filter(|x| !x.is_empty()) { Some(s) => format!("{w}, {s} the price only"), None => w }
}

fn range_ticks(tick: i32, spacing: i32, pct: Option<f64>) -> (i32, i32) {
    let Some(pct) = pct else { return (usable(MIN_TICK, spacing), usable(MAX_TICK, spacing)) };
    let ln = 1.0001f64.ln();
    let lower = usable(tick + ((1.0 - pct / 100.0).ln() / ln).round() as i32, spacing);
    let mut upper = usable(tick + ((1.0 + pct / 100.0).ln() / ln).round() as i32, spacing);
    if upper <= lower {
        upper = lower + spacing;
    }
    (lower, upper)
}

fn pad_w(x: W) -> String {
    format!("{x:064x}")
}
fn pad_i(t: i32) -> String {
    if t < 0 { format!("{}{:016x}", "f".repeat(48), t as i64 as u64) } else { format!("{:064x}", t) }
}
fn w_word(b: &[u8], i: usize) -> Option<W> {
    b.get(i * 32..i * 32 + 32).map(|x| W::from_be_slice(x))
}
fn i_word(b: &[u8], i: usize) -> Option<i32> {
    b.get(i * 32 + 24..i * 32 + 32).map(|x| i64::from_be_bytes(x.try_into().unwrap()) as i32)
}
fn a_word(b: &[u8], i: usize) -> Option<String> {
    b.get(i * 32 + 12..i * 32 + 32).map(|x| format!("0x{}", x.iter().map(|y| format!("{y:02x}")).collect::<String>()))
}
fn sel_hex(sig: &str) -> String {
    crate::launchpads::selector(sig)
}
fn bytes(hex: &str) -> Vec<u8> {
    crate::launchpads::unhex(hex)
}
/// Raw units for a decimal amount ("1.5" with 6 decimals = 1500000), exact.
fn parse_w(amount: &str, dec: u32) -> Option<W> {
    let a = amount.trim();
    let (i, f) = a.split_once('.').unwrap_or((a, ""));
    if i.is_empty() && f.is_empty() || !i.chars().chain(f.chars()).all(|c| c.is_ascii_digit()) || f.len() > dec as usize {
        return None;
    }
    let digits = format!("{i}{f:0<width$}", width = dec as usize);
    W::from_str_radix(if digits.trim_start_matches('0').is_empty() { "0" } else { digits.trim_start_matches('0') }, 10).ok()
}
fn fmt_w(x: W, dec: u32) -> String {
    let s = x.to_string();
    let d = dec as usize;
    let s = if s.len() <= d { format!("{}{s}", "0".repeat(d - s.len() + 1)) } else { s };
    let (i, f) = s.split_at(s.len() - d);
    let f = f.trim_end_matches('0');
    if f.is_empty() { i.to_string() } else { format!("{i}.{f}") }
}

/// A name for the chain's own coin, as people and pages write it.
pub fn is_native_name(t: &str) -> bool {
    matches!(t.trim().to_lowercase().as_str(), "eth" | "bnb" | "pol" | "avax" | "native" | "0x0000000000000000000000000000000000000000" | "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")
}

/// Whether the wrapped side of a deposit is paid with the chain's own coin: when asked for, or on "auto" when the wallet
/// lacks the wrapped token but holds enough of the coin with `keep` left for network fees.
fn pay_native(forced: bool, auto: bool, need: W, wrapped: W, coin: W, keep: W) -> bool {
    !need.is_zero() && (forced || (auto && wrapped < need && coin >= need + keep))
}

/// The mint and `refundETH()` in one call of the position manager: it wraps what the position takes and returns the rest.
fn mint_with_refund(mint: &str) -> String {
    use crate::launchpads::{T, calldata, unhex};
    calldata("multicall(bytes[])", &[T::Arr(vec![T::Bytes(unhex(mint)), T::Bytes(unhex(&calldata("refundETH()", &[])))])])
}

pub async fn build_add_liquidity(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let mut r = add_liquidity(a, ctx).await?;
    // A deposit at a price far from the market is lost to the first trader who evens it out.
    let chain = r["chainId"].as_i64().unwrap_or(0);
    let wrapped = crate::tokens::wrapped_native(chain).unwrap_or("").to_lowercase();
    let own = |t: &str| t.trim_start_matches("0x").chars().all(|c| c == '0');
    let at: Vec<String> = r["deposit"].as_object().into_iter().flat_map(|d| d.values()).filter_map(|t| t["address"].as_str().map(str::to_lowercase)).collect();
    let keys: Vec<(i64, String)> = at.iter().map(|t| (chain, if own(t) { wrapped.clone() } else { t.clone() })).collect();
    let px = crate::missed::trial(crate::portfolio::prices(ctx.http, &keys)).await.0;
    let px: indexmap::IndexMap<String, f64> = at.iter().zip(&keys).filter_map(|(t, k)| Some((if own(t) { crate::outcome::COIN.to_string() } else { t.clone() }, *px.get(k)?))).collect();
    let pair = r["pair"].as_str().unwrap_or("?").to_string();
    match crate::split::off_market(&r, &px) {
        Some(x) if x > 10.0 => return Err(ToolError(format!("The {pair} pool trades {x:.0}% away from the market price. A deposit there would lose money at once, so no link was made. Choose another pool."))),
        Some(x) if x > 3.0 => {
            let w = json!(format!("The {pair} pool trades {x:.1}% away from the market price, which can cost you part of the deposit."));
            match r["warnings"].as_array_mut() { Some(l) => l.insert(0, w), None => r["warnings"] = json!([w]) }
        }
        _ => {}
    }
    Ok(r)
}

async fn add_liquidity(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let id = opt_str(a, "pool")?.ok_or_else(|| bad("pool is required"))?;
    let chain_arg = opt_str(a, "chain")?;
    let found = crate::pools::find_pool(&ctx.snap.pools, chain_arg.as_deref(), &id);
    if found.is_none() {
        // Any Uniswap V4 pool by its 32-byte id ("ethereum:0x..." or the id plus chain), listed or not.
        let (c, pid) = match id.split_once(':') { Some((c, i)) => (Some(c.to_string()), i.to_string()), None => (chain_arg.clone(), id.clone()) };
        let chain = c.as_deref().and_then(token_chain_id);
        if let (Some(chain), true) = (chain, pid.len() == 66 && pid.starts_with("0x") && pid[2..].chars().all(|x| x.is_ascii_hexdigit())) {
            if let Some((posm, sv)) = crate::positions::v4_of(chain) {
                let wallet = wallet_arg(a)?;
                return build_add_v4(a, "", &crate::portfolio::chain_label(chain), &pid.to_lowercase(), chain, &wallet, posm, sv, ctx).await;
            }
        }
    }
    if found.is_none() {
        // Any Orca Whirlpool, Raydium CLMM, Meteora DLMM or DAMM v2 pool by its address ("solana:<address>"), listed or not.
        let (c, pid) = match id.split_once(':') { Some((c, i)) => (Some(c.to_string()), i.to_string()), None => (chain_arg.clone(), id.clone()) };
        if c.as_deref().is_some_and(|c| c.eq_ignore_ascii_case("solana")) && crate::solana::is_address(&pid) {
            if crate::meteora::read_pool(http, &pid).await.is_ok() {
                return crate::meteora::build_add(http, a, &pid, "").await.map_err(ToolError);
            }
            if crate::soldex::read_pool(http, &pid).await.is_ok() {
                return crate::soldex::build_add(http, a, &pid, "").await.map_err(ToolError);
            }
            if crate::damm::read_pool(http, &pid).await.is_ok() {
                return crate::damm::build_add(http, a, &pid).await.map_err(ToolError);
            }
        }
    }
    let mut other = None;
    if found.is_none() {
        let (c, pid) = match id.split_once(':') { Some((c, i)) => (Some(c.to_string()), i.to_string()), None => (chain_arg.clone(), id.clone()) };
        if let (Some(chain), true) = (c.as_deref().and_then(token_chain_id), is_addr(&pid)) {
            other = unlisted_pool(http, chain, &pid).await;
        }
    }
    let p = found.or(other.as_ref()).ok_or_else(|| ToolError("Pool not found. Use search_pools or top_pools to get its key.".into()))?;
    if p.chain == "Solana" {
        if p.project == "meteora-dlmm" {
            return crate::meteora::build_add(http, a, &p.id, &p.pair).await.map_err(ToolError);
        }
        if p.project != "orca-whirlpools" && p.project != "raydium-clmm" {
            return Err(ToolError(format!("BTB builds Solana deposits on Orca, Raydium and Meteora DLMM pools; {} is not built here yet.", p.dex.as_deref().unwrap_or(&p.project))));
        }
        return crate::soldex::build_add(http, a, &p.id, &p.pair).await.map_err(ToolError);
    }
    let wallet = wallet_arg(a)?;
    let token_arg = opt_str(a, "token")?.ok_or_else(|| bad("token is required: which of the pool's two tokens the amount is in"))?;
    let amount_arg = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let chain = pool_chain_id(p).ok_or_else(|| ToolError("BTB does not know this pool's chain.".into()))?;
    if p.id.len() == 66 && p.id.starts_with("0x") {
        return match crate::positions::v4_of(chain) {
            Some((posm, sv)) => build_add_v4(a, &p.pair, &p.chain, &p.id.to_lowercase(), chain, &wallet, posm, sv, ctx).await,
            None => Err(ToolError(format!("BTB does not build Uniswap V4 deposits on {} yet.", p.chain))),
        };
    }
    let cands = lp_candidates(p);
    if cands.is_empty() {
        return Err(ToolError(format!("BTB cannot build a deposit for {} on {} yet.", p.dex.as_deref().unwrap_or(&p.project), p.chain)));
    }

    // The pool contract: its own address, or the factory's pool for the pair and fee (pools listed by DefiLlama id).
    let is_addr = |s: &str| s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit());
    let (pool, dep) = if is_addr(&p.id) {
        let pool = p.id.to_lowercase();
        let r = crate::positions::mc(http, chain, &[(pool.clone(), bytes(&sel_hex("factory()")))]).await;
        let factory = r.first().cloned().flatten().and_then(|b| a_word(&b, 0)).unwrap_or_default();
        let dep = lp_deployments().iter().find(|d| d.chain == chain && d.factory == factory && d.layout != Layout::Algebra).cloned().or_else(|| cands.first().cloned());
        (pool, dep.ok_or_else(|| ToolError("No position manager BTB knows belongs to this pool's factory.".into()))?)
    } else {
        let dep = cands.iter().find(|d| d.layout == Layout::V3).cloned().ok_or_else(|| ToolError("This pool has no on chain address in BTB's data, and its DEX keys pools by tick spacing. Open it by its pool address.".into()))?;
        let t = p.tokens();
        let fee = p.fee_tier.map(|f| f.round() as u32).ok_or_else(|| ToolError("BTB does not know this pool's fee tier.".into()))?;
        let data = format!("{}{}{}{:064x}", sel_hex("getPool(address,address,uint24)"), pad_addr(&t[0]), pad_addr(&t[1]), fee);
        let r = crate::positions::mc(http, chain, &[(dep.factory.clone(), bytes(&data))]).await;
        let pool = r.first().cloned().flatten().and_then(|b| a_word(&b, 0)).filter(|x| x != "0x0000000000000000000000000000000000000000").ok_or_else(|| ToolError(format!("{} has no pool for this pair at a {}% fee.", dep.label, fee as f64 / 10_000.0)))?;
        (pool, dep)
    };

    // Pool state.
    let mut reads = vec![
        (pool.clone(), bytes(&sel_hex("token0()"))),
        (pool.clone(), bytes(&sel_hex("token1()"))),
        (pool.clone(), bytes(&sel_hex("slot0()"))),
        (pool.clone(), bytes(&sel_hex("tickSpacing()"))),
    ];
    if dep.layout == Layout::V3 {
        reads.push((pool.clone(), bytes(&sel_hex("fee()"))));
    }
    let r = crate::positions::mc(http, chain, &reads).await;
    let g = |i: usize| r.get(i).cloned().flatten();
    let (Some(t0), Some(t1), Some(s0), Some(sp_raw)) = (g(0).and_then(|b| a_word(&b, 0)), g(1).and_then(|b| a_word(&b, 0)), g(2), g(3).and_then(|b| i_word(&b, 0))) else {
        return Err(ToolError("Could not read the pool on chain. Try again in a moment.".into()));
    };
    let sqrt_price = w_word(&s0, 0).unwrap_or(W::ZERO);
    let tick = i_word(&s0, 1).unwrap_or(0);
    if sqrt_price.is_zero() || sp_raw <= 0 {
        return Err(ToolError("This pool has no price yet.".into()));
    }
    let fee = if dep.layout == Layout::V3 { g(4).and_then(|b| i_word(&b, 0)).unwrap_or(0) } else { 0 };

    // Both tokens: symbol, decimals, the wallet's balance and what it already allows the position manager.
    let mut tr = Vec::new();
    for t in [&t0, &t1] {
        tr.push((t.clone(), bytes(&sel_hex("symbol()"))));
        tr.push((t.clone(), bytes(&sel_hex("decimals()"))));
        tr.push((t.clone(), bytes(&format!("{}{}", sel_hex("balanceOf(address)"), pad_addr(&wallet)))));
        tr.push((t.clone(), bytes(&format!("{}{}{}", sel_hex("allowance(address,address)"), pad_addr(&wallet), pad_addr(&dep.npm)))));
    }
    // Which of the two is the wrapped coin, by the position manager's own word: that side can be paid with the coin.
    let asked = is_native_name(&token_arg);
    let pay = opt_str(a, "payWith")?.unwrap_or_default().trim().to_lowercase();
    let (forced, auto) = (asked || is_native_name(&pay), pay == "auto");
    let told = forced || auto || pay == "wrapped";
    tr.push((dep.npm.clone(), bytes(&sel_hex("WETH9()"))));
    let coin = async { if told { native_balance(http, chain, &wallet).await } else { 0 } };
    let (tr, coin) = futures::join!(crate::positions::mc(http, chain, &tr), coin);
    let coin = W::from(coin);
    let wrapped = tr.get(8).cloned().flatten().and_then(|b| a_word(&b, 0)).and_then(|w| [&t0, &t1].iter().position(|t| **t == w));
    let coin_sym = crate::swap::native_symbol(chain);
    if forced && wrapped.is_none() {
        return Err(ToolError(format!("This pool has no wrapped {coin_sym} side, so it cannot be paid with {coin_sym}. Give one of its two tokens.")));
    }
    let info = |k: usize| {
        let b = |j: usize| tr.get(k * 4 + j).cloned().flatten();
        let sym = b(0).and_then(|x| { let h: String = x.iter().map(|y| format!("{y:02x}")).collect(); crate::swap::decode_string(&format!("0x{h}")) }).unwrap_or_else(|| "?".into());
        let dec = b(1).and_then(|x| i_word(&x, 0)).filter(|d| (0..=36).contains(d)).unwrap_or(18) as u32;
        (sym, dec, b(2).and_then(|x| w_word(&x, 0)).unwrap_or(W::ZERO), b(3).and_then(|x| w_word(&x, 0)).unwrap_or(W::ZERO))
    };
    let (sym0, dec0, bal0, allow0) = info(0);
    let (sym1, dec1, bal1, allow1) = info(1);
    let want = token_arg.trim().to_lowercase();
    // The symbol BTB's pool data shows counts too ("USDT" for a token whose contract now says "USDT0").
    let listed: Vec<String> = p.pair.split('-').map(|x| x.trim().to_lowercase()).collect();
    let listed_for = |addr: &str| p.tokens().iter().position(|t| t.to_lowercase() == addr).and_then(|i| listed.get(i).cloned()).unwrap_or_default();
    let side: u8 = if asked { wrapped.unwrap_or(0) as u8 } else if want == t0 || want == sym0.to_lowercase() || want == listed_for(&t0) { 0 } else if want == t1 || want == sym1.to_lowercase() || want == listed_for(&t1) { 1 } else {
        return Err(ToolError(format!("token must be {sym0} ({t0}) or {sym1} ({t1}).")));
    };
    let amount = parse_w(&amount_arg, if side == 0 { dec0 } else { dec1 }).filter(|x| !x.is_zero()).ok_or_else(|| bad("amount must be a plain number above zero, e.g. \"100\" or \"0.5\""))?;
    let pct = match a.get("rangePct") {
        Some(Value::Null) => None,
        // 0 also means full range: some clients cannot send null.
        Some(v) if v.as_f64() == Some(0.0) => None,
        Some(v) => Some(v.as_f64().unwrap_or(5.0).clamp(0.1, 500.0)),
        None => Some(5.0),
    };
    let price_arg = |k: &str| a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).filter(|x| x.is_finite());
    let custom = match (price_arg("minPrice"), price_arg("maxPrice")) {
        (Some(lo), Some(hi)) => {
            if !(lo > 0.0 && hi > lo) {
                return Err(bad("minPrice must be above zero and below maxPrice (token1 per token0)"));
            }
            Some((lo, hi))
        }
        (None, None) => None,
        _ => return Err(bad("give both minPrice and maxPrice, or neither")),
    };
    let (tl, tu) = match custom {
        // Human prices are token1 per token0; the pool's own price is raw token1 per raw token0.
        Some((lo, hi)) => {
            let k = 10f64.powi(dec1 as i32 - dec0 as i32);
            let ln = 1.0001f64.ln();
            let lower = usable((((lo * k).ln() / ln + 1e-3).floor() as i64).clamp(MIN_TICK as i64, MAX_TICK as i64) as i32, sp_raw);
            let mut upper = usable((((hi * k).ln() / ln - 1e-3).ceil() as i64).clamp(MIN_TICK as i64, MAX_TICK as i64) as i32, sp_raw);
            if upper <= lower {
                upper = lower + sp_raw;
            }
            (lower, upper)
        }
        None => range_ticks(tick, sp_raw, pct),
    };
    let (tl, tu) = shape_range(a, tick, sp_raw, tl, tu).map_err(ToolError)?;
    let (amt0, amt1) = add_amounts(sqrt_price, tl, tu, side, amount);
    if amt0.is_zero() && amt1.is_zero() {
        return Err(ToolError("The range is entirely on the other side of the price: deposit the other token instead.".into()));
    }
    let bps = a.get("slippageBps").and_then(|v| v.as_u64()).map(|b| b.clamp(1, 3000) as u32).unwrap_or(if chain == 4663 { 500 } else { 50 });
    let (min0, min1) = add_minimums(sqrt_price, tl, tu, amt0, amt1, bps);
    let deadline = chrono::Utc::now().timestamp() as u128 + 1200;

    // Mint, in the position manager's own layout.
    let head = format!("{}{}", pad_addr(&t0), pad_addr(&t1));
    let tail = format!("{}{}{}{}{}{}{}{}", pad_i(tl), pad_i(tu), pad_w(amt0), pad_w(amt1), pad_w(min0), pad_w(min1), pad_addr(&wallet), pad_u(deadline));
    let mint = match dep.layout {
        Layout::V3 => format!("0x{}{head}{}{tail}", sel_hex("mint((address,address,uint24,int24,int24,uint256,uint256,uint256,uint256,address,uint256))"), pad_i(fee)),
        Layout::Slip => format!("0x{}{head}{}{tail}{}", sel_hex("mint((address,address,int24,int24,int24,uint256,uint256,uint256,uint256,address,uint256,uint160))"), pad_i(sp_raw), pad_u(0)),
        Layout::Compact => format!("0x{}{head}{}{tail}", sel_hex("mint((address,address,int24,int24,int24,uint256,uint256,uint256,uint256,address,uint256))"), pad_i(sp_raw)),
        Layout::Algebra => return Err(ToolError("Algebra pools are not built here yet.".into())),
    }.replace("0x0x", "0x");
    let range_label = range_words(a, pct, custom.is_some());
    let mut calls = Vec::new();
    let (needs, bals) = ([amt0, amt1], [bal0, bal1]);
    let keep = W::from(if chain == 1 { 2_000_000_000_000_000u64 } else { 300_000_000_000_000 });
    let native = wrapped.filter(|&i| pay_native(forced, auto, needs[i], bals[i], coin, keep));
    for (i, (tok, sym, dec, need, allow)) in [(&t0, &sym0, dec0, amt0, allow0), (&t1, &sym1, dec1, amt1, allow1)].into_iter().enumerate() {
        if native != Some(i) && !need.is_zero() && allow < need {
            calls.push(Call { to: tok.clone(), data: format!("0x095ea7b3{}{}", pad_addr(&dep.npm), pad_w(need)), value: 0, gas: None, label: format!("Approve exactly {} {sym} for the {} position manager", fmt_w(need, dec), dep.label) });
        }
    }
    let (data, value) = match native {
        Some(i) => (mint_with_refund(&mint), needs[i].to::<u128>()),
        None => (mint.clone(), 0),
    };
    let paid = if native.is_some() { format!(", paid with {coin_sym}, any rest comes back") } else { String::new() };
    calls.push(Call { to: dep.npm.clone(), data, value, gas: None, label: format!("Open the {} position ({range_label}{paid})", p.pair) });
    let short: Vec<&str> = (0..2).filter_map(|i| if native == Some(i) { (coin < needs[i]).then_some(coin_sym) } else { (bals[i] < needs[i]).then_some([sym0.as_str(), sym1.as_str()][i]) }).collect();
    let sim = if !short.is_empty() {
        json!({ "status": "skipped", "reason": format!("The wallet does not hold enough {}. Swap for it first (build_swap).", short.join(" and ")) })
    } else {
        flow(http, chain, &wallet, &calls).await
    };
    // The pool's own price from the read above, in whole tokens.
    let sqrt = sqrt_price.to_string().parse::<f64>().unwrap_or(0.0) / 2f64.powi(96);
    let price1per0 = sqrt * sqrt * 10f64.powi(dec0 as i32 - dec1 as i32);
    let n = calls.len();
    let mut deposit = Map::new();
    deposit.insert(sym0.clone(), json!({ "address": t0, "amount": fmt_w(amt0, dec0), "walletBalance": fmt_w(bal0, dec0) }));
    deposit.insert(sym1.clone(), json!({ "address": t1, "amount": fmt_w(amt1, dec1), "walletBalance": fmt_w(bal1, dec1) }));
    if let Some(d) = wrapped.filter(|_| told).and_then(|i| deposit.get_mut([&sym0, &sym1][i].as_str())) {
        d["nativeSymbol"] = json!(coin_sym);
        d["nativeBalance"] = json!(fmt_w(coin, 18));
        d["paidWithNative"] = json!(native.is_some());
    }
    let mut r = json!({
        "pool": format!("{}:{}", p.chain.to_lowercase().replace(' ', ""), p.id), "poolAddress": pool, "pair": p.pair, "dex": dep.label, "chainId": chain, "wallet": wallet, "price1Per0": price1per0, "price0Per1": 1.0 / price1per0,
        "deposit": deposit,
        "range": { "rangePct": pct, "tickLower": tl, "tickUpper": tu, "currentTick": tick, "tickSpacing": sp_raw, "inRangeNow": tick >= tl && tick < tu, "priceLow": 1.0001f64.powi(tl) * 10f64.powi(dec0 as i32 - dec1 as i32), "priceHigh": 1.0001f64.powi(tu) * 10f64.powi(dec0 as i32 - dec1 as i32) },
        "slippageBps": bps, "missingTokens": short, "simulation": sim, "transactions": tx_out(&calls, chain, &wallet), "expiresInSeconds": 1200,
        "afterwards": "The position NFT goes to the wallet. Turn on auto-management (auto_manage_setup) to keep it in range.",
        "notes": [
            "Sign and send the transactions in step order from the wallet; wait for each to confirm.",
            if native.is_some() { format!("Paid with {coin_sym} from the wallet, no {coin_sym} wrapping or approval needed; what the position does not take comes back in the same transaction. The mint deadline is 20 minutes.") } else { "The wrapped token (WETH) is used here; pay with ETH itself with token \"ETH\" or payWith \"native\". The mint deadline is 20 minutes.".to_string() },
            "Concentrated ranges earn more but leave the range when price moves; impermanent loss applies to non-stable pairs.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    describe_range(a, &mut r["range"], custom.is_some(), price1per0, format!("{sym1} per {sym0}"));
    if !short.is_empty() {
        r["signLinkWithheld"] = json!(format!("Wallet does not hold enough {}. Swap for it first, then rebuild to get a sign link.", short.join(" and ")));
        return Ok(r);
    }
    let title = format!("Add liquidity to {}", p.pair);
    let sims = last_sim(n, &r["simulation"]);
    Ok(with_sign_link(r, &title, &wallet, &sims, None))
}

// ---- Uniswap V4 ----

/// Permit2: the same address on every chain. V4's PositionManager takes tokens through it.
const PERMIT2: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
const V4_MINT_POSITION: u8 = 0x02;
const V4_SETTLE_PAIR: u8 = 0x0d;
const V4_SWEEP: u8 = 0x14;

/// ABI `bytes` body: length word, then the data padded to whole words.
fn abi_bytes(d: &[u8]) -> String {
    let h: String = d.iter().map(|b| format!("{b:02x}")).collect();
    let pad = (64 - h.len() % 64) % 64;
    format!("{:064x}{h}{}", d.len(), "0".repeat(pad))
}

/// `modifyLiquidities(abi.encode(actions, params), deadline)` for the V4 PositionManager.
fn v4_modify(actions: &[u8], params: &[String], deadline: u128) -> String {
    // params is bytes[]: count, one offset per item (from the start of the offsets), then each item as bytes.
    let items: Vec<String> = params.iter().map(|p| abi_bytes(&bytes(p))).collect();
    let mut arr = format!("{:064x}", items.len());
    let mut off = 32 * items.len();
    for it in &items {
        arr.push_str(&format!("{off:064x}"));
        off += it.len() / 2;
    }
    arr.push_str(&items.concat());
    let acts = abi_bytes(actions);
    // unlockData = abi.encode(bytes actions, bytes[] params): two offsets, then the two bodies.
    let unlock = format!("{:064x}{:064x}{acts}{arr}", 64, 64 + acts.len() / 2);
    let unlock_bytes = bytes(&unlock);
    format!("0x{}{:064x}{}{}", sel_hex("modifyLiquidities(bytes,uint256)"), 64, pad_u(deadline), abi_bytes(&unlock_bytes)).replace("0x0x", "0x")
}

/// `build_add_liquidity` for a Uniswap V4 pool (a 32-byte pool id): Permit2 approvals for the exact amounts, then one
/// `modifyLiquidities` that mints the position and pays both tokens (native ETH is sent with it and the rest swept back).
#[allow(clippy::too_many_arguments)]
/// How much of a wallet balance a Max button may use: native coins keep enough back for the network fee (and on
/// Solana the rent of new accounts); tokens can be used in full. Rounded down, never up, so it never exceeds the
/// balance. One rule for every page and tool.
pub fn spend_max(chain: &str, token: &str, balance: &str) -> String {
    let Ok(b) = balance.trim().parse::<f64>() else { return balance.to_string() };
    let t = token.trim().to_lowercase();
    let c = chain.trim().to_lowercase();
    let native = t.is_empty() || t == "native" || t == "sol" || t == crate::solana::SOL_MINT.to_lowercase() || t == crate::sui::SUI.to_lowercase() || t.trim_start_matches("0x").chars().all(|x| x == '0') || t == "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    if !native {
        return balance.trim().to_string();
    }
    let keep = match c.as_str() {
        "sui" => 0.1,
        "solana" => crate::soldex::SOL_RESERVE,
        "ethereum" | "1" => 0.002,
        _ => 0.0003,
    };
    keep_back(b, keep)
}

/// A coin balance less what must stay for costs.
pub fn keep_back(balance: f64, keep: f64) -> String {
    let left = (balance - keep).max(0.0);
    // Down to 9 decimals, as plain text.
    let s = format!("{:.9}", (left * 1e9).floor() / 1e9);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s.is_empty() { "0".into() } else { s }
}

/// A quarter and a half of a spendable amount, rounded down, for the quick amount buttons. None when there is nothing to split.
pub fn spend_parts(max: &str) -> Option<[String; 2]> {
    let m = max.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0)?;
    // No more decimals than the balance itself shows (at least 4), so a token never gets more than it has.
    let dp = max.trim().split_once('.').map_or(0, |(_, f)| f.len()).clamp(4, 9);
    let cut = |share: f64| {
        let f = 10f64.powi(dp as i32);
        let s = format!("{:.dp$}", (m * share * f).floor() / f);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    Some([cut(0.25), cut(0.5)]).filter(|p| p[0] != "0")
}

#[cfg(test)]
#[test]
fn quick_amounts_never_pass_the_balance() {
    assert_eq!(spend_parts("10").unwrap(), ["2.5", "5"]);
    assert_eq!(spend_parts("1.234567").unwrap(), ["0.308641", "0.617283"]);
    assert_eq!(spend_parts("400").unwrap(), ["100", "200"]);
    assert!(spend_parts("0").is_none() && spend_parts("").is_none() && spend_parts("0.0001").is_none());
}

async fn build_add_v4(a: &Map<String, Value>, listed_pair: &str, chain_name: &str, id: &str, chain: i64, wallet: &str, posm: &str, state_view: &str, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let id = id.to_string();
    let token_arg = opt_str(a, "token")?.ok_or_else(|| bad("token is required: which of the pool's two tokens the amount is in"))?;
    let amount_arg = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let key25 = format!("{:0<64}", &id[2..52]);
    let r = crate::positions::mc(http, chain, &[
        (posm.to_string(), bytes(&format!("{}{key25}", sel_hex("poolKeys(bytes25)")))),
        (state_view.to_string(), bytes(&format!("{}{}", sel_hex("getSlot0(bytes32)"), &id[2..]))),
    ]).await;
    let (Some(k), Some(s0)) = (r.first().cloned().flatten(), r.get(1).cloned().flatten()) else {
        return Err(ToolError("Could not read this V4 pool on chain. Try again in a moment.".into()));
    };
    let (c0, c1) = (a_word(&k, 0).unwrap_or_default(), a_word(&k, 1).unwrap_or_default());
    let fee = i_word(&k, 2).unwrap_or(0);
    let spacing = i_word(&k, 3).unwrap_or(0);
    let hooks = a_word(&k, 4).unwrap_or_default();
    let zero = "0x0000000000000000000000000000000000000000";
    if spacing <= 0 || (c0 == zero && c1 == zero) {
        return Err(ToolError("BTB could not find this V4 pool's key (its tokens, fee, spacing and hook) on the PositionManager.".into()));
    }
    let sqrt_price = w_word(&s0, 0).unwrap_or(W::ZERO);
    let tick = i_word(&s0, 1).unwrap_or(0);
    if sqrt_price.is_zero() {
        return Err(ToolError("This pool has no price yet.".into()));
    }
    let native_sym = if chain == 56 { "BNB" } else { "ETH" };

    // Both currencies: symbol, decimals, balance; for tokens also what Permit2 and the PositionManager may already take.
    let now = chrono::Utc::now().timestamp() as u128;
    let mut info: Vec<(String, u32, W, W, W, u128)> = Vec::new(); // symbol, decimals, balance, erc20 allowance to Permit2, permit2 amount, permit2 expiry
    for c in [&c0, &c1] {
        if c == zero {
            let bal = native_balance(http, chain, wallet).await;
            info.push((native_sym.to_string(), 18, W::from(bal), W::MAX, W::MAX, u128::MAX));
            continue;
        }
        let reads = vec![
            (c.clone(), bytes(&sel_hex("symbol()"))),
            (c.clone(), bytes(&sel_hex("decimals()"))),
            (c.clone(), bytes(&format!("{}{}", sel_hex("balanceOf(address)"), pad_addr(wallet)))),
            (c.clone(), bytes(&format!("{}{}{}", sel_hex("allowance(address,address)"), pad_addr(wallet), pad_addr(PERMIT2)))),
            (PERMIT2.to_string(), bytes(&format!("{}{}{}{}", sel_hex("allowance(address,address,address)"), pad_addr(wallet), pad_addr(c), pad_addr(posm)))),
        ];
        let t = crate::positions::mc(http, chain, &reads).await;
        let g = |j: usize| t.get(j).cloned().flatten();
        let sym = g(0).and_then(|x| { let h: String = x.iter().map(|y| format!("{y:02x}")).collect(); crate::swap::decode_string(&format!("0x{h}")) }).unwrap_or_else(|| "?".into());
        let dec = g(1).and_then(|x| i_word(&x, 0)).filter(|d| (0..=36).contains(d)).unwrap_or(18) as u32;
        let p2 = g(4);
        info.push((sym, dec, g(2).and_then(|x| w_word(&x, 0)).unwrap_or(W::ZERO), g(3).and_then(|x| w_word(&x, 0)).unwrap_or(W::ZERO),
            p2.as_ref().and_then(|x| w_word(x, 0)).unwrap_or(W::ZERO), p2.as_ref().and_then(|x| w_word(x, 1)).map(|e| e.to::<u128>()).unwrap_or(0)));
    }
    let want = token_arg.trim().to_lowercase();
    let listed: Vec<String> = listed_pair.split('-').map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect();
    let pair = if listed_pair.is_empty() { format!("{}-{}", info[0].0, info[1].0) } else { listed_pair.to_string() };
    let matches = |i: usize| {
        let c = if i == 0 { &c0 } else { &c1 };
        let native = c == zero && (want == native_sym.to_lowercase() || want == format!("w{}", native_sym.to_lowercase()) || want == "native");
        native || want == *c || want == info[i].0.to_lowercase() || listed.get(i).is_some_and(|l| *l == want)
    };
    let side: u8 = if matches(0) { 0 } else if matches(1) { 1 } else {
        return Err(ToolError(format!("token must be {} or {}.", info[0].0, info[1].0)));
    };
    let amount = parse_w(&amount_arg, info[side as usize].1).filter(|x| !x.is_zero()).ok_or_else(|| bad("amount must be a plain number above zero, e.g. \"100\" or \"0.5\""))?;
    let pct = match a.get("rangePct") {
        Some(Value::Null) => None,
        // 0 also means full range: some clients cannot send null.
        Some(v) if v.as_f64() == Some(0.0) => None,
        Some(v) => Some(v.as_f64().unwrap_or(5.0).clamp(0.1, 500.0)),
        None => Some(5.0),
    };
    let price_arg = |k: &str| a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).filter(|x| x.is_finite());
    let custom = match (price_arg("minPrice"), price_arg("maxPrice")) {
        (Some(lo), Some(hi)) if lo > 0.0 && hi > lo => Some((lo, hi)),
        (None, None) => None,
        _ => return Err(bad("give both minPrice and maxPrice (above zero, minPrice below maxPrice), or neither")),
    };
    let (tl, tu) = match custom {
        Some((lo, hi)) => {
            let k = 10f64.powi(info[1].1 as i32 - info[0].1 as i32);
            let ln = 1.0001f64.ln();
            let lower = usable((((lo * k).ln() / ln + 1e-3).floor() as i64).clamp(MIN_TICK as i64, MAX_TICK as i64) as i32, spacing);
            let mut upper = usable((((hi * k).ln() / ln - 1e-3).ceil() as i64).clamp(MIN_TICK as i64, MAX_TICK as i64) as i32, spacing);
            if upper <= lower {
                upper = lower + spacing;
            }
            (lower, upper)
        }
        None => range_ticks(tick, spacing, pct),
    };
    let (tl, tu) = shape_range(a, tick, spacing, tl, tu).map_err(ToolError)?;
    let (amt0, amt1) = add_amounts(sqrt_price, tl, tu, side, amount);
    if amt0.is_zero() && amt1.is_zero() {
        return Err(ToolError("The range is entirely on the other side of the price: deposit the other token instead.".into()));
    }
    let liquidity = liq_for(sqrt_price, tl, tu, amt0, amt1);
    if liquidity.is_zero() {
        return Err(ToolError("That amount is too small for this range.".into()));
    }
    let bps = a.get("slippageBps").and_then(|v| v.as_u64()).map(|b| b.clamp(1, 3000) as u32).unwrap_or(if chain == 4663 { 500 } else { 50 });
    // The most each side may take: the amount plus slippage, so a small move before it confirms still fits.
    let cap = |x: W| if x.is_zero() { W::ZERO } else { x * W::from(10_000 + bps) / W::from(10_000u32) + W::from(1u8) };
    let (max0, max1) = (cap(amt0), cap(amt1));

    let mut calls = Vec::new();
    let expiry = now + 30 * 24 * 3600;
    for (i, (c, need)) in [(&c0, max0), (&c1, max1)].into_iter().enumerate() {
        if c == zero || need.is_zero() {
            continue;
        }
        let (sym, dec, _, erc_allow, p2_amt, p2_exp) = &info[i];
        if *erc_allow < need {
            calls.push(Call { to: c.clone(), data: format!("0x095ea7b3{}{}", pad_addr(PERMIT2), pad_w(need)), value: 0, gas: None, label: format!("Approve exactly {} {sym} for Permit2", fmt_w(need, *dec)) });
        }
        if *p2_amt < need || *p2_exp <= now + 600 {
            let data = format!("0x{}{}{}{}{}", sel_hex("approve(address,address,uint160,uint48)"), pad_addr(c), pad_addr(posm), pad_w(need), pad_u(expiry)).replace("0x0x", "0x");
            calls.push(Call { to: PERMIT2.to_string(), data, value: 0, gas: None, label: format!("Let the Uniswap V4 position manager take exactly {} {sym} through Permit2 (30 days)", fmt_w(need, *dec)) });
        }
    }
    let owner = wallet.to_lowercase();
    let pool_key = format!("{}{}{}{}{}", pad_addr(&c0), pad_addr(&c1), pad_i(fee), pad_i(spacing), pad_addr(&hooks));
    let mint = format!("{pool_key}{}{}{}{}{}{}{:064x}{:064x}", pad_i(tl), pad_i(tu), pad_w(liquidity), pad_w(max0), pad_w(max1), pad_addr(&owner), 12 * 32, 0);
    let settle = format!("{}{}", pad_addr(&c0), pad_addr(&c1));
    let native_side = if c0 == zero { Some(max0) } else { None };
    let mut actions = vec![V4_MINT_POSITION, V4_SETTLE_PAIR];
    let mut params = vec![mint, settle];
    if native_side.is_some() {
        actions.push(V4_SWEEP);
        params.push(format!("{}{}", pad_addr(zero), pad_addr(&owner)));
    }
    let deadline = now + 1200;
    let data = v4_modify(&actions, &params, deadline);
    let value: u128 = native_side.map(|x| x.to::<u128>()).unwrap_or(0);
    let range_label = range_words(a, pct, custom.is_some());
    calls.push(Call { to: posm.to_string(), data, value, gas: None, label: format!("Open the {pair} position on Uniswap V4 ({range_label})") });

    let price1per0 = {
        let sp = sqrt_price.to_string().parse::<f64>().unwrap_or(0.0) / 2f64.powi(96);
        sp * sp * 10f64.powi(info[0].1 as i32 - info[1].1 as i32)
    };
    let (sym0, dec0, bal0, ..) = info[0].clone();
    let (sym1, dec1, bal1, ..) = info[1].clone();
    // The amount typed is exact: its cap stops at the balance, so Max works. Only the other side needs the margin.
    let (max0, max1) = if side == 0 && amt0 <= bal0 { (max0.min(bal0), max1) } else if side == 1 && amt1 <= bal1 { (max0, max1.min(bal1)) } else { (max0, max1) };
    let short: Vec<&str> = [(bal0 < max0).then_some(sym0.as_str()), (bal1 < max1).then_some(sym1.as_str())].into_iter().flatten().collect();
    let sim = if !short.is_empty() {
        json!({ "status": "skipped", "reason": format!("The wallet does not hold enough {}. Swap for it first (build_swap).", short.join(" and ")) })
    } else {
        flow(http, chain, wallet, &calls).await
    };
    let n = calls.len();
    let mut deposit = Map::new();
    deposit.insert(sym0.clone(), json!({ "address": c0, "amount": fmt_w(amt0, dec0), "max": fmt_w(max0, dec0), "walletBalance": fmt_w(bal0, dec0) }));
    deposit.insert(sym1.clone(), json!({ "address": c1, "amount": fmt_w(amt1, dec1), "max": fmt_w(max1, dec1), "walletBalance": fmt_w(bal1, dec1) }));
    let mut r = json!({
        "pool": format!("{}:{}", chain_name.to_lowercase().replace(' ', ""), id), "poolAddress": id, "pair": pair, "dex": "Uniswap V4", "chainId": chain, "wallet": wallet, "price1Per0": price1per0, "price0Per1": if price1per0 > 0.0 { 1.0 / price1per0 } else { 0.0 },
        "poolKey": { "currency0": c0, "currency1": c1, "fee": fee, "tickSpacing": spacing, "hooks": hooks },
        "deposit": deposit,
        "range": { "rangePct": pct, "tickLower": tl, "tickUpper": tu, "currentTick": tick, "tickSpacing": spacing, "inRangeNow": tick >= tl && tick < tu, "priceLow": 1.0001f64.powi(tl) * 10f64.powi(info[0].1 as i32 - info[1].1 as i32), "priceHigh": 1.0001f64.powi(tu) * 10f64.powi(info[0].1 as i32 - info[1].1 as i32) },
        "slippageBps": bps, "missingTokens": short, "simulation": sim, "transactions": tx_out(&calls, chain, wallet), "expiresInSeconds": 1200,
        "afterwards": "The position NFT goes to the wallet. wallet_positions shows it with its fees.",
        "notes": [
            "Sign and send the transactions in step order from the wallet; wait for each to confirm.",
            "Uniswap V4 takes tokens through Permit2: one approval of the exact amount to Permit2, then a Permit2 allowance for the position manager.",
            if native_side.is_some() { "Native ETH is sent with the deposit; whatever the position does not use comes back in the same transaction." } else { "The mint deadline is 20 minutes." },
            if hooks != zero { "This pool has a hook contract: it runs code on every deposit and swap. Check what it does before depositing." } else { "This pool has no hook." },
            "Concentrated ranges earn more but leave the range when price moves; impermanent loss applies to non-stable pairs.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    describe_range(a, &mut r["range"], custom.is_some(), price1per0, format!("{sym1} per {sym0}"));
    if !short.is_empty() {
        r["signLinkWithheld"] = json!(format!("Wallet does not hold enough {}. Swap for it first, then rebuild to get a sign link.", short.join(" and ")));
        return Ok(r);
    }
    let title = format!("Add liquidity to {pair}");
    let sims = last_sim(n, &r["simulation"]);
    Ok(with_sign_link(r, &title, wallet, &sims, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_vault_must_give_money_back() {
        use crate::vaults::Tried::*;
        assert!(refuse_unverified(Back(0.995)).is_none() && refuse_unverified(Back(0.5)).is_none());
        assert!([Back(0.0), Refused, Open].into_iter().all(|t| refuse_unverified(t).is_some()));
        assert!(loss_warning(Back(1.0)).is_none() && loss_warning(Back(0.995)).is_none() && loss_warning(Open).is_none());
        assert!(loss_warning(Back(0.95)).unwrap().starts_with("You would lose 5.0% at once"));
        assert!(loss_warning(Back(0.0)).unwrap().starts_with("Nothing came back"));
    }

    #[test]
    fn one_tick_and_one_side() {
        let f = |v: Value, tick, sp, tl, tu| shape_range(v.as_object().unwrap(), tick, sp, tl, tu);
        assert_eq!(f(json!({}), 105, 10, 50, 150), Ok((50, 150)));
        assert_eq!(f(json!({ "rangeTicks": 1 }), 105, 10, 0, 0), Ok((100, 110)));
        assert_eq!(f(json!({ "rangeTicks": 1 }), -5, 10, 0, 0), Ok((-10, 0)));
        assert_eq!(f(json!({ "oneSide": "above" }), 105, 10, 50, 150), Ok((110, 150)));
        assert_eq!(f(json!({ "oneSide": "below" }), 105, 10, 50, 150), Ok((50, 100)));
        assert_eq!(f(json!({ "oneSide": "below" }), 100, 10, 50, 150), Ok((50, 90)), "never touches the price");
        assert_eq!(f(json!({ "oneSide": "above", "rangeTicks": 1 }), 105, 10, 0, 0), Ok((110, 120)));
        assert_eq!(f(json!({ "oneSide": "below" }), 105, 10, 110, 150), Ok((60, 100)), "mirrored");
        assert!(f(json!({ "oneSide": "up" }), 0, 10, 0, 10).is_err() && f(json!({ "rangeTicks": 5000 }), 0, 10, 0, 10).is_err());
        assert_eq!(range_words(json!({ "rangeTicks": 1, "oneSide": "above" }).as_object().unwrap(), Some(5.0), false), "1 tick, above the price only");
    }

    #[test]
    fn a_deposit_can_be_paid_with_the_coin() {
        let w = |x: u64| W::from(x);
        assert!(pay_native(true, false, w(5), w(9), w(0), w(1)), "asked for: always");
        assert!(pay_native(false, true, w(5), w(4), w(6), w(1)), "auto: the wrapped token is short and the coin covers it");
        assert!(!pay_native(false, true, w(5), w(5), w(9), w(1)), "auto: enough wrapped token");
        assert!(!pay_native(false, true, w(5), w(4), w(5), w(1)), "auto: nothing left for fees");
        assert!(!pay_native(false, false, w(5), w(0), w(9), w(1)) && !pay_native(true, true, w(0), w(0), w(9), w(1)));
        let d = mint_with_refund("0x88316456aa");
        assert!(d.starts_with("0xac9650d8") && d.contains("88316456aa") && d.contains("12210e8a"), "{d}");
        assert!(is_native_name("ETH") && is_native_name("0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE") && !is_native_name("WETH"));
    }
}
