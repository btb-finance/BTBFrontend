//! Bridges with Solana or Sui on either side, through LI.FI. The EVM side is in builders.rs; here is what the other two
//! networks need: their names, coins and balances, who receives, and the ready-made transaction LI.FI gives for them.
//!
//! Those bytes are signed as they came. They get a link only when the exact bytes passed a dry run that takes no more
//! than the amount asked for out of the wallet.

use crate::builders::LifiChain;
use crate::launchpads::is_addr;
use crate::solana::{rpc, SOL_MINT, SYSTEM_PROGRAM};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

/// LI.FI's own numbers for the two networks.
pub const SOL_ID: i64 = 1151111081099710;
pub const SUI_ID: i64 = 9270000000000000;
/// Circle's own USDC on Sui. An older bridged coin has the same name, and nobody who says USDC means that one.
const SUI_USDC: &str = "0xdba34672e30cb065b1f93e3ab55318768fd6fef66c15942c9f7cb846e2f900e7::usdc::USDC";
/// SOL and SUI a bridge may take besides the amount: network fee, new accounts and the delivery fee.
const MOST_SOL: f64 = 0.03;
const MOST_SUI: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind { Evm, Sol, Sui }

impl Kind {
    pub fn name(self) -> &'static str {
        match self { Kind::Evm => "EVM", Kind::Sol => "Solana", Kind::Sui => "Sui" }
    }
    /// The type LI.FI gives its networks.
    pub fn vm(self) -> &'static str {
        match self { Kind::Evm => "EVM", Kind::Sol => "SVM", Kind::Sui => "MVM" }
    }
    pub fn owns(self, address: &str) -> bool {
        match self { Kind::Evm => is_addr(address), Kind::Sol => crate::solana::is_address(address), Kind::Sui => crate::sui::is_address(address) }
    }
    /// An address to ask a price with while nobody is connected. Never part of anything to sign.
    pub fn nobody(self) -> &'static str {
        match self {
            Kind::Evm => "0x000000000000000000000000000000000000dEaD",
            Kind::Sol => "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin",
            Kind::Sui => "0x00000000000000000000000000000000000000000000000000000000000dead1",
        }
    }
}

pub fn kind(id: i64) -> Kind {
    match id { SOL_ID => Kind::Sol, SUI_ID => Kind::Sui, _ => Kind::Evm }
}

pub fn kind_of(chain: &str) -> Kind {
    named(chain).map_or(Kind::Evm, |c| kind(c.id))
}

pub fn chains() -> [LifiChain; 2] {
    [(SOL_ID, "sol", "Solana", "SOL"), (SUI_ID, "sui", "Sui", "SUI")].map(|(id, key, name, coin)| LifiChain { id, key: key.into(), name: name.into(), native_symbol: coin.into(), native_decimals: 9, rpc_urls: vec![] })
}

/// Solana or Sui by name, by LI.FI's key and number, or by the way BTB's answers name them.
pub fn named(chain: &str) -> Option<LifiChain> {
    let c = chain.trim();
    let [sol, sui] = chains();
    if crate::jup::is_solana(c) || c.eq_ignore_ascii_case("sol") || c == SOL_ID.to_string() {
        Some(sol)
    } else {
        (crate::sui::is_sui(c) || c == SUI_ID.to_string()).then_some(sui)
    }
}

pub async fn chain(http: &reqwest::Client, input: &str) -> Option<LifiChain> {
    match named(input) { Some(c) => Some(c), None => crate::builders::resolve_lifi_chain(http, input).await }
}

/// Every network a bridge can use, for lists: Solana and Sui after the two most used EVM ones.
pub async fn all(http: &reqwest::Client) -> Vec<LifiChain> {
    let mut l = crate::builders::lifi_chains(http).await;
    let at = l.len().min(2);
    l.splice(at..at, chains());
    l
}

/// A network as the Bridge page names it: `solana`, `sui`, or its number.
pub fn page_id(id: i64) -> String {
    match kind(id) { Kind::Sol => "solana".into(), Kind::Sui => "sui".into(), Kind::Evm => id.to_string() }
}

