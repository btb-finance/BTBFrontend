//! Sell several tokens at once (`build_sell_many`, `sell_many_status`).
//!
//! Where CoW Protocol runs, each token becomes its own sell order with a minimum price and an end time. The wallet's
//! transaction only approves the tokens and switches the orders on, so a price move cannot fail it, and an order that
//! finds no buyer leaves the others alone. On other chains each token is a normal swap (build_swap): sales whose dry run
//! fails are left out. Nothing here signs.

use crate::builders::{allowance, approve_data, balance_of, build_swap, decimals, flow, pad_u, symbol, tx_out, units, wallet_arg, Call};
use crate::lite::token_chain_id;
use crate::tools::{bad, opt_str, Ctx, ToolError};
use alloy_primitives::{hex, keccak256, B256};
use serde_json::{json, Map, Value};
use std::time::Duration;

const SETTLEMENT: &str = "0x9008D19f58AAbD9eD0D60971565AA8510560ab41";
const RELAYER: &str = "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110";
const NATIVE: &str = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
const MAX_TOKENS: usize = 20;
/// The BTB fee on CoW orders. 0 until BTB has accepted CoW's Integrator Terms, which partner fees fall under; then
/// crate::swap::BTB_SWAP_FEE_BPS, like every other swap.
const COW_FEE_BPS: u32 = 0;
/// CoW keeps this much of a partner's fee by default (their CIP-90).
const COW_SHARE_PCT: f64 = 25.0;

/// The chain's name in CoW's order book address; None where CoW does not run.
pub fn cow_network(chain: i64) -> Option<&'static str> {
    Some(match chain {
        1 => "mainnet",
        56 => "bnb",
        100 => "xdai",
        137 => "polygon",
        4663 => "robinhood",
        8453 => "base",
        9745 => "plasma",
        42161 => "arbitrum_one",
        43114 => "avalanche",
        57073 => "ink",
        _ => return None,
    })
}

fn word(b: &[u8]) -> [u8; 32] {
    let mut x = [0u8; 32];
    x[32 - b.len()..].copy_from_slice(b);
    x
}
fn addr_word(a: &str) -> [u8; 32] {
    word(&hex::decode(a).unwrap_or_default())
}

#[derive(Clone, Debug)]
struct Order {
    sell: String,
    buy: String,
    owner: String,
    sell_amount: u128,
    buy_min: u128,
    valid_to: u32,
    app_data: String,
}

impl Order {
    /// The order's id: its EIP-712 digest, then the owner, then the end time.
    fn uid(&self, chain: i64) -> String {
        let mut d = Vec::new();
        for w in [
            keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)").0,
            keccak256("Gnosis Protocol").0,
            keccak256("v2").0,
            word(&(chain as u64).to_be_bytes()),
            addr_word(SETTLEMENT),
        ] {
            d.extend_from_slice(&w);
        }
        let mut o = Vec::new();
        for w in [
            keccak256("Order(address sellToken,address buyToken,address receiver,uint256 sellAmount,uint256 buyAmount,uint32 validTo,bytes32 appData,uint256 feeAmount,string kind,bool partiallyFillable,string sellTokenBalance,string buyTokenBalance)").0,
            addr_word(&self.sell),
            addr_word(&self.buy),
            addr_word(&self.owner),
            word(&self.sell_amount.to_be_bytes()),
            word(&self.buy_min.to_be_bytes()),
            word(&self.valid_to.to_be_bytes()),
            keccak256(self.app_data.as_bytes()).0,
            [0u8; 32],
            keccak256("sell").0,
            [0u8; 32],
            keccak256("erc20").0,
            keccak256("erc20").0,
        ] {
            o.extend_from_slice(&w);
        }
        let mut m = vec![0x19, 0x01];
        m.extend_from_slice(keccak256(&d).as_slice());
        m.extend_from_slice(keccak256(&o).as_slice());
        let digest: B256 = keccak256(&m);
        format!("0x{}{}{:08x}", hex::encode(digest), self.owner.trim_start_matches("0x").to_lowercase(), self.valid_to)
    }

    fn body(&self) -> Value {
        json!({
            "sellToken": self.sell, "buyToken": self.buy, "receiver": self.owner, "from": self.owner,
            "sellAmount": self.sell_amount.to_string(), "buyAmount": self.buy_min.to_string(), "validTo": self.valid_to, "feeAmount": "0",
            "kind": "sell", "partiallyFillable": false, "sellTokenBalance": "erc20", "buyTokenBalance": "erc20",
            "signingScheme": "presign", "signature": "0x", "appData": self.app_data, "appDataHash": keccak256(self.app_data.as_bytes()).to_string(),
        })
    }
}

/// `setPreSignature(bytes orderUid, bool signed)`: the owner switches an order on (or off).
fn presign_data(uid: &str) -> String {
    let u = uid.trim_start_matches("0x");
    let pad = (64 - u.len() % 64) % 64;
    format!("0x{}{}{}{}{u}{}", crate::launchpads::selector("setPreSignature(bytes,bool)"), pad_u(64), pad_u(1), pad_u(u.len() as u128 / 2), "0".repeat(pad))
}

fn app_data() -> String {
    let mut meta = json!({});
    if COW_FEE_BPS > 0 {
        meta["partnerFee"] = json!({ "recipient": crate::swap::fee_receiver(), "volumeBps": COW_FEE_BPS });
    }
    json!({ "appCode": "BTB Finance", "metadata": meta, "version": "1.16.0" }).to_string()
}

/// CoW's refusal in plain words.
fn why(v: &Value) -> String {
    match v["errorType"].as_str().unwrap_or("") {
        "NoLiquidity" => "Nobody buys this token right now.".into(),
        "UnsupportedToken" => "This token cannot be sold this way.".into(),
        "SellAmountDoesNotCoverFee" | "ZeroAmount" => "Worth less than the network cost of selling it.".into(),
        _ => v["description"].as_str().filter(|d| !d.is_empty()).map_or("No price for this token right now.".into(), |d| d.chars().take(160).collect()),
    }
}

async fn cow_post(http: &reqwest::Client, net: &str, path: &str, body: &Value) -> Result<Value, String> {
    // CoW limits how often one server may ask: a few at a time, and a busy answer is asked again.
    static LINE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let _turn = LINE.acquire().await;
    let mut tries = 0;
    let r = loop {
        let r = http.post(format!("https://api.cow.fi/{net}/api/v1/{path}")).json(body).timeout(Duration::from_secs(12)).send().await.map_err(|_| "CoW Swap did not answer in time.".to_string())?;
        if r.status().as_u16() != 429 {
            break r;
        }
        tries += 1;
        if tries == 4 {
            return Err("CoW Swap is busy. Try again in a moment.".into());
        }
        tokio::time::sleep(Duration::from_millis(1200 * tries)).await;
    };
    let good = r.status().is_success();
    let v: Value = r.json().await.map_err(|_| "CoW Swap gave no usable answer.".to_string())?;
    if good { Ok(v) } else { Err(why(&v)) }
}

/// A price, remembered for 40 seconds: ticking one more token does not ask for all the others again.
async fn quote(http: &reqwest::Client, net: &str, key: String, ask: &Value) -> Result<Value, String> {
    type Known = std::collections::HashMap<String, (std::time::Instant, Value)>;
    static KNOWN: std::sync::LazyLock<std::sync::Mutex<Known>> = std::sync::LazyLock::new(Default::default);
    if let Some((_, v)) = KNOWN.lock().unwrap().get(&key).filter(|(at, _)| at.elapsed().as_secs() < 40) {
        return Ok(v.clone());
    }
    let q = cow_post(http, net, "quote", ask).await?;
    let v = json!({ "buyAmount": q["quote"]["buyAmount"], "verified": q["verified"] });
    let mut m = KNOWN.lock().unwrap();
    m.retain(|_, (at, _)| at.elapsed().as_secs() < 40);
    m.insert(key, (std::time::Instant::now(), v.clone()));
    Ok(v)
}