/// A network's number as BTB's answers give it.
pub fn our_id(id: i64) -> Value {
    match kind(id) { Kind::Sol => json!("solana"), Kind::Sui => json!(crate::sui::CHAIN_ID), Kind::Evm => json!(id) }
}

/// A chain argument as LI.FI's number.
pub fn lifi_id(chain: &str) -> Option<i64> {
    named(chain).map(|c| c.id).or_else(|| crate::lite::token_chain_id(chain))
}

/// The hash of a source transaction: 0x and 64 digits, a Solana signature or a Sui digest.
pub fn is_tx(hash: &str) -> bool {
    match hash.strip_prefix("0x") {
        Some(h) => h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()),
        None => hash.len() <= 90 && bs58::decode(hash).into_vec().is_ok_and(|b| b.len() == 64 || b.len() == 32),
    }
}

/// Letters of a base58 hash mean different things in capitals; those of a 0x hash do not.
pub fn same_tx(a: &str, b: &str) -> bool {
    if a.starts_with("0x") { a.eq_ignore_ascii_case(b) } else { a == b }
}

#[derive(Clone, Debug)]
pub struct Token {
    /// As LI.FI wants it.
    pub at: String,
    pub decimals: u32,
    pub native: bool,
}

pub async fn token(http: &reqwest::Client, k: Kind, name: &str) -> Result<Token, ToolError> {
    if k == Kind::Sui {
        let at = if name.trim().trim_start_matches('$').eq_ignore_ascii_case("usdc") { SUI_USDC.into() } else { crate::sui::tools::resolve(http, name).await? };
        let c = crate::sui::coin(http, &at).await.map_err(ToolError)?.ok_or_else(|| ToolError(format!("{at} is not a coin on Sui.")))?;
        return Ok(Token { native: at == crate::sui::SUI, at, decimals: c.decimals });
    }
    // The coins nearly every bridge uses need no search, which is sometimes too busy to answer.
    match name.trim().trim_start_matches('$').to_lowercase().as_str() {
        "sol" | "native" => return Ok(Token { at: SYSTEM_PROGRAM.into(), decimals: 9, native: true }),
        "usdc" => return Ok(Token { at: "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into(), decimals: 6, native: false }),
        "usdt" => return Ok(Token { at: "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB".into(), decimals: 6, native: false }),
        _ => {}
    }
    let t = crate::jup::token(http, name).await?;
    let mint = t["id"].as_str().unwrap_or("");
    if mint == SOL_MINT {
        return Ok(Token { at: SYSTEM_PROGRAM.into(), decimals: 9, native: true });
    }
    let decimals = t["decimals"].as_u64().ok_or_else(|| ToolError(format!("The decimals of {name} on Solana could not be read.")))? as u32;
    Ok(Token { at: mint.into(), decimals, native: false })
}

/// The wallet's balance in the smallest unit, and on Solana the token account that holds most of it.
pub async fn held(http: &reqwest::Client, k: Kind, wallet: &str, t: &Token) -> Result<(u128, Option<String>), String> {
    if k == Kind::Sui {
        return crate::sui::purse_total(http, wallet, &t.at).await.map(|x| (x as u128, None));
    }
    if t.native {
        let r = rpc(http, "getBalance", json!([wallet, { "commitment": "confirmed" }])).await?;
        return r["value"].as_u64().map(|x| (x as u128, None)).ok_or_else(|| "The SOL balance could not be read.".into());
    }
    let r = rpc(http, "getTokenAccountsByOwner", json!([wallet, { "mint": t.at }, { "encoding": "jsonParsed", "commitment": "confirmed" }])).await?;
    let mut l: Vec<(u128, String)> = r["value"].as_array().ok_or("The token balance could not be read.")?.iter().filter_map(|a| Some((a["account"]["data"]["parsed"]["info"]["tokenAmount"]["amount"].as_str()?.parse().ok()?, a["pubkey"].as_str()?.to_string()))).collect();
    l.sort_by_key(|x| std::cmp::Reverse(x.0));
    Ok((l.iter().map(|x| x.0).sum(), l.into_iter().next().map(|x| x.1)))
}

/// Where the money arrives.
#[derive(Clone, Debug, Default)]
pub struct Receiver {
    pub to: String,
    pub warnings: Vec<String>,
    /// Another address than the wallet that signs.
    pub other: bool,
}

/// Who receives: the `recipient` argument, or the signing wallet when it can own things there. None when the other network
/// has another kind of address and none was given: then there is a price, and nothing to sign.
pub async fn receiver(http: &reqwest::Client, a: &Map<String, Value>, wallet: &str, from: Kind, to: &LifiChain) -> Result<Option<Receiver>, ToolError> {
    let k = kind(to.id);
    let Some(r) = opt_str(a, "recipient")?.map(|r| r.trim().to_string()).filter(|r| !r.is_empty()) else {
        return Ok((k == from).then(|| Receiver { to: wallet.into(), ..Default::default() }));
    };
    if !k.owns(&r) {
        return Err(bad(&format!("recipient must be {} address, because the money arrives on {}", match k { Kind::Evm => "a 0x", Kind::Sol => "a Solana", Kind::Sui => "a Sui (0x and 64 digits)" }, to.name)));
    }
    if r.eq_ignore_ascii_case(wallet) {
        return Ok(Some(Receiver { to: wallet.into(), ..Default::default() }));
    }
    if r.trim_start_matches("0x").bytes().all(|c| c == b'0') || r.eq_ignore_ascii_case(Kind::Evm.nobody()) {
        return Err(ToolError("That is a burn address: anything sent there is gone for good. BTB does not build that.".into()));
    }
    let ask = Map::from_iter([("address".to_string(), json!(r))]);
    let (screen, what) = futures::join!(crate::screen::address_screen(&ask, http), what_is(http, to, &r));
    if let Ok(s) = &screen && (s["sanctioned"] == true || s["knownScam"] == true) {
        return Err(ToolError(format!("Refused: {r} is on a list of {} addresses. BTB does not build a transfer to it.", if s["sanctioned"] == true { "sanctioned" } else { "known scam" })));
    }
    let mut warnings = vec![format!("The money goes to {r} on {}. It cannot be called back: check every character of that address.", to.name)];
    match what? {
        Some(true) => warnings.push("The recipient is a contract, not a plain wallet. Many contracts cannot give tokens back: use it only if its owner told you to.".into()),
        Some(false) => {}
        None => warnings.push(format!("What is at the recipient on {} could not be checked right now.", to.name)),
    }
    if screen.is_err() {
        warnings.push("The recipient could not be checked against the sanctions and scam lists right now.".into());
    }
    Ok(Some(Receiver { to: r, warnings, other: true }))
}

/// Whether a contract is at the address (None: not known now). On Solana and Sui a token, a program or an object there is
/// a copied wrong address, and an error.
async fn what_is(http: &reqwest::Client, to: &LifiChain, address: &str) -> Result<Option<bool>, ToolError> {
    let wrong = |what: &str| Err(ToolError(format!("{address} is {what} on {}, not a wallet: money sent there is lost. Give the wallet's own address.", to.name)));
    match kind(to.id) {
        Kind::Evm => Ok(crate::builders::bridge_code(http, to, address).await.map(|c| crate::send::is_contract(&c))),
        Kind::Sol => Ok(match rpc(http, "getAccountInfo", json!([address, { "encoding": "base64", "dataSlice": { "offset": 0, "length": 0 } }])).await {
            Ok(r) if r["value"].is_null() || r["value"]["owner"] == SYSTEM_PROGRAM => Some(false),
            Ok(_) => return wrong("a token or a program"),
            Err(_) => None,
        }),
        Kind::Sui => Ok(match crate::sui::objects(http, &[address.to_string()]).await {
            Ok(l) if l.is_empty() => Some(false),
            Ok(_) => return wrong("an object"),
            Err(_) => None,
        }),
    }
}

/// The wallet must be the one that pays and the only one still to sign. Solana: signatures first, then the message.
fn solana_signer(tx: &[u8], wallet: &str) -> Result<(), String> {
    let short = |at: usize| tx.get(at).copied().filter(|n| *n < 128).map(usize::from);
    let read = || {
        let n = short(0)?;
        let m = 1 + 64 * n;
        let m = if tx.get(m)? & 128 != 0 { m + 1 } else { m };
        // Three counts, the number of keys, then the keys; the first one pays.
        let need = *tx.get(m)? as usize;
        short(m + 3)?;
        Some((n, need, tx.get(m + 4..m + 36)?))
    };
    let (n, need, first) = read().ok_or("the bridge gave a transaction that cannot be read")?;
    if bs58::encode(first).into_string() != wallet {
        return Err("the bridge made it for another wallet".into());
    }
    if n == 0 || n != need || (1..n).any(|i| tx[1 + 64 * i..1 + 64 * (i + 1)].iter().all(|b| *b == 0)) {
        return Err("it needs a signature the wallet cannot give".into());
    }
    Ok(())
}

/// Sui: the wallet stands in the bytes as the sender and as the owner of the coins that pay the fee, near the end.
fn sui_signer(tx: &[u8], wallet: &str) -> Result<u64, String> {
    let w = crate::sui::bcs::addr(wallet).ok_or("not a Sui wallet")?;
    if tx.windows(32).filter(|x| *x == w).count() < 2 {
        return Err("the bridge made it for another wallet".into());
    }
    // Owner, price, budget, then a zero for "no end date".
    let tail = tx.len().checked_sub(49).filter(|at| tx[*at..at + 32] == w[..] && tx.last() == Some(&0));
    Ok(tail.map_or(0, |at| u64::from_le_bytes(tx[at + 40..at + 48].try_into().unwrap_or_default())))
}

/// What the dry run moved out of the wallet against what was asked: `(coin, change)` in whole coins.
fn over(moved: &[(String, f64)], token: &str, amount: f64, coin: &str, most_coin: f64) -> Result<(), String> {
    let of = |k: &str| -moved.iter().filter(|m| m.0 == k).map(|m| m.1).sum::<f64>();
    let room = |x: f64| x * (1.0 + 1e-9) + 1e-9;
    if of(token) <= 0.0 {
        return Err("the dry run does not take the token out of the wallet".into());
    }
    let allowed = |k: &str| if k == token { amount } else { 0.0 } + if k == coin { most_coin } else { 0.0 };
    match moved.iter().find(|m| of(&m.0) > room(allowed(&m.0))) {
        Some(m) => Err(format!("the dry run takes more out of the wallet than asked ({} of {})", crate::outcome::short(of(&m.0)), m.0)),
        None => Ok(()),
    }
}

/// A bridge that starts on Solana or Sui.
pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>, from: LifiChain, to: LifiChain) -> Result<Value, ToolError> {
    let (http, k) = (ctx.http, kind(from.id));
    let need = |n: &str| opt_str(a, n)?.ok_or_else(|| bad(&format!("{n} is required")));
    let (tin, tout, amount_in, wallet) = (need("tokenIn")?, need("tokenOut")?, need("amount")?, need("wallet")?.trim().to_string());
    if !k.owns(&wallet) {
        return Err(bad(&format!("wallet must be a {} address: it signs on {}", from.name, from.name)));
    }
    let wallet = if k == Kind::Sui { wallet.to_lowercase() } else { wallet };
    let (get, coin, out) = futures::join!(receiver(http, a, &wallet, k, &to), token(http, k, &tin), crate::builders::bridge_token(ctx, &to, &tout));
    let get = get?;
    let coin = coin.map_err(|e| ToolError(format!("tokenIn on {}: {}", from.name, e.0)))?;
    let (token_out, _) = out.map_err(|e| ToolError(format!("tokenOut on {}: {}", to.name, e.0)))?;
    let slippage = crate::builders::bridge_slippage(a);
    let have = held(http, k, &wallet, &coin).await;
    let raw = if amount_in == "max" {
        if coin.native {
            return Err(ToolError("\"max\" is for tokens: the native coin also pays the network fee, so give an amount.".into()));
        }
        match &have {
            Ok((0, _)) => return Err(ToolError("The wallet holds none of tokenIn on this chain.".into())),
            Ok((b, _)) => *b,
            Err(_) => return Err(ToolError(format!("Could not read the wallet's balance on {}; pass an explicit amount.", from.name))),
        }
    } else if crate::builders::is_decimal(&amount_in) {
        crate::builders::parse_units(&amount_in, coin.decimals)?
    } else {
        return Err(ToolError("amount must be a plain number of whole units, or \"max\".".into()));
    };
    let human = crate::builders::units(raw, coin.decimals);
    let bal_in = have.as_ref().ok().map(|h| h.0);
    let enough = bal_in.is_none_or(|b| b >= raw);
    let payee = get.as_ref().map_or(kind(to.id).nobody(), |r| &r.to);
    let ask = crate::builders::BridgeAsk { from: &from, to: &to, token_in: &coin.at, token_out: &token_out, raw, wallet: &wallet, payee, slippage };
    // LI.FI builds nothing for a Sui wallet without the coins: then only the price is asked.
    let q = if k == Kind::Sui && (!enough || get.is_none()) { crate::builders::bridge_price(http, &ask).await? } else { crate::builders::bridge_quote(http, &ask).await? };
    let mut t = crate::builders::bridge_told(&q, &ask, &human);
    if let Some(r) = &get { t.warnings.extend(r.warnings.clone()); }
    let bal_out = match &get { Some(r) => crate::builders::bridge_held(http, &to, &token_out, &r.to).await, None => None };
    let mut r = json!({
        "chainId": our_id(from.id), "toChainId": our_id(to.id), "wallet": wallet, "recipient": get.as_ref().map(|r| &r.to), "quote": t.quote,
        "balanceOk": enough, "balanceIn": bal_in.map(|b| crate::builders::units(b, coin.decimals)), "balanceOut": bal_out.map(|b| crate::builders::units(b, t.out_decimals)),
        "simulation": Value::Null, "warnings": t.warnings,
        "notes": [
            format!("The wallet signs one transaction on {}. The tokens then arrive at the recipient on {}.", from.name, to.name),
            "sign_status follows the delivery too (or bridge_status with the source transaction's hash). The sign page builds it fresh right before the signature.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    // The least the person agreed to, when the sign page asks again.
    let least = |x: &str| x.replace(',', "").parse::<f64>().ok();
    if let (Some(was), Some(is)) = (opt_str(a, "minReceived")?.and_then(|x| least(&x)), least(&t.min)) && is < was * 0.999 {
        r["quote"]["minReceived"] = json!(t.min);
        r["changed"] = json!(format!("The price moved: you now get at least {is} {}, not {was}.", t.sym_out));
    }
    let title = format!("Send {human} {} on {} to {} as {}", t.sym_in, from.name, to.name, t.sym_out);
    let preview = |r: &Value| {
        let mut p = crate::preview::build(r, &title);
        p["chain"] = json!(from.name);
        p["chainId"] = r["chainId"].clone();
        p["scope"] = json!(format!("This signs one transaction for exactly {human} {}, once. There are no approvals on {}.", t.sym_in, from.name));
        p
    };
    let held_back = if get.is_none() { Some(no_recipient(&to)) } else { (!enough).then(|| format!("The wallet holds less than {human} {}.", t.sym_in)) };
    if let Some(why) = held_back {
        r["simulation"] = json!({ "status": "skipped", "reason": why });
        r["preview"] = preview(&r);
        r["signLinkWithheld"] = json!(why);
        return Ok(r);
    }
    let data = q["transactionRequest"]["data"].as_str().unwrap_or("").to_string();
    let tx = STANDARD.decode(&data).map_err(|_| ToolError("The bridge gave a transaction that cannot be read.".into()))?;
    let amount = human.parse::<f64>().unwrap_or(0.0);
    let mut args = a.clone();
    for (n, v) in [("amount", json!(human)), ("wallet", json!(wallet)), ("fromChain", json!(from.key)), ("minReceived", json!(t.min))] { args.insert(n.into(), v); }
    let unsafe_ = |mut r: Value, why: String| {
        r["simulation"] = json!({ "status": "reverted", "reason": why });
        r["preview"] = preview(&r);
        r["signLinkWithheld"] = json!(format!("No sign link was made: {why}. Try again, or another amount."));
        r
    };
    let mut r = if k == Kind::Sol {
        if let Err(e) = solana_signer(&tx, &wallet) { return Ok(unsafe_(r, e)); }
        let account = have.ok().and_then(|h| h.1);
        // SOL kept in wrapped form may come back as plain SOL on the way: both are watched, and counted as one.
        let account = if coin.native { Some(crate::solana::ata(&wallet, SOL_MINT, crate::solana::TOKEN_PROGRAM)) } else { account };
        let mint = if coin.native { SOL_MINT } else { &coin.at };
        let watch: Vec<crate::soltx::Watch> = account.into_iter().map(|account| crate::soltx::Watch { mint: mint.into(), symbol: t.sym_in.clone(), account, unit: 10f64.powi(coin.decimals as i32) }).collect();
        let mut sim = crate::soltx::dry_run(http, &data, &wallet, &watch).await;
        if sim["status"] == "passed" {
            match sim["changes"].as_array() {
                Some(l) => {
                    let moved: Vec<(String, f64)> = l.iter().filter_map(|c| Some((c["address"].as_str()?.to_string(), c["amount"].as_f64()?))).collect();
                    if let Err(e) = over(&moved, mint, amount, SOL_MINT, MOST_SOL) { return Ok(unsafe_(r, e)); }
                }
                None => sim = json!({ "status": "not_run", "reason": "The balances could not be read." }),
            }
        }
        r["simulation"] = sim;
        r["transaction"] = json!({ "encoding": "base64", "format": "v0", "signer": wallet, "data": data, "expires": "About a minute after it was built: sign right away, or build again. Sign it exactly as it is: another key has signed it already." });
        r["preview"] = preview(&r);
        crate::soltx::finish(r, &title, &wallet, vec![(title.clone(), Value::Object(args))], "build_bridge")
    } else {
        let budget = match sui_signer(&tx, &wallet) { Ok(b) => b, Err(e) => return Ok(unsafe_(r, e)) };
        let sim = crate::sui::simulate(http, &tx, true).await.map_err(|e| ToolError(format!("The dry run could not be made right now: {e}")))?;
        if sim.ok {
            let mine: Vec<(String, i128)> = sim.changes.iter().filter(|c| c.0 == wallet).map(|c| (c.1.clone(), c.2)).collect();
            let kinds: Vec<String> = mine.iter().map(|m| m.0.clone()).collect();
            let known = crate::sui::coins(http, &kinds).await;
            let moved: Vec<(String, f64)> = mine.iter().map(|(c, x)| (c.clone(), *x as f64 / 10f64.powi(known.get(c).map_or(0, |c| c.decimals as i32)))).collect();
            if let Err(e) = over(&moved, &coin.at, amount, crate::sui::SUI, MOST_SUI) { return Ok(unsafe_(r, e)); }
        }
        let shown = preview(&r);
        let mut r = crate::sui::link::answer(r, crate::sui::Built { tx, sim, budget }, &title, &wallet, "build_bridge", &args);
        // The general preview knows no other network: the bridge's own says both sides.
        for n in ["changes", "scope", "chain", "chainId"] { r["preview"][n] = shown[n].clone(); }
        r
    };
    follow(&mut r, get.as_ref());
    Ok(r)
}

pub fn no_recipient(to: &LifiChain) -> String {
    format!("Give recipient, the {} address that receives it: your wallet here cannot own anything on {}.", kind(to.id).name(), to.name)
}

/// Tells the link where the money goes, so the sign page and sign_status say it and follow the delivery.
pub fn follow(r: &mut Value, get: Option<&Receiver>) {
    let Some(url) = r["signLink"].as_str().map(String::from) else { return };
    let q = &r["quote"];
    let word = |v: &Value| v.as_str().unwrap_or("").to_string();
    let send = word(&q["send"]);
    let (pay, from) = send.split_once(" on ").unwrap_or((&send, ""));
    let say = match (crate::signlink::say_amount(pay), crate::signlink::say_amount(&word(&q["receive"]))) {
        (Some(p), Some(g)) => format!("Move {p} from {from} to {}, arriving as about {g}.", word(&q["onChain"])),
        _ => format!("Move a token from {from} to {}.", word(&q["onChain"])),
    };
    let all = r["warnings"].clone();
    // The address is on the page in full; the warning says why to look at it.
    let warn = match get { Some(g) if g.other => json!("The money goes to another address and cannot be called back. Check that it is yours."), _ => all[0].clone() };
    let info = crate::builders::bridge_info(r);
    let on = word(&q["onChain"]);
    crate::signlink::change(&url, |p| {
        p["bridge"] = info;
        p["summary"] = json!(say);
        p["warning"] = warn.clone();
        p["warnings"] = all;
        if let Some(g) = get.filter(|g| g.other) { p["sendTo"] = json!(format!("{} on {on}", g.to)); }
    });
    r["summary"] = json!(say);
    r["warning"] = warn;
}

/// The coins LI.FI moves on Sui, for the page's list. Read again every hour.
pub async fn sui_coins(http: &reqwest::Client) -> Vec<Value> {
    static KEPT: std::sync::Mutex<Option<(Instant, Vec<Value>)>> = std::sync::Mutex::new(None);
    let last = KEPT.lock().unwrap().clone();
    if let Some((at, l)) = &last && at.elapsed() < Duration::from_secs(3600) {
        return l.clone();
    }
    let read = async { http.get("https://li.quest/v1/tokens?chains=SUI").timeout(Duration::from_secs(12)).send().await.ok()?.json::<Value>().await.ok() }.await.unwrap_or(Value::Null);
    let l: Vec<Value> = read["tokens"][SUI_ID.to_string()].as_array().into_iter().flatten().filter_map(|t| {
        let at = crate::sui::coin_type(t["address"].as_str()?)?;
        let clean = |s: &str, n: usize| s.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(n).collect::<String>();
        Some(json!({ "symbol": clean(t["symbol"].as_str()?, 16), "name": clean(t["name"].as_str().unwrap_or(""), 40), "logo": crate::sui::logo(&at), "address": at, "priceUsd": t["priceUSD"].as_str().and_then(|p| p.parse::<f64>().ok()) }))
    }).collect();
    if l.is_empty() {
        return last.map(|x| x.1).unwrap_or_default();
    }
    *KEPT.lock().unwrap() = Some((Instant::now(), l.clone()));
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "H8sMJSCQxfKiFTCfDR3DUMLPwcRbM61LGFJ8N4dK3WjS";
    const U: &str = "0x27b31a22fcc6811ca0a5d0066ed9d043642fe79d8e262a297217e574d46d9c30";
    const E: &str = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";

    #[test]
    fn names_numbers_and_addresses() {
        for x in ["solana", "Solana", "SOL", "1151111081099710"] { assert_eq!(kind_of(x), Kind::Sol, "{x}"); }
        for x in ["sui", "SUI", "-2", "9270000000000000"] { assert_eq!(kind_of(x), Kind::Sui, "{x}"); }
        for x in ["base", "8453", "", "sonic"] { assert_eq!(kind_of(x), Kind::Evm, "{x}"); }
        for (k, own) in [(Kind::Evm, E), (Kind::Sol, S), (Kind::Sui, U)] {
            assert!(k.owns(own) && k.owns(k.nobody()));
            for other in [E, S, U].iter().filter(|o| **o != own) { assert!(!k.owns(other), "{k:?} {other}"); }
        }
        assert_eq!((our_id(SOL_ID), our_id(SUI_ID), our_id(10)), (json!("solana"), json!(-2), json!(10)));
        assert_eq!((lifi_id("solana"), lifi_id("-2"), lifi_id("base")), (Some(SOL_ID), Some(SUI_ID), Some(8453)));
    }

    #[test]
    fn transaction_hashes_of_every_network() {
        let (sig, digest) = (bs58::encode([7u8; 64]).into_string(), bs58::encode([7u8; 32]).into_string());
        assert!(is_tx(&sig) && is_tx(&digest) && is_tx(&format!("0x{}", "aB".repeat(32))));
        assert!(!is_tx("0x12") && !is_tx("hello") && !is_tx("") && !is_tx(&format!("{sig}&x=1")));
        // Capitals matter in base58 and not in 0x.
        assert!(same_tx("0xAB", "0xab") && !same_tx("Ab", "ab") && same_tx("Ab", "Ab"));
    }

    fn sol_tx(first: &str, second: u8) -> Vec<u8> {
        let mut t = vec![2u8];
        t.extend([0; 64]);
        t.extend([second; 64]);
        t.extend([128, 2, 0, 1, 3]);
        t.extend(crate::solana::key(first));
        t.extend([5; 64]);
        t
    }

    #[test]
    fn a_solana_transaction_is_for_this_wallet_and_ready() {
        assert!(solana_signer(&sol_tx(S, 9), S).is_ok());
        assert!(solana_signer(&sol_tx(S, 0), S).unwrap_err().contains("signature"));
        assert!(solana_signer(&sol_tx(Kind::Sol.nobody(), 9), S).unwrap_err().contains("another wallet"));
        assert!(solana_signer(&[], S).is_err() && solana_signer(&[2, 0, 0], S).is_err());
    }

    #[test]
    fn a_sui_transaction_is_for_this_wallet() {
        let w = crate::sui::bcs::addr(U).unwrap();
        let mut t = vec![0u8; 20];
        t.extend(w);
        t.extend([1; 40]);
        t.extend(w);
        t.extend(100u64.to_le_bytes());
        t.extend(200_000u64.to_le_bytes());
        t.push(0);
        assert_eq!(sui_signer(&t, U), Ok(200_000));
        assert!(sui_signer(&t, Kind::Sui.nobody()).is_err() && sui_signer(&[], U).is_err());
    }

    #[test]
    fn nothing_more_than_asked_leaves_the_wallet() {
        let m = |l: &[(&str, f64)]| l.iter().map(|x| (x.0.to_string(), x.1)).collect::<Vec<_>>();
        assert!(over(&m(&[("USDC", -5.0), ("SOL", -0.002)]), "USDC", 5.0, "SOL", MOST_SOL).is_ok());
        assert!(over(&m(&[("SOL", -1.004)]), "SOL", 1.0, "SOL", MOST_SOL).is_ok());
        // Wrapped SOL that is unwrapped on the way (16 here) is no gain and no loss.
        assert!(over(&m(&[("SOL", 15.948), ("SOL", -16.0)]), "SOL", 0.05, "SOL", MOST_SOL).is_ok());
        for bad in [m(&[("USDC", -5.1)]), m(&[("USDC", -5.0), ("SOL", -0.2)]), m(&[("USDC", -5.0), ("JUP", -1.0)]), m(&[("SOL", -0.001)]), m(&[])] {
            assert!(over(&bad, "USDC", 5.0, "SOL", MOST_SOL).is_err(), "{bad:?}");
        }
        assert!(over(&m(&[("SOL", -1.5)]), "SOL", 1.0, "SOL", MOST_SOL).is_err());
    }

    #[tokio::test]
    async fn the_usual_coins_need_no_search() {
        // A client that reaches nothing: Jupiter's search was busy and "USDC" was not found.
        let http = reqwest::Client::builder().proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap()).build().unwrap();
        for (name, native, decimals) in [("SOL", true, 9), ("USDC", false, 6), ("$usdt", false, 6)] {
            let t = token(&http, Kind::Sol, name).await.ok().unwrap();
            assert!(t.native == native && t.decimals == decimals && crate::solana::is_address(&t.at), "{name}");
        }
    }

    #[tokio::test]
    async fn the_other_network_needs_its_own_address() {
        let http = reqwest::Client::new();
        let [sol, sui] = chains();
        let with = |r: &str| Map::from_iter([("recipient".to_string(), json!(r))]);
        // No address given: a price, nobody to pay. The same kind of network: the wallet itself.
        assert!(receiver(&http, &Map::new(), E, Kind::Evm, &sol).await.is_ok_and(|r| r.is_none()));
        let same = receiver(&http, &Map::new(), S, Kind::Sol, &sol).await.ok().flatten().unwrap();
        assert!(same.to == S && !same.other && same.warnings.is_empty());
        // An address of the wrong network is never used.
        for (to, r) in [(&sol, E), (&sol, U), (&sui, E), (&sui, S)] {
            assert!(receiver(&http, &with(r), E, Kind::Evm, to).await.err().unwrap().0.contains("recipient must be"), "{r}");
        }
        assert!(receiver(&http, &with(&format!("0x{}", "0".repeat(64))), E, Kind::Evm, &sui).await.err().unwrap().0.contains("burn"));
    }
}