async fn hand_over(http: &reqwest::Client, net: &str, chain: i64, order: Option<Order>) -> Result<(), String> {
    let Some(o) = order else { return Ok(()) };
    let got = cow_post(http, net, "orders", &o.body()).await?;
    if got.as_str().is_some_and(|u| u.eq_ignore_ascii_case(&o.uid(chain))) { Ok(()) } else { Err("CoW Swap answered with a different order.".into()) }
}

/// The least an order accepts: the quote after the BTB fee, less the room for price moves.
fn floor_amount(quoted: u128, fee_bps: u32, slippage_bps: u32) -> u128 {
    let x = |v: u128, bps: u32| v / 10_000 * (10_000 - bps as u128) + v % 10_000 * (10_000 - bps as u128) / 10_000;
    x(x(quoted, fee_bps), slippage_bps)
}

/// A token contract: the zero address and 0xeeee... stand for the chain's own coin.
pub fn is_token(a: &str) -> bool {
    crate::launchpads::is_addr(a) && !a.eq_ignore_ascii_case(NATIVE) && a.trim_start_matches("0x").bytes().any(|b| b != b'0')
}

struct Sale {
    token: String,
    symbol: String,
    amount: String,
    value_usd: Option<f64>,
    get: f64,
    get_usd: Option<f64>,
    min: f64,
    calls: Vec<Call>,
    order: Option<Order>,
    untested: bool,
    unpriced: bool,
}

struct Left {
    token: String,
    symbol: String,
    reason: String,
}

struct Job<'a, 'c> {
    ctx: &'a Ctx<'c>,
    chain: i64,
    wallet: &'a str,
    out: &'a str,
    out_dec: u32,
    out_px: Option<f64>,
    slippage: u32,
    valid_to: u32,
    max_loss: f64,
}

fn round(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

impl Job<'_, '_> {
    async fn one(&self, given: &str) -> Result<Sale, Left> {
        let http = self.ctx.http;
        let left = |token: &str, symbol: &str, reason: String| Left { token: token.into(), symbol: symbol.into(), reason };
        let name = crate::tokens::chain_name(self.chain);
        let token = crate::swap::resolve_token(http, self.ctx.tokens, given, &name).await.map_err(|e| left(given, given, e.0))?;
        if !is_token(&token) {
            return Err(left(given, given, "The chain's own coin pays for gas, so it is not sold here.".into()));
        }
        if token.eq_ignore_ascii_case(self.out) {
            return Err(left(&token, given, "This is the token you are selling into.".into()));
        }
        let (sym, bal, dec, meta) = futures::join!(symbol(http, self.chain, &token), balance_of(http, self.chain, &token, self.wallet), decimals(http, self.chain, &token), crate::swap::token_meta(http, self.ctx.tokens, self.chain, &token));
        let bal = bal.map_err(|_| left(&token, &sym, "Its balance could not be read. Try again.".into()))?;
        let dec = dec.map_err(|_| left(&token, &sym, "This does not look like a normal token.".into()))?;
        if bal == 0 {
            return Err(left(&token, &sym, "The wallet holds none of it.".into()));
        }
        let amount = units(bal, dec);
        let px = meta.ok().and_then(|m| m.2);
        let value_usd = px.map(|p| amount.parse::<f64>().unwrap_or(0.0) * p);
        let unwrap = self.out == "ETH" && crate::tokens::wrapped_native(self.chain).is_some_and(|w| w.eq_ignore_ascii_case(&token));
        let human = |raw: u128| raw as f64 / 10f64.powi(self.out_dec as i32);
        let mut sale = Sale { token: token.clone(), symbol: sym.clone(), amount: amount.clone(), value_usd, get: 0.0, get_usd: None, min: 0.0, calls: vec![], order: None, untested: false, unpriced: false };
        match cow_network(self.chain).filter(|_| !unwrap) {
            Some(net) => {
                let app = app_data();
                let buy = if self.out == "ETH" { NATIVE } else { self.out };
                let ask = json!({ "sellToken": token, "buyToken": buy, "from": self.wallet, "receiver": self.wallet, "kind": "sell", "sellAmountBeforeFee": bal.to_string(), "signingScheme": "presign", "onchainOrder": false, "appData": app, "validTo": self.valid_to });
                let (q, allow) = futures::join!(quote(http, net, format!("{net}:{}:{token}:{buy}:{bal}", self.wallet).to_lowercase(), &ask), allowance(http, self.chain, &token, self.wallet, RELAYER));
                let q = q.map_err(|e| left(&token, &sym, e))?;
                let quoted: u128 = q["buyAmount"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0);
                let min = floor_amount(quoted, COW_FEE_BPS, self.slippage);
                if min == 0 {
                    return Err(left(&token, &sym, "Worth less than the network cost of selling it.".into()));
                }
                sale.get = human(floor_amount(quoted, COW_FEE_BPS, 0));
                sale.min = human(min);
                sale.untested = q["verified"] == json!(false);
                let allow = allow.unwrap_or(0);
                if allow < bal {
                    // Ethereum's USDT refuses a new allowance while an old one stands.
                    if allow > 0 && token.eq_ignore_ascii_case("0xdac17f958d2ee523a2206206994597c13d831ec7") {
                        sale.calls.push(Call { to: token.clone(), data: approve_data(RELAYER, 0), value: 0, gas: None, label: format!("Reset the old {sym} approval") });
                    }
                    sale.calls.push(Call { to: token.clone(), data: approve_data(RELAYER, bal), value: 0, gas: None, label: format!("Approve exactly {amount} {sym} for CoW Swap") });
                }
                let order = Order { sell: token.clone(), buy: buy.into(), owner: self.wallet.into(), sell_amount: bal, buy_min: min, valid_to: self.valid_to, app_data: app };
                sale.calls.push(Call { to: SETTLEMENT.into(), data: presign_data(&order.uid(self.chain)), value: 0, gas: None, label: format!("Switch on the order to sell {amount} {sym}") });
                sale.order = Some(order);
            }
            None => {
                let mut a = Map::new();
                for (k, v) in [("chain", json!(self.chain.to_string())), ("tokenIn", json!(token)), ("tokenOut", json!(self.out)), ("amount", json!("max")), ("wallet", json!(self.wallet)), ("slippageBps", json!(self.slippage))] {
                    a.insert(k.into(), v);
                }
                let mut r = build_swap(&a, self.ctx).await;
                if r.as_ref().is_err_and(|e| e.0.contains("429")) {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    r = build_swap(&a, self.ctx).await;
                }
                let r = r.map_err(|e| left(&token, &sym, if e.0.contains("429") { "The price service is busy. Try again in a moment.".into() } else if e.0.contains("http") { "The price service did not answer. Try again in a moment.".into() } else { e.0 }))?;
                if r["simulation"]["status"] == "reverted" {
                    return Err(left(&token, &sym, format!("The sale fails when tested: {}", r["simulation"]["reason"].as_str().unwrap_or("no reason given"))));
                }
                let f = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.replace(',', "").parse().ok())).unwrap_or(0.0);
                sale.get = f(&r["quote"]["amountOut"]);
                sale.min = f(&r["quote"]["minReceived"]);
                for t in r["transactions"].as_array().into_iter().flatten() {
                    let s = |k: &str| t[k].as_str().unwrap_or("").to_string();
                    let value = u128::from_str_radix(s("value").trim_start_matches("0x"), 16).unwrap_or(0);
                    sale.calls.push(Call { to: s("to"), data: s("data"), value, gas: None, label: s("label") });
                }
            }
        }
        sale.get_usd = self.out_px.map(|p| sale.get * p);
        sale.unpriced = sale.value_usd.is_none() || sale.get_usd.is_none();
        if let (Some(v), Some(g)) = (sale.value_usd, sale.get_usd)
            && v > 0.0
            && (1.0 - g / v) * 100.0 > self.max_loss
        {
            return Err(left(&token, &sym, format!("Selling loses {:.0}% of its value: about ${} for ${} of it.", (1.0 - g / v) * 100.0, round(g), round(v))));
        }
        Ok(sale)
    }
}

/// Approvals first, then what uses them. Each call keeps the number of its sale.
fn in_order(sales: &mut [Sale]) -> (Vec<Call>, Vec<usize>) {
    let (mut calls, mut who) = (vec![], vec![]);
    for orders in [false, true] {
        for (i, s) in sales.iter().enumerate() {
            for c in s.calls.iter().filter(|c| s.order.is_none() && !orders || s.order.is_some() && (c.to == SETTLEMENT) == orders) {
                calls.push(Call { to: c.to.clone(), data: c.data.clone(), value: c.value, gas: None, label: c.label.clone() });
                who.push(i);
            }
        }
    }
    (calls, who)
}

pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = token_chain_id(&chain_in).filter(|c| cow_network(*c).is_some() || crate::swap::kyber_slug(*c).is_some()).ok_or_else(|| ToolError(format!("Tokens cannot be sold on \"{chain_in}\" here.")))?;
    let wallet = wallet_arg(a)?;
    let mut tokens: Vec<String> = Vec::new();
    for t in opt_str(a, "tokens")?.ok_or_else(|| bad("tokens is required: addresses or symbols, separated by commas"))?.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if !tokens.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            tokens.push(t.into());
        }
    }
    if tokens.is_empty() || tokens.len() > MAX_TOKENS {
        return Err(bad(&format!("give 1 to {MAX_TOKENS} tokens")));
    }
    let place = a.get("place").is_some_and(|v| v == &json!(true) || v == "true" || v == "1");
    let safe = crate::safe::is_safe(http, chain, &wallet).await;
    let get_n = |k: &str, d: f64, lo: f64, hi: f64| a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(d).clamp(lo, hi);
    // A Safe waits for its owners: more time, and more room for the price to move before they have signed.
    let slippage = get_n("slippageBps", if safe { 300.0 } else { 100.0 }, 10.0, 3000.0) as u32;
    let hours = get_n("validHours", if safe { 72.0 } else { 3.0 }, 1.0, 720.0);
    let native = crate::swap::native_symbol(chain);
    let out_in = opt_str(a, "tokenOut")?.unwrap_or_else(|| "ETH".into());
    let out = if ["ETH", "NATIVE", NATIVE, native].iter().any(|n| n.eq_ignore_ascii_case(&out_in)) { "ETH".to_string() } else { crate::swap::resolve_token(http, ctx.tokens, &out_in, &chain_in).await? };
    let (out_sym, out_dec, out_px) = crate::swap::token_meta(http, ctx.tokens, chain, &out).await.map_err(ToolError)?;
    let valid_to = (chrono::Utc::now().timestamp() + (hours * 3600.0) as i64) as u32;
    let job = Job { ctx, chain, wallet: &wallet, out: &out, out_dec, out_px, slippage, valid_to, max_loss: get_n("maxLossPct", 15.0, 1.0, 100.0) };

    let (mut sales, mut left): (Vec<Sale>, Vec<Left>) = (vec![], vec![]);
    for some in tokens.chunks(if cow_network(chain).is_some() { 7 } else { 2 }) {
        let mut asks = Vec::new();
        for t in some {
            asks.push(job.one(t));
        }
        for r in futures::future::join_all(asks).await {
            match r {
                Ok(s) => sales.push(s),
                Err(l) => left.push(l),
            }
        }
    }

    // The whole transaction is dry run in order; a token that breaks it is left out and the rest is tried again.
    let mut sim = json!({ "status": "skipped", "reason": "Nothing to sell." });
    let (mut calls, mut who) = in_order(&mut sales);
    while !sales.is_empty() {
        sim = flow(http, chain, &wallet, &calls).await;
        let Some(bad_step) = sim["step"].as_u64().filter(|_| sim["status"] == "reverted") else { break };
        let i = who.get(bad_step as usize - 1).copied().unwrap_or(0);
        let s = sales.remove(i);
        left.push(Left { token: s.token, symbol: s.symbol, reason: format!("It fails when tested: {}", sim["reason"].as_str().unwrap_or("no reason given")) });
        (calls, who) = in_order(&mut sales);
    }

    // Orders are handed to CoW Swap only when asked. They cannot trade until the wallet's own transaction switches them on.
    if place && let Some(net) = cow_network(chain) {
        let mut sends = Vec::new();
        for s in &sales {
            sends.push(hand_over(http, net, chain, s.order.clone()));
        }
        let posted = futures::future::join_all(sends).await;
        for (i, r) in posted.into_iter().enumerate().rev() {
            if let Err(e) = r {
                let s = sales.remove(i);
                left.push(Left { token: s.token, symbol: s.symbol, reason: e });
            }
        }
        (calls, _) = in_order(&mut sales);
    }

    let orders = sales.iter().any(|s| s.order.is_some());
    let sum = |f: &dyn Fn(&Sale) -> f64| sales.iter().map(f).fold(0.0, |a, b| a + b);
    let rows: Vec<Value> = sales
        .iter()
        .map(|s| {
            json!({ "token": s.token, "symbol": s.symbol, "amount": s.amount, "valueUsd": s.value_usd.map(round), "get": s.get, "getUsd": s.get_usd.map(round), "getAtLeast": s.min,
                "orderId": s.order.as_ref().filter(|_| place).map(|o| o.uid(chain)) })
        })
        .collect();
    let mut notes = vec![];
    if orders {
        notes.push("Each token is its own CoW Swap order. The transaction only approves the tokens and switches the orders on, so a price move cannot fail it. An order that finds no buyer before it ends sells nothing and the token stays in the wallet.".to_string());
        let fee = if COW_FEE_BPS > 0 { format!("The BTB fee is {}%, already in these numbers; CoW Swap keeps {COW_SHARE_PCT}% of it.", COW_FEE_BPS as f64 / 100.0) } else { "There is no BTB fee on these orders.".into() };
        notes.push(format!("{fee} The network cost of each sale comes out of the sale."));
    } else {
        notes.push("Each token is a normal swap. Sales that failed the dry run were left out.".to_string());
    }
    notes.push(if !place { "This is only a price. Call again with place true for the transaction." } else if orders { "Nothing was signed. The orders wait at CoW Swap and cannot trade until the wallet signs." } else { "Nothing was signed or sent." }.into());
    let names = |f: fn(&Sale) -> bool| sales.iter().filter(|s| f(s)).map(|s| s.symbol.as_str()).collect::<Vec<_>>().join(", ");
    let mut warnings = Vec::new();
    for (list, text) in [(names(|s| s.untested), "Could not be tested first, and stays in the wallet if it does not sell"), (names(|s| s.unpriced), "No market price to compare with, so check what you get")] {
        if !list.is_empty() {
            warnings.push(format!("{text}: {list}."));
        }
    }
    let mut out_v = json!({
        "chainId": chain, "chain": crate::tokens::chain_name(chain), "wallet": wallet, "isSafe": safe,
        "method": if orders { "orders" } else { "swaps" },
        "tokenOut": { "symbol": out_sym, "address": if out == "ETH" { Value::Null } else { json!(out) } },
        "sells": rows,
        "leftOut": left.iter().map(|l| json!({ "token": l.token, "symbol": l.symbol, "reason": l.reason })).collect::<Vec<_>>(),
        "total": { "get": sum(&|s| s.get), "getAtLeast": sum(&|s| s.min), "getUsd": out_px.map(|p| round(sum(&|s| s.get) * p)) },
        "ordersEndAt": if orders { json!(chrono::DateTime::from_timestamp(valid_to as i64, 0).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))) } else { Value::Null },
        "btbFeePct": if orders { COW_FEE_BPS } else { crate::swap::BTB_SWAP_FEE_BPS } as f64 / 100.0, "slippageBps": slippage, "placed": place && !sales.is_empty(),
        "simulation": sim, "transactions": [],
        "warnings": warnings, "notes": notes,
    });
    if !place || sales.is_empty() {
        return Ok(out_v);
    }
    out_v["transactions"] = tx_out(&calls, chain, &wallet);
    let title = format!("Sell {} for {out_sym}", if sales.len() == 1 { sales[0].symbol.clone() } else { format!("{} tokens", sales.len()) });
    let one = if out_v["simulation"]["status"] == "passed" { json!({ "status": "passed" }) } else { out_v["simulation"].clone() };
    let sims: Vec<Option<Value>> = calls.iter().map(|_| Some(one.clone())).collect();
    Ok(crate::signlink::with_sign_link(out_v, &title, &wallet, &sims, None))
}

/// Where orders stand: waiting for the wallet, open, sold, ended or cancelled.
pub async fn status(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = token_chain_id(&chain_in).unwrap_or(0);
    let net = cow_network(chain).ok_or_else(|| ToolError(format!("There are no sell orders on \"{chain_in}\".")))?;
    let list = opt_str(a, "orders")?.ok_or_else(|| bad("orders is required: order ids separated by commas"))?;
    let ids: Vec<&str> = list.split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
    if ids.is_empty() || ids.len() > MAX_TOKENS || ids.iter().any(|x| x.len() != 114 || !x.starts_with("0x") || !x[2..].bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(bad(&format!("give 1 to {MAX_TOKENS} order ids (0x and 112 hex characters)")));
    }
    let http = ctx.http;
    let mut asks = Vec::new();
    for id in &ids {
        asks.push(order_state(http, net, chain, id));
    }
    let rows = futures::future::join_all(asks).await;
    Ok(json!({ "chainId": chain, "orders": rows, "note": "Amounts are in the tokens' smallest units." }))
}

async fn order_state(http: &reqwest::Client, net: &str, chain: i64, id: &str) -> Value {
        let v: Value = match http.get(format!("https://api.cow.fi/{net}/api/v1/orders/{id}")).timeout(Duration::from_secs(10)).send().await {
            Ok(r) => r.json().await.unwrap_or(Value::Null),
            Err(_) => Value::Null,
        };
        let state = match v["status"].as_str().unwrap_or("") {
            "presignaturePending" => "waiting for the wallet",
            "open" => "selling",
            "fulfilled" => "sold",
            "cancelled" => "cancelled",
            "expired" => "ended without a sale",
            _ => "unknown",
        };
        json!({ "orderId": id, "state": state, "token": v["sellToken"], "sold": v["executedSellAmount"], "received": v["executedBuyAmount"], "link": format!("https://explorer.cow.fi/{}orders/{id}", explorer(chain)) })
}

fn explorer(chain: i64) -> String {
    match cow_network(chain) {
        Some("mainnet") | None => String::new(),
        Some("arbitrum_one") => "arb1/".into(),
        Some("xdai") => "gc/".into(),
        Some(n) => format!("{n}/"),
    }
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    vec![
        json!({ "name": "build_sell_many", "title": "Sell several tokens at once (unsigned)",
            "description": "Sell the wallet's whole balance of several tokens on one chain into one token, with one confirmation in wallets that batch and one Safe transaction for a Safe. On Ethereum, Base, BNB Chain, Arbitrum, Robinhood Chain, Polygon, Avalanche, Gnosis, Ink and Plasma each token becomes its own CoW Swap order with a minimum price and an end time: the transaction only approves and switches the orders on, so price moves cannot fail it and one token that does not sell does not stop the others. On other chains they are normal swaps. Tokens nobody buys, or that lose too much, are left out with the reason. Without place it only prices; with place true it hands the orders to CoW Swap (they cannot trade until the wallet signs) and returns the transactions and signLink.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id, e.g. \"base\"." },
                "wallet": { "type": "string", "description": "The 0x wallet or Safe that holds the tokens." },
                "tokens": { "type": "string", "description": "Tokens to sell, 1 to 20, addresses (safest) or symbols, separated by commas. The whole balance of each is sold." },
                "tokenOut": { "type": "string", "description": "What to get: \"ETH\" for the chain's own coin (default), or a token address or symbol such as \"USDC\"." },
                "place": { "type": "boolean", "description": "false (default): prices only. true: also hand over the orders and return the transactions to sign. Only after the person agreed to the prices." },
                "slippageBps": { "type": "integer", "minimum": 10, "maximum": 3000, "description": "How far below the quote an order may sell. Default 100 (300 for a Safe, whose owners need time to sign)." },
                "validHours": { "type": "number", "minimum": 1, "maximum": 720, "description": "How long the orders stay open. Default 3 hours (72 for a Safe)." },
                "maxLossPct": { "type": "number", "minimum": 1, "maximum": 100, "description": "Leave out a token that would lose more than this share of its value. Default 15." }
            }, "required": ["chain", "wallet", "tokens"] },
            "annotations": write }),
        json!({ "name": "sell_many_status", "title": "Status of sell orders",
            "description": "Where the orders of build_sell_many stand: waiting for the wallet, selling, sold, ended without a sale, or cancelled.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id." },
                "orders": { "type": "string", "description": "Order ids (orderId from build_sell_many), separated by commas, up to 20." }
            }, "required": ["chain", "orders"] },
            "annotations": read }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(valid_to: u32) -> Order {
        Order { sell: "0xfFf9976782d46CC05630D1f6eBAb18b2324d6B14".into(), buy: NATIVE.into(), owner: "0x00000000000000000000000000000000000B7B00".into(), sell_amount: 10u128.pow(17), buy_min: 9 * 10u128.pow(16), valid_to, app_data: app_data() }
    }

    #[test]
    fn floor_takes_fee_then_slippage() {
        assert_eq!(floor_amount(1_000_000, 100, 0), 990_000);
        assert_eq!(floor_amount(1_000_000, 100, 100), 980_100);
        assert_eq!(floor_amount(0, 100, 100), 0);
        assert!(floor_amount(u128::MAX, 0, 100) > 0);
    }

    #[test]
    fn order_id_and_presign_shape() {
        let uid = order(1_800_000_000).uid(1);
        assert_eq!(uid.len(), 114);
        assert!(uid.ends_with("00000000000000000000000000000000000b7b006b49d200"));
        let d = presign_data(&uid);
        assert!(d.starts_with("0xec6cb13f"), "{d}");
        assert_eq!((d.len() - 10) % 64, 0);
        assert!(d.contains(uid.trim_start_matches("0x")));
    }

    /// The test network takes our order, fee included, and gives it the id we worked out ourselves.
    #[tokio::test]
    #[ignore = "posts an order to CoW's test network; needs POST_TEST_ORDER=yes"]
    async fn sepolia_takes_the_order() {
        // Running every ignored test at once must not post anything.
        if std::env::var("POST_TEST_ORDER").as_deref() != Ok("yes") {
            return;
        }
        let o = order((chrono::Utc::now().timestamp() + 72 * 3600) as u32);
        let got = cow_post(&reqwest::Client::new(), "sepolia", "orders", &o.body()).await.expect("taken");
        assert_eq!(got.as_str().unwrap(), o.uid(11155111));
    }
}
