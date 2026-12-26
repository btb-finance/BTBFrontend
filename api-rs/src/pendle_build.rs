//! `build_pendle`: buy a Pendle PT (a fixed rate), sell it before maturity, or redeem it after. The calls to Pendle's router
//! are encoded here, never taken from an API: the receiver is always the signing wallet, the approval is exact and the
//! least to receive is always in the call. Prices come from Pendle's own read contract on each chain.
//!
//! Pendle takes and pays only the few tokens of a market (its SY). Any other token is swapped first or afterwards as a BTB
//! swap; only that swap carries the BTB fee, the PT trade itself pays Pendle's fee and nothing to BTB. A build on its own is
//! a bundle with this one action, so the sign page prices it again right before the signature.

use crate::builders::{pad_u, units, Call};
use crate::outcome::{say, COIN};
use crate::swap::BTB_SWAP_FEE_BPS;
use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};

/// Pendle's router, the same address on every chain (deployments/{chainId}-core.json in pendle-core-v2-public).
pub const ROUTER: &str = "0x888888888889758F76e7103c6CbF23ABbF58F946";

/// (chain, RouterStatic, market factories, yield contract factories), from the same files, read on 2026-12-25.
type Deployed = (i64, &'static str, &'static [&'static str], &'static [&'static str]);
const DEPLOYED: &[Deployed] = &[
    (1, "0x263833d47eA3fA4a30f269323aba6a107f9eB14C",
        &["0x27b1dAcd74688aF24a64BD3C9C1B143118740784", "0x1A6fCc85557BC4fB7B534ed835a03EF056552D52", "0x3d75Bd20C983edb5fD218A1b7e0024F1056c7A2F", "0x6fcf753f2C67b83f7B09746Bbc4FA0047b35D050", "0x6d247b1c044fA1E22e6B04fA9F71Baf99EB29A9f"],
        &["0x70ee0A6DB4F5a2Dc4d9c0b57bE97B9987e75BAFD", "0xdF3601014686674e53d1Fa52F7602525483F9122", "0x273b4bFA3Bb30fe8F32c467b5f0046834557F072", "0x35A338522a435D46f77Be32C70E215B813D0e3aC", "0x3E6EBa46AbC5ab18ED95F6667d8B2fd4020E4637"]),
    (10, "0x704478Dd72FD7F9B83d1F1e0fc18C14B54F034d0",
        &["0x17F100fB4bE2707675c6439468d38249DD993d58", "0x4A2B38b9cBd83c86F261a4d64c243795D4d44aBC", "0x73Be47237F12F36203823BAc9A4d80dC798B7015", "0x02Adf72d5D06a9C92136562Eb237C07696833a84", "0x95a937f7064C75C6Bc257160088C0a9D58cca333"],
        &["0xf5a7De2D276dbda3EEf1b62A9E718EFf4d29dDC8", "0xfa6B22FC4c3Ad88B68c16b3061a16b1714F6Bd57", "0xf799E4c029d14f41Dc1918C9A4C67242F565710e", "0xCcA0977eA3809C8fB785737Eb9fAcD5B19626e81", "0x2bA5e078b1fF6f1AB02a3B4462F3Be6E950E60e8"]),
    (56, "0x2700ADB035F82a11899ce1D3f1BF8451c296eABb",
        &["0x2bEa6BfD8fbFF45aA2a893EB3B6d85D10EFcC70E", "0xC40fEbF5A33b8C92B187d9be0fD3fe0ac2E4B07c", "0x7D20e644D2A9e149e5be9bE9aD2aB243a7835d37", "0x7C7f73f7a320364DBB3C9aAa9bCcd402040EE0f9", "0x80cE46449DF1c977f6ba60495125ce282F83DdFB"],
        &["0xa2530b4cfBF271e2B409A05C2CE520e4cB5fCc88", "0x40Ae6da2d92aa3DCb7f8d7a7209FD12BDfcb7C85", "0xdb6380041441A94050199b4A46771D8d93553509", "0xE006760020384A20774Dea977C313EF5F51FE17D", "0xd8c12d46dde7a04F782d417FAE78516448CB2c5b"]),
    (143, "0x6813d43782395A1F2AAb42f39aeEDE03ac655e09", &["0xA3cb62a49b66eB2536cf6F3C7AC82293784888A3"], &["0x4fe1B23ab695D99394Ab78c16A5bE358f31847F4"]),
    (146, "0x0013ACc071f732fd6BF8210AB46A3794a7D8945e",
        &["0xFeE31A6eC6eBefa0b5A594Bf5b1139e3c6fAA0fB", "0x0AB3ae25c42a2f3748a018556989355D568Fa6d6"], &["0x0582D93FD9c9d42f26bE5D86a5f75291F92102C2", "0x4ADf7B42CA2878BA8081b1742af3297e0DBa67Cc"]),
    (999, "0x6813d43782395A1F2AAb42f39aeEDE03ac655e09",
        &["0x44A2DdF5339FfdE8c23AF4099a64Def59b11b128", "0xB5CD902CbEF8461b8d6fa852f93784F090fd7BEb"], &["0x523eCB8501C14507bCa56d4752dA1991c6176758", "0x396797c8EBc52b734424001D2d8Eb32528FAE831"]),
    (8453, "0xB4205a645c7e920BD8504181B1D7f2c5C955C3e7",
        &["0x59968008a703dC13E6beaECed644bdCe4ee45d13", "0x81E80A50E56d10C501fF17B5Fe2F662bd9EA4590"], &["0x963ddBB35c1AE44e2a159E3b5fb5177E0B32660d", "0xdDBfA21ecf024971486684E4E1600998ADeabc88"]),
    (9745, "0x6813d43782395A1F2AAb42f39aeEDE03ac655e09",
        &["0x28dE02Ac3c3F5ef427e55c321F73fDc7F192e8E4", "0x84A240Fa784E7F03CB99BA3716065961c5d0D531"], &["0xED0dC8C074255c277BC704D6b096167D7a6E4311", "0xeAECF59C9Da00DACB73c4AAEbBBa22cf5e5bfD93"]),
    (42161, "0xAdB09F65bd90d19e3148D9ccb693F3161C6DB3E8",
        &["0xf5a7De2D276dbda3EEf1b62A9E718EFf4d29dDC8", "0x2FCb47B58350cD377f94d3821e7373Df60bD9Ced", "0xd9f5e9589016da862D2aBcE980A5A5B99A94f3E8", "0xd29e76c6F15ada0150D10A1D3f45aCCD2098283B", "0x49F2f7002669E0e4425Fa0203975625Ab4af3143"],
        &["0x28dE02Ac3c3F5ef427e55c321F73fDc7F192e8E4", "0xEb38531db128EcA928aea1B1CE9E5609B15ba146", "0xc7F8F9F1DdE1104664b6fC8F33E49b169C12F41E", "0xFF29e023910FB9bfc86729c1050AF193A45a0C0c", "0xBA814Bf6E27A6d6baE4a8aC65c8Bc3d8e9B0aaCF"]),
];

const YEAR: f64 = 31_536_000.0;
/// A PT moves far less than a token: 0.5% would be weeks of its yield.
const SLIPPAGE_BPS: u32 = 20;
/// Selling a loop's collateral or a big amount into a small pool: above this the answer warns.
const DEAR_PCT: f64 = 1.0;

const BUY: &str = "swapExactTokenForPt(address,address,uint256,(uint256,uint256,uint256,uint256,uint256),(address,uint256,address,address,(uint8,address,bytes,bool)),(address,uint256,((uint256,uint256,uint256,uint8,address,address,address,address,uint256,uint256,uint256,bytes),bytes,uint256)[],((uint256,uint256,uint256,uint8,address,address,address,address,uint256,uint256,uint256,bytes),bytes,uint256)[],bytes))";
const SELL: &str = "swapExactPtForToken(address,address,uint256,(address,uint256,address,address,(uint8,address,bytes,bool)),(address,uint256,((uint256,uint256,uint256,uint8,address,address,address,address,uint256,uint256,uint256,bytes),bytes,uint256)[],((uint256,uint256,uint256,uint8,address,address,address,address,uint256,uint256,uint256,bytes),bytes,uint256)[],bytes))";
const REDEEM: &str = "redeemPyToToken(address,address,uint256,(address,uint256,address,address,(uint8,address,bytes,bool)))";

// ---- encoding ----

fn pad(a: &str) -> String {
    let a = if a == COIN { "0" } else { a.trim_start_matches("0x") };
    format!("{:0>64}", a.to_lowercase())
}

/// TokenInput and TokenOutput have the same shape: the token, an amount, the token the SY takes or gives, no outside swap.
fn token_side(token: &str, amount: u128) -> String {
    [pad(token), pad_u(amount), pad(token), pad_u(0), pad_u(0xa0), pad_u(0), pad_u(0), pad_u(0x80), pad_u(0), pad_u(0)].concat()
}

/// LimitOrderData without orders.
fn no_orders() -> String {
    [pad_u(0), pad_u(0), pad_u(0xa0), pad_u(0xc0), pad_u(0xe0), pad_u(0), pad_u(0), pad_u(0)].concat()
}

/// The search for the amount starts at the quote, within the same bounds Pendle's own app uses.
fn buy_data(to: &str, market: &str, least: u128, quote: u128, token: &str, amount: u128) -> String {
    let guess = [quote / 2, quote + quote / 40, quote, 30, 1_000_000_000_000].map(pad_u).concat();
    format!("0x{}{}{}{}{guess}{}{}{}{}", crate::launchpads::selector(BUY), pad(to), pad(market), pad_u(least), pad_u(0x140), pad_u(0x280), token_side(token, amount), no_orders())
}

fn sell_data(to: &str, market: &str, pt: u128, token: &str, least: u128) -> String {
    format!("0x{}{}{}{}{}{}{}{}", crate::launchpads::selector(SELL), pad(to), pad(market), pad_u(pt), pad_u(0xa0), pad_u(0x1e0), token_side(token, least), no_orders())
}

fn redeem_data(to: &str, yt: &str, pt: u128, token: &str, least: u128) -> String {
    format!("0x{}{}{}{}{}{}", crate::launchpads::selector(REDEEM), pad(to), pad(yt), pad_u(pt), pad_u(0x80), token_side(token, least))
}

// ---- the market ----

#[derive(Clone, Debug)]
pub struct Token {
    pub address: String,
    pub symbol: String,
    pub dec: u32,
}

impl Token {
    fn key(&self, chain: i64) -> (i64, String) {
        if self.address == COIN { crate::outcome::coin_key(chain) } else { (chain, self.address.clone()) }
    }
    /// The name the swap tools take.
    fn swap_name(&self) -> String {
        if self.address == COIN { "ETH".into() } else { self.address.clone() }
    }
}

pub struct Market {
    pub chain: i64,
    /// None when only the PT was given and Pendle's list of live markets does not have it: enough to redeem.
    pub market: Option<String>,
    pub pt: Token,
    yt: String,
    pub expiry: i64,
    /// What one PT pays at maturity ("USDe").
    pub unit: String,
    /// Asset base units per SY base unit.
    sy_rate: f64,
    pub takes: Vec<Token>,
    pub gives: Vec<Token>,
    /// ln(1 + yearly rate) of the last trade.
    ln_rate: f64,
    /// In the list Pendle shows in its own app.
    listed: bool,
}

type Raw = Option<Vec<u8>>;
fn n(b: &Raw, i: usize) -> Option<u128> {
    let w = b.as_ref()?.get(i * 32..i * 32 + 32)?;
    w[..16].iter().all(|x| *x == 0).then(|| u128::from_be_bytes(w[16..].try_into().unwrap()))
}
fn address(b: &Raw, i: usize) -> Option<String> {
    let w = b.as_ref()?.get(i * 32..i * 32 + 32)?;
    Some(format!("0x{}", w[12..].iter().map(|x| format!("{x:02x}")).collect::<String>()))
}
fn text(b: &Raw) -> Option<String> {
    crate::swap::decode_string(&format!("0x{}", b.as_ref()?.iter().map(|x| format!("{x:02x}")).collect::<String>()))
}
fn list(b: &Raw) -> Vec<String> {
    (0..n(b, 1).unwrap_or(0).min(40) as usize).filter_map(|i| address(b, 2 + i)).collect()
}
fn ask(to: &str, sig: &str, args: &str) -> (String, Vec<u8>) {
    (to.to_string(), crate::launchpads::unhex(&format!("{}{args}", crate::launchpads::selector(sig))))
}

fn deployed(chain: i64) -> Result<&'static Deployed, ToolError> {
    DEPLOYED.iter().find(|d| d.0 == chain).ok_or_else(|| ToolError(format!("BTB does not build Pendle trades on {}. Chains: Ethereum, Base, Arbitrum, BNB Chain, Optimism, HyperEVM, Plasma, Monad and Sonic.", crate::tokens::chain_name(chain))))
}

fn chain_of(a: &Map<String, Value>) -> Result<i64, ToolError> {
    let c = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let id = crate::lite::rpc_chain_id(&c).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?;
    deployed(id).map(|d| d.0)
}

/// Letters and digits only, without the PT in front: "PT-sUSDe-25FEB2027" and "PT sUSDe" both start with "susde".
fn plain(s: &str) -> String {
    let s: String = s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    s.strip_prefix("pt").map(String::from).unwrap_or(s)
}

/// The market a person means: its address, its PT's address, or its name when only one live market fits.
async fn find(http: &reqwest::Client, chain: i64, q: &str) -> Result<(Option<String>, Option<String>, bool), ToolError> {
    let q = q.trim();
    let live: Vec<Value> = crate::pendle::markets(http).await.into_iter().filter(|m| m.0 == chain).map(|m| m.1).collect();
    let pt = |m: &Value| m["pt"].as_str().and_then(|s| s.split_once('-')).map(|x| x.1.to_lowercase()).unwrap_or_default();
    let at = |m: &Value| m["address"].as_str().unwrap_or("").to_lowercase();
    if crate::builders::is_addr(q) {
        let q = q.to_lowercase();
        return Ok(match live.iter().find(|m| at(m) == q || pt(m) == q) {
            Some(m) => (Some(at(m)), Some(pt(m)), true),
            None => (Some(q), None, false),
        });
    }
    let day = |m: &Value| m["expiry"].as_str().unwrap_or("").get(..10).unwrap_or("").to_string();
    let want = plain(q);
    let full = |m: &Value| {
        let d = chrono::NaiveDate::parse_from_str(&day(m), "%Y-%m-%d").map(|d| d.format("%-d%b%Y").to_string()).unwrap_or_default();
        [plain(&format!("{}{d}", m["name"].as_str().unwrap_or(""))), plain(&format!("{}{}", m["name"].as_str().unwrap_or(""), day(m)))]
    };
    let mut hits: Vec<&Value> = live.iter().filter(|m| full(m).contains(&want)).collect();
    if hits.is_empty() { hits = live.iter().filter(|m| plain(m["name"].as_str().unwrap_or("")) == want).collect(); }
    match hits[..] {
        [m] => Ok((Some(at(m)), Some(pt(m)), true)),
        [] => Err(ToolError(format!("Pendle has no live market \"{q}\" on {}. pendle_markets lists them; for a matured PT give its address.", crate::tokens::chain_name(chain)))),
        _ => Err(ToolError(format!("Pendle has {} live markets for \"{q}\" on {}. Give the address of one: {}.", hits.len(), crate::tokens::chain_name(chain), hits.iter().map(|m| format!("{} until {} ({})", m["name"].as_str().unwrap_or("?"), day(m), at(m))).collect::<Vec<_>>().join(", ")))),
    }
}

pub async fn open(http: &reqwest::Client, chain: i64, q: &str) -> Result<Market, ToolError> {
    let (_, _, factories, makers) = deployed(chain)?;
    let (at, _, listed) = find(http, chain, q).await?;
    let at = at.unwrap_or_default();
    let gone = || ToolError("Pendle's contracts could not be read right now. Try again in a moment.".into());
    // Whether it is Pendle's is asked of Pendle's factories, never of the contract itself.
    let mut calls: Vec<_> = factories.iter().map(|f| ask(f, "isValidMarket(address)", &pad(&at))).collect();
    calls.extend(makers.iter().map(|f| ask(f, "isPT(address)", &pad(&at))));
    calls.push(ask(&at, "readTokens()", ""));
    calls.push(ask(&at, "_storage()", ""));
    let r = crate::positions::mc(http, chain, &calls).await;
    let yes = |r: std::ops::Range<usize>, all: &[Raw]| r.into_iter().any(|i| n(&all[i], 0) == Some(1));
    if r.iter().all(Option::is_none) { return Err(gone()); }
    let (f, k) = (factories.len(), makers.len());
    let (market, pt) = if yes(0..f, &r) {
        (Some(at.clone()), address(&r[f + k], 1).ok_or_else(gone)?)
    } else if yes(f..f + k, &r) {
        (None, at.clone())
    } else {
        return Err(ToolError(format!("{q} is not a market or a PT made by Pendle on {}.", crate::tokens::chain_name(chain))));
    };
    let ln_rate = n(&r[f + k + 1], 2).unwrap_or(0) as f64 / 1e18;
    let r = crate::positions::mc(http, chain, &["YT()", "SY()", "expiry()", "symbol()", "decimals()"].map(|s| ask(&pt, s, ""))).await;
    let (Some(yt), Some(sy), Some(expiry), Some(symbol), Some(dec)) = (address(&r[0], 0), address(&r[1], 0), n(&r[2], 0), text(&r[3]), n(&r[4], 0)) else { return Err(gone()) };
    let r = crate::positions::mc(http, chain, &["getTokensIn()", "getTokensOut()", "assetInfo()", "exchangeRate()"].map(|s| ask(&sy, s, ""))).await;
    let (ins, outs) = (list(&r[0]), list(&r[1]));
    let (Some(asset), Some(rate)) = (address(&r[2], 1), n(&r[3], 0)) else { return Err(gone()) };
    let all: Vec<String> = ins.iter().chain(&outs).chain(std::iter::once(&asset)).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let r = crate::positions::mc(http, chain, &all.iter().flat_map(|t| [ask(t, "symbol()", ""), ask(t, "decimals()", "")]).collect::<Vec<_>>()).await;
    let token = |t: &String| {
        if t.trim_start_matches("0x").chars().all(|c| c == '0') { return Some(Token { address: COIN.into(), symbol: crate::swap::native_symbol(chain).into(), dec: 18 }); }
        let i = all.iter().position(|x| x == t)?;
        Some(Token { address: t.clone(), symbol: text(&r[2 * i])?, dec: n(&r[2 * i + 1], 0)? as u32 })
    };
    // Wrappers that only make the decimals 18: nobody holds them.
    let real = |l: &[String]| l.iter().filter_map(token).filter(|t| !t.symbol.contains("scaled18")).collect::<Vec<_>>();
    let unit = token(&asset).map(|t| t.symbol.trim_end_matches("-scaled18").trim_end_matches("scaled18").to_string()).unwrap_or_else(|| "of the asset".into());
    Ok(Market { chain, market, pt: Token { address: pt, symbol, dec: dec as u32 }, yt, expiry: expiry as i64, unit, sy_rate: rate as f64 / 1e18, takes: real(&ins), gives: real(&outs), ln_rate, listed })
}

impl Market {
    fn seconds_left(&self) -> f64 {
        (self.expiry - chrono::Utc::now().timestamp()) as f64
    }
    fn day(&self, how: &str) -> String {
        chrono::DateTime::from_timestamp(self.expiry, 0).map(|d| d.format(how).to_string()).unwrap_or_default()
    }
    fn whole(&self, raw: f64) -> f64 {
        raw / 10f64.powi(self.pt.dec as i32)
    }
    /// The yearly rate a growth until maturity comes to, in percent.
    fn yearly(&self, growth: f64) -> Option<f64> {
        yearly(growth, self.seconds_left())
    }
}

fn yearly(growth: f64, seconds: f64) -> Option<f64> {
    (growth > 0.0 && seconds > 3600.0).then(|| (growth.powf(YEAR / seconds) - 1.0) * 100.0).filter(|x| x.is_finite())
}

/// An amount where the third digit matters: 1,007.38, never 1,010.
pub fn exact(x: f64) -> String {
    if x.abs() < 1.0 { return say(x); }
    let (whole, cents) = ((x.abs() * 100.0).round() as u128 / 100, (x.abs() * 100.0).round() as u128 % 100);
    let digits = whole.to_string();
    let grouped: String = digits.chars().enumerate().flat_map(|(i, c)| (i > 0 && (digits.len() - i) % 3 == 0).then_some(',').into_iter().chain([c])).collect();
    if cents == 0 { grouped } else { format!("{grouped}.{cents:02}") }
}

fn r2(x: f64) -> Value {
    crate::pools::num((x * 100.0).round() / 100.0)
}
fn r3(x: f64) -> Value {
    crate::pools::num((x * 1000.0).round() / 1000.0)
}

// ---- prices ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Buy,
    Sell,
    Redeem,
}

fn action_of(a: &Map<String, Value>) -> Result<Do, ToolError> {
    match opt_str(a, "action")?.unwrap_or_else(|| "buy".into()).trim().to_lowercase().as_str() {
        "buy" => Ok(Do::Buy),
        "sell" => Ok(Do::Sell),
        "redeem" => Ok(Do::Redeem),
        x => Err(bad(format!("action must be buy, sell or redeem, not \"{x}\""))),
    }
}

/// What Pendle gives for an amount, all in base units.
#[derive(Clone, Debug)]
struct Trade {
    out: u128,
    sy: u128,
    fee: u128,
}

async fn trades(http: &reqwest::Client, m: &Market, what: Do, asks: &[(&Token, u128)]) -> Result<Vec<Option<Trade>>, ToolError> {
    let statics = deployed(m.chain)?.1;
    let market = m.market.as_deref().unwrap_or("");
    let calls: Vec<_> = asks.iter().map(|(t, x)| match what {
        Do::Buy => ask(statics, "swapExactTokenForPtStatic(address,address,uint256)", &[pad(market), pad(&t.address), pad_u(*x)].concat()),
        Do::Sell => ask(statics, "swapExactPtForTokenStatic(address,uint256,address)", &[pad(market), pad_u(*x), pad(&t.address)].concat()),
        Do::Redeem => ask(statics, "redeemPyToTokenStatic(address,uint256,address)", &[pad(&m.yt), pad_u(*x), pad(&t.address)].concat()),
    }).collect();
    Ok(crate::positions::mc(http, m.chain, &calls).await.iter().map(|b| Some(Trade { out: n(b, 0).filter(|x| *x > 0)?, sy: n(b, 1).unwrap_or(0), fee: n(b, 2).unwrap_or(0) })).collect())
}

/// The BTB swap before or after the PT trade.
#[derive(Clone, Debug)]
struct Swap {
    from: Token,
    to: Token,
    amount: u128,
    out: u128,
    least: u128,
    fee: bool,
}

async fn swap_quote(http: &reqwest::Client, chain: i64, from: &Token, to: &Token, amount: u128, bps: u32) -> Result<Swap, String> {
    let made = |out: u128, least: u128, fee: bool| Swap { from: from.clone(), to: to.clone(), amount, out, least, fee };
    let wrapped = crate::tokens::wrapped_native(chain).unwrap_or("").to_lowercase();
    if (from.address == COIN && to.address == wrapped) || (to.address == COIN && from.address == wrapped) { return Ok(made(amount, amount, false)); }
    let q = crate::swap::steady(String::new(), crate::swap::kyber_quote(http, chain, &from.swap_name(), &to.swap_name(), &amount.to_string(), to.dec, from.dec, Some(BTB_SWAP_FEE_BPS))).await?;
    let out: u128 = q.amount_out.parse().ok().filter(|x| *x > 0).ok_or("no amount")?;
    Ok(made(out, out / 10_000 * (10_000 - bps as u128), true))
}

/// A price that was refused or did not arrive is not "no route".
fn busy(e: &str) -> bool {
    ["429", "403", "451", " 5", "timed out", "error sending"].iter().any(|x| e.contains(x))
}

/// One way to do it: the token that goes into or comes out of Pendle, and the swap around it.
struct Way {
    leg: Token,
    swap: Option<Swap>,
    /// Base units given to Pendle.
    into: u128,
    trade: Trade,
}

fn accepted(l: &[Token]) -> String {
    l.iter().map(|t| t.symbol.clone()).collect::<Vec<_>>().join(", ")
}

/// The best way for this token: straight when Pendle handles it, else through each token Pendle does handle.
async fn best(http: &reqwest::Client, m: &Market, what: Do, other: &Token, raw: u128, bps: u32) -> Result<Way, ToolError> {
    let ours = if what == Do::Buy { &m.takes } else { &m.gives };
    let refused = std::sync::atomic::AtomicBool::new(false);
    let note = |r: Result<Swap, String>| r.map_err(|e| if busy(&e) { refused.store(true, std::sync::atomic::Ordering::Relaxed) }).ok();
    let none = |swapped: bool| ToolError(match (what, swapped) {
        (_, true) if refused.load(std::sync::atomic::Ordering::Relaxed) => "The swap prices are busy right now. Try again in a moment.".into(),
        (Do::Buy, true) => format!("There is no route from {} into this market. It takes {}.", other.symbol, accepted(ours)),
        (_, true) => format!("There is no route from this market into {}. It pays {}.", other.symbol, accepted(ours)),
        (Do::Redeem, _) => "Pendle's contracts give no redemption for this amount right now.".into(),
        _ => "Pendle's pool cannot take this amount: it is too large for the pool, or too small to trade.".into(),
    });
    if let Some(leg) = ours.iter().find(|t| t.address == other.address) {
        let trade = trades(http, m, what, &[(leg, raw)]).await?.remove(0).ok_or_else(|| none(false))?;
        return Ok(Way { leg: leg.clone(), swap: None, into: raw, trade });
    }
    if what == Do::Buy {
        let swaps: Vec<Swap> = futures::future::join_all(ours.iter().map(|t| swap_quote(http, m.chain, other, t, raw, bps.max(50)))).await.into_iter().filter_map(note).collect();
        let got = trades(http, m, what, &swaps.iter().map(|s| (&s.to, s.least)).collect::<Vec<_>>()).await?;
        return swaps.into_iter().zip(got).filter_map(|(s, t)| Some((s, t?))).max_by_key(|x| x.1.out).map(|(s, trade)| Way { leg: s.to.clone(), into: s.least, swap: Some(s), trade }).ok_or_else(|| none(true));
    }
    let got = trades(http, m, what, &ours.iter().map(|t| (t, raw)).collect::<Vec<_>>()).await?;
    let found = futures::future::join_all(ours.iter().zip(got).filter_map(|(t, g)| Some((t, g?))).map(|(t, g)| async move {
        let s = swap_quote(http, m.chain, t, other, less(g.out, bps), bps.max(50)).await;
        Some((t, g, s))
    })).await;
    let found: Vec<Option<Way>> = found.into_iter().flatten().map(|(t, g, s)| Some(Way { leg: t.clone(), swap: Some(note(s)?), into: raw, trade: g })).collect();
    found.into_iter().flatten().max_by_key(|w| w.swap.as_ref().map_or(0, |s| s.out)).ok_or_else(|| none(true))
}

fn less(x: u128, bps: u32) -> u128 {
    x / 10_000 * (10_000 - bps as u128) + x % 10_000 * (10_000 - bps as u128) / 10_000
}

fn slippage(a: &Map<String, Value>) -> Result<u32, ToolError> {
    Ok(opt_num(a, "slippageBps")?.unwrap_or(SLIPPAGE_BPS as f64).clamp(1.0, 3000.0) as u32)
}

/// The token a person pays with or wants, by the market's own tokens first: their symbols are not unique elsewhere.
async fn named(m: &Market, what: Do, q: &str, ctx: &Ctx<'_>) -> Result<Token, ToolError> {
    let ours = if what == Do::Buy { &m.takes } else { &m.gives };
    let q = q.trim();
    let coin = crate::builders::is_native_name(q) || q.eq_ignore_ascii_case(crate::swap::native_symbol(m.chain)) || q.eq_ignore_ascii_case(COIN);
    if let Some(t) = ours.iter().find(|t| t.address.eq_ignore_ascii_case(q) || t.symbol.eq_ignore_ascii_case(q) || coin && t.address == COIN) { return Ok(t.clone()); }
    if coin { return Ok(Token { address: COIN.into(), symbol: crate::swap::native_symbol(m.chain).into(), dec: 18 }); }
    let at = crate::swap::resolve_token(ctx.http, ctx.tokens, q, &m.chain.to_string()).await?.to_lowercase();
    if let Some(t) = ours.iter().find(|t| t.address == at) { return Ok(t.clone()); }
    if at == m.pt.address { return Err(bad("token is the PT itself: name the token to pay with or to receive")); }
    let (symbol, dec, _) = crate::swap::token_meta(ctx.http, ctx.tokens, m.chain, &at).await.map_err(ToolError)?;
    Ok(Token { address: at, symbol, dec })
}

/// Everything the arguments ask for, checked against the clock and Pendle's list.
struct Asked {
    what: Do,
    m: Market,
    other: Token,
    /// The amount as given: a number of whole units, or "max".
    amount: String,
    bps: u32,
}

async fn asked(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Asked, ToolError> {
    let chain = chain_of(a)?;
    let what = action_of(a)?;
    let q = opt_str(a, "market")?.or(opt_str(a, "pt")?).ok_or_else(|| bad("market is required: a market or PT address from pendle_markets, or a name such as \"sUSDe\""))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required: whole units of the token you pay with (buy) or of the PT (sell, redeem), or \"max\""))?.trim().to_lowercase();
    if amount != "max" && !crate::builders::is_decimal(&amount) { return Err(bad("amount must be a plain number or \"max\"")); }
    let m = open(ctx.http, chain, &q).await?;
    let left = m.seconds_left();
    match what {
        Do::Redeem if left > 0.0 => return Err(ToolError(format!("{} can be redeemed from {}. Before that it can be sold (action sell).", m.pt.symbol, m.day("%-d %B %Y")))),
        Do::Buy | Do::Sell if left <= 0.0 => return Err(ToolError(format!("{} matured on {}: it no longer trades. Use action redeem.", m.pt.symbol, m.day("%-d %B %Y")))),
        Do::Buy if left < 86_400.0 => return Err(ToolError(format!("{} matures within a day: the fees are more than what is left to earn.", m.pt.symbol))),
        Do::Buy if !m.listed => return Err(ToolError("This market is not in the list Pendle shows in its own app (anyone can make a market), or that list cannot be read right now. BTB does not build a purchase there.".into())),
        Do::Buy | Do::Sell if m.market.is_none() => return Err(ToolError("Pendle's list of live markets does not have this PT. Give the market's address.".into())),
        _ => {}
    }
    let named_token = opt_str(a, "token")?.or(opt_str(a, if what == Do::Buy { "tokenIn" } else { "tokenOut" })?).filter(|t| !t.trim().is_empty());
    let other = match named_token {
        Some(t) => named(&m, what, &t, ctx).await?,
        None if what == Do::Buy => return Err(bad(format!("token is required: what to pay with. This market takes {} without a swap", accepted(&m.takes)))),
        None => m.gives.first().cloned().ok_or_else(|| ToolError("This market pays out no token BTB knows.".into()))?,
    };
    let bps = slippage(a)?;
    Ok(Asked { what, m, other, amount, bps })
}

impl Asked {
    /// The token that leaves the wallet.
    fn paid(&self) -> &Token {
        if self.what == Do::Buy { &self.other } else { &self.m.pt }
    }

    async fn raw(&self, wallet: Option<&str>, http: &reqwest::Client) -> Result<(u128, Option<u128>), ToolError> {
        let t = self.paid();
        let held = match wallet {
            Some(w) if t.address == COIN => Some(crate::builders::native_balance(http, self.m.chain, w).await),
            Some(w) => Some(crate::builders::balance_of(http, self.m.chain, &t.address, w).await?),
            None => None,
        };
        let raw = match (self.amount.as_str(), held) {
            ("max", None) => return Err(bad("\"max\" needs a wallet")),
            ("max", Some(h)) if t.address == COIN => crate::builders::parse_units(&crate::builders::spend_max(&self.m.chain.to_string(), "native", &units(h, 18)), 18)?,
            ("max", Some(h)) => h,
            (x, _) => crate::builders::parse_units(x, t.dec)?,
        };
        if raw == 0 { return Err(ToolError(if held == Some(0) { format!("The wallet holds no {} on this chain.", t.symbol) } else { "amount must be above zero.".into() })); }
        Ok((raw, held))
    }
}

// ---- what it means ----

/// The numbers a person decides on. Rates come from the amounts in the market's own unit, so no price feed can bend them;
/// dollars are only for show and for the cost of the swap.
async fn facts(http: &reqwest::Client, q: &Asked, w: &Way) -> Value {
    let m = &q.m;
    let whole = |t: &Token, raw: u128| raw as f64 / 10f64.powi(t.dec as i32);
    let sy = |x: u128| m.whole(x as f64 * m.sy_rate);
    let left = m.seconds_left();
    let mut keys = vec![w.leg.key(m.chain)];
    keys.extend(w.swap.iter().map(|_| q.other.key(m.chain)));
    let px = crate::portfolio::prices(http, &keys).await;
    let price = |t: &Token| px.get(&t.key(m.chain)).copied();
    let mut f = json!({
        "action": match q.what { Do::Buy => "buy", Do::Sell => "sell", Do::Redeem => "redeem" }, "chainId": m.chain, "market": m.market,
        "pt": { "address": m.pt.address, "symbol": m.pt.symbol, "decimals": m.pt.dec },
        "expiry": m.expiry, "maturity": m.day("%Y-%m-%d"), "maturityText": m.day("%-d %B %Y"), "daysLeft": (left / 86_400.0).max(0.0).round(), "unit": m.unit, "through": w.leg.symbol, "accepts": accepted(if q.what == Do::Buy { &m.takes } else { &m.gives }),
        "marketApyPct": if left > 0.0 && m.ln_rate > 0.0 { r2((m.ln_rate.exp() - 1.0) * 100.0) } else { Value::Null },
        "slippageBps": q.bps, "btbFeePct": 0, "swap": Value::Null,
    });
    // PT for one unit at the last price, to tell the pool's price move from its fee.
    let spot = (m.ln_rate * left.max(0.0) / YEAR).exp();
    match q.what {
        Do::Buy => {
            let (paid, pt) = (sy(w.trade.sy), m.whole(w.trade.out as f64));
            let usd = price(&w.leg).map(|p| p * whole(&w.leg, w.into));
            let unit_usd = usd.map(|u| u / paid).filter(|_| paid > 0.0);
            let fee = if w.trade.sy > 0 { w.trade.fee as f64 / w.trade.sy as f64 } else { 0.0 };
            f["pay"] = json!({ "amount": units(w.into, w.leg.dec), "symbol": w.leg.symbol, "usd": usd.map(r2) });
            f["get"] = json!({ "amount": units(w.trade.out, m.pt.dec), "atLeast": units(less(w.trade.out, q.bps), m.pt.dec), "symbol": m.pt.symbol });
            f["atMaturity"] = json!({ "amount": r3(pt), "unit": m.unit, "paidOutAs": accepted(&m.gives), "usdNow": unit_usd.map(|u| r2(u * pt)) });
            f["growth"] = json!(pt / paid);
            f["fixedApyPct"] = json!(m.yearly(pt / paid).map(r2));
            f["fixedApyAllInPct"] = f["fixedApyPct"].clone();
            f["pendleFee"] = json!({ "pct": r3(fee * 100.0), "usd": usd.map(|u| r2(u * fee)) });
            f["priceImpactPct"] = r3(((1.0 - pt / (paid * spot) - fee) * 100.0).max(0.0));
            // Selling the same PT straight away, at the pool as it is before this trade.
            if let Some(out) = m.gives.first() && let Ok(v) = trades(http, m, Do::Sell, &[(out, w.trade.out)]).await && let Some(t) = &v[0] {
                let back = sy(t.sy);
                f["sellNow"] = json!({ "amount": r3(back), "unit": m.unit, "lossPct": r3((1.0 - back / paid) * 100.0) });
            } else {
                f["sellNow"] = Value::Null;
            }
        }
        Do::Sell | Do::Redeem => {
            let pt = m.whole(w.into as f64);
            let back = if q.what == Do::Sell { Some(sy(w.trade.sy)) } else { None };
            let usd = price(&w.leg).map(|p| p * whole(&w.leg, w.trade.out));
            f["pay"] = json!({ "amount": units(w.into, m.pt.dec), "symbol": m.pt.symbol, "usd": usd.map(r2) });
            f["get"] = json!({ "amount": units(w.trade.out, w.leg.dec), "atLeast": units(less(w.trade.out, q.bps), w.leg.dec), "symbol": w.leg.symbol, "usd": usd.map(r2) });
            if let Some(back) = back.filter(|b| *b > 0.0) {
                let fee = w.trade.fee as f64 / (w.trade.sy + w.trade.fee).max(1) as f64;
                f["atMaturity"] = json!({ "amount": r3(pt), "unit": m.unit, "paidOutAs": accepted(&m.gives), "usdNow": usd.map(|u| r2(u / back * pt)) });
                f["worthNow"] = json!({ "amount": r3(back), "unit": m.unit });
                f["givenUpApyPct"] = json!(m.yearly(pt / back).map(r2));
                f["pendleFee"] = json!({ "pct": r3(fee * 100.0), "usd": usd.map(|u| r2(u * fee)) });
                f["priceImpactPct"] = r3(((1.0 - back * spot / pt - fee) * 100.0).max(0.0));
            }
        }
    }
    if let Some(s) = &w.swap {
        let (i, o) = (price(&s.from).map(|p| p * whole(&s.from, s.amount)), price(&s.to).map(|p| p * whole(&s.to, s.out)));
        add_swap(&mut f, &s.from.symbol, &units(s.amount, s.from.dec), &s.to.symbol, &units(s.out, s.to.dec), i, o, s.fee);
    }
    f
}

/// Counts the swap around the PT trade into the facts.
#[allow(clippy::too_many_arguments)]
fn add_swap(f: &mut Value, from: &str, amount: &str, to: &str, out: &str, in_usd: Option<f64>, out_usd: Option<f64>, fee: bool) {
    let pct = if fee { BTB_SWAP_FEE_BPS as f64 / 100.0 } else { 0.0 };
    let kept = in_usd.zip(out_usd).filter(|(i, o)| *i > 0.0 && *o > 0.0).map(|(i, o)| if fee { o / i } else { 1.0 });
    f["btbFeePct"] = crate::pools::num(pct);
    f["swap"] = json!({ "from": from, "amount": amount, "to": to, "out": out, "costPct": kept.map(|k| r2((1.0 - k) * 100.0)), "btbFeeUsd": out_usd.map(|o| r2(o / (1.0 - pct / 100.0) * pct / 100.0)) });
    if f["action"] == "buy" {
        let seconds = (f["expiry"].as_i64().unwrap_or(0) - chrono::Utc::now().timestamp()) as f64;
        f["fixedApyAllInPct"] = json!(f["growth"].as_f64().zip(kept).and_then(|(g, k)| yearly(g * k, seconds)).map(r2));
        f["pay"] = json!({ "amount": amount, "symbol": from, "usd": in_usd.map(r2) });
    } else {
        f["get"] = json!({ "amount": out, "atLeast": Value::Null, "symbol": to, "usd": out_usd.map(r2) });
    }
}

/// The facts as rows of a preview, in the order they matter.
pub fn rows(f: &Value) -> Vec<Value> {
    let row = |k: &str, v: String| json!({ "label": k, "value": v });
    let t = |v: &Value| v.as_str().unwrap_or("?").to_string();
    let x = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()));
    let usd = |v: &Value| v.as_f64().map(crate::preview::usd);
    let mut out = Vec::new();
    let end = &f["atMaturity"];
    if f["action"] == "buy" {
        let v = usd(&end["usdNow"]).map(|u| format!(" ({u} now)")).unwrap_or_default();
        let how = if t(&end["paidOutAs"]).split(", ").any(|s| s == t(&end["unit"])) { String::new() } else { format!(", paid out as {}", t(&end["paidOutAs"]).replace(", ", " or ")) };
        out.push(row("You get at maturity", format!("{} {}{v}{how}", exact(x(&end["amount"]).unwrap_or(0.0)), t(&end["unit"]))));
        out.push(row("Date", format!("{}, in {} days", t(&f["maturityText"]), f["daysLeft"].as_f64().unwrap_or(0.0))));
        let all = x(&f["fixedApyAllInPct"]);
        let swapped = !f["swap"].is_null();
        out.push(row("Fixed rate", match (x(&f["fixedApyPct"]), all) {
            (_, Some(a)) if swapped => format!("about {a:.2}% a year with every fee counted"),
            (Some(p), None) => format!("{p:.2}% a year before the swap. The cost of the swap is not known"),
            (Some(p), _) => format!("{p:.2}% a year after Pendle's fee"),
            _ => "not known".into(),
        }));
        out.push(row("If you sold right away", match (x(&f["sellNow"]["amount"]), x(&f["sellNow"]["lossPct"])) {
            (Some(b), Some(l)) => format!("about {} {} back, {l:.2}% less", exact(b), t(&f["sellNow"]["unit"])),
            _ => "not known".into(),
        }));
    } else if f["action"] == "sell" {
        out.push(row("If you wait instead", format!("{} {} on {}{}", exact(x(&end["amount"]).unwrap_or(0.0)), t(&end["unit"]), t(&f["maturityText"]), x(&f["givenUpApyPct"]).map(|p| format!(", {p:.2}% a year from now")).unwrap_or_default())));
    }
    if let Some(p) = x(&f["pendleFee"]["pct"]) {
        out.push(row("Pendle fee", format!("{}{}", usd(&f["pendleFee"]["usd"]).map(|u| format!("{u}, ")).unwrap_or_default(), format_args!("{p}%, already counted"))));
    }
    out
}

/// What can go wrong, in plain words.
pub fn warnings(f: &Value) -> Vec<String> {
    let mut w = Vec::new();
    let x = |v: &Value| v.as_f64();
    if f["action"] == "buy" {
        if x(&f["fixedApyAllInPct"]).is_some_and(|a| a <= 0.0) {
            w.push(format!("The fees are more than what this earns: you would get back less than you pay. Paying with {} avoids the swap.", f["accepts"].as_str().or(f["through"].as_str()).unwrap_or("the market's own token").replace(", ", " or ")));
        }
        w.push(format!("The rate is fixed only if you hold until {}. Before that the price of the PT can fall, and selling early costs a fee.", f["maturityText"].as_str().unwrap_or("maturity")));
    }
    if x(&f["priceImpactPct"]).is_some_and(|p| p > DEAR_PCT) {
        w.push(format!("Price impact {}%: this amount is large for the pool. A smaller one gets a better price.", f["priceImpactPct"]));
    }
    w
}

/// Pendle's hourly limit on money leaving a market, in words a person can act on.
fn limit_words(reason: &str) -> Option<String> {
    (reason.contains("BurnLimitExceeded") || reason.contains("bf881cef")).then(|| "Pendle lets only so much leave this market each hour, and this is more than what is left. Try a smaller amount, or again within the hour.".to_string())
}

// ---- building ----

/// What a bundle does around this action: a swap into a token the market takes, or out of the one it pays.
pub struct Around {
    pub before: Option<Map<String, Value>>,
    /// The token that goes into or comes out of Pendle, as the balances of a bundle name it.
    pub leg: String,
    /// The PT trade itself is still to be made.
    pub trade: bool,
    pub after: Option<String>,
}

/// `done`: what this same action already moved, when a stopped list is continued. A swap that is on chain is not repeated.
pub async fn around(a: &Map<String, Value>, wallet: &str, done: &indexmap::IndexMap<String, i128>, ctx: &Ctx<'_>) -> Result<Around, ToolError> {
    let q = asked(a, ctx).await?;
    let ours = if q.what == Do::Buy { &q.m.takes } else { &q.m.gives };
    if ours.iter().any(|t| t.address == q.other.address) { return Ok(Around { before: None, leg: q.other.address, trade: true, after: None }); }
    if let Some(t) = ours.iter().find(|t| done.get(&t.address).is_some_and(|x| *x > 0)) {
        let bought = q.what == Do::Buy;
        return Ok(Around { before: None, leg: t.address.clone(), trade: bought, after: (!bought).then_some(q.other.address) });
    }
    let (raw, held) = q.raw(Some(wallet), ctx.http).await?;
    if held.is_some_and(|h| h < raw) { return Err(ToolError(format!("the wallet holds {} {}, less than {}", units(held.unwrap_or(0), q.paid().dec), q.paid().symbol, units(raw, q.paid().dec)))); }
    let w = best(ctx.http, &q.m, q.what, &q.other, raw, q.bps).await?;
    if q.what != Do::Buy { return Ok(Around { before: None, leg: w.leg.address, trade: true, after: Some(q.other.address) }); }
    let mut s = json!({ "tokenIn": q.other.swap_name(), "tokenOut": w.leg.swap_name(), "amount": units(raw, q.other.dec) });
    if let Some(b) = a.get("slippageBps") { s["slippageBps"] = b.clone(); }
    Ok(Around { before: s.as_object().cloned(), leg: w.leg.address, trade: true, after: None })
}

/// Counts the swap of the same action into the PT trade's numbers, once both are built. Gives the warnings that brings.
pub fn with_swap(l: &mut [(&'static str, Value)]) -> Vec<String> {
    let Some(q) = l.iter().find(|x| x.0 == "build_swap").map(|x| x.1["quote"].clone()) else { return vec![] };
    let Some((_, r)) = l.iter_mut().find(|x| x.0 == "build_pendle") else { return vec![] };
    let s = |k: &str| q[k].as_str().unwrap_or("?").to_string();
    let usd = |k: &str| q[k].as_f64().filter(|x| *x > 0.0);
    let out = q["amountOutExact"].as_str().map(String::from).unwrap_or_else(|| s("amountOut"));
    add_swap(&mut r["fixed"], &s("symbolIn"), &s("amountIn"), &s("symbolOut"), &out, usd("amountInUsd"), usd("amountOutUsd"), q["btbFeePct"].as_f64().unwrap_or(0.0) > 0.0);
    warnings(&r["fixed"])
}

/// The one PT trade, without any swap.
async fn part(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let wallet = crate::builders::wallet_arg(a)?;
    let q = asked(a, ctx).await?;
    let m = &q.m;
    let (raw, held) = q.raw(Some(&wallet), http).await?;
    let ours = if q.what == Do::Buy { &m.takes } else { &m.gives };
    if !ours.iter().any(|t| t.address == q.other.address) { return Err(ToolError(format!("This market handles {} only.", accepted(ours)))); }
    let w = best(http, m, q.what, &q.other, raw, q.bps).await?;
    let (paid, got) = if q.what == Do::Buy { (&w.leg, &m.pt) } else { (&m.pt, &w.leg) };
    let least = less(w.trade.out, q.bps);
    if least == 0 { return Err(ToolError("This amount is too small to trade.".into())); }
    let market = m.market.as_deref().unwrap_or("");
    let human = units(raw, paid.dec);
    let day = m.day("%-d %B %Y");
    let mut calls = Vec::new();
    let native = paid.address == COIN;
    if !native && crate::builders::allowance(http, m.chain, &paid.address, &wallet, ROUTER).await? < raw {
        calls.push(Call { to: paid.address.clone(), data: crate::builders::approve_data(ROUTER, raw), value: 0, gas: None, label: format!("Approve exactly {human} {} for Pendle's router", paid.symbol) });
    }
    let (data, title) = match q.what {
        Do::Buy => (buy_data(&wallet, market, least, w.trade.out, &paid.address, raw), format!("Buy {} with {human} {}", m.pt.symbol, paid.symbol)),
        Do::Sell => (sell_data(&wallet, market, raw, &got.address, least), format!("Sell {human} {} for {}", m.pt.symbol, got.symbol)),
        Do::Redeem => (redeem_data(&wallet, &m.yt, raw, &got.address, least), format!("Redeem {human} {} for {}", m.pt.symbol, got.symbol)),
    };
    calls.push(Call { to: ROUTER.into(), data, value: if native { raw } else { 0 }, gas: None, label: format!("{title} on Pendle") });
    let held = held.unwrap_or(0);
    let ok = held >= raw;
    let (mut sim, f) = futures::join!(
        async { if ok { crate::builders::flow(http, m.chain, &wallet, &calls).await } else { json!({ "status": "skipped", "reason": format!("The wallet holds {} {}, less than {human}.", units(held, paid.dec), paid.symbol) }) } },
        facts(http, &q, &w)
    );
    if let Some(t) = sim["reason"].as_str().and_then(limit_words) { sim["reason"] = json!(t); }
    let r = json!({
        "chainId": m.chain, "wallet": wallet, "protocol": "Pendle", "action": f["action"], "fixed": f,
        "quote": {
            "amountIn": human, "symbolIn": paid.symbol, "amountOut": units(w.trade.out, got.dec), "symbolOut": got.symbol, "minReceived": units(least, got.dec),
            "amountInUsd": f["pay"]["usd"], "amountOutUsd": f["get"]["usd"], "priceImpactPct": f["priceImpactPct"], "slippageBps": q.bps, "route": "Pendle", "day": day,
        },
        "btbFee": "No BTB fee on the Pendle trade", "router": ROUTER, "balanceOk": ok, "balanceIn": units(held, paid.dec),
        "simulation": sim, "transactions": crate::builders::tx_out(&calls, m.chain, &wallet), "warnings": warnings(&f),
    });
    let mut sims = vec![None; calls.len() - 1];
    sims.push(Some(r["simulation"].clone()));
    Ok(crate::signlink::with_sign_link(r, &title, &wallet, &sims, None))
}

const NOTES: [&str; 3] = [
    "The PT trade pays Pendle's fee and no BTB fee. A swap around it (when the market does not handle the token itself) carries the 1% BTB swap fee; fixedApyAllInPct counts both.",
    "At maturity one PT pays one unit (fixed.unit), handed over in the market's own token at that day's rate. It carries the risk of that token and of Pendle's contracts.",
    "Priced from Pendle's pool on chain; limit orders are not used. Nothing was signed or sent. Not financial advice.",
];

/// Numbers only: what the trade would give, for no wallet or one that cannot do it yet.
pub async fn quote(a: &Map<String, Value>, wallet: Option<&str>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let q = asked(a, ctx).await?;
    let (raw, held) = q.raw(wallet, ctx.http).await?;
    let w = best(ctx.http, &q.m, q.what, &q.other, raw, q.bps).await?;
    let f = facts(ctx.http, &q, &w).await;
    Ok(json!({ "chainId": q.m.chain, "protocol": "Pendle", "action": f["action"], "rows": rows(&f), "warnings": warnings(&f), "fixed": f, "balanceOk": held.map(|h| h >= raw), "notes": NOTES }))
}

pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if crate::bundle::is_part() { return part(a, ctx).await; }
    if opt_str(a, "wallet")?.is_none() {
        let mut r = quote(a, None, ctx).await?;
        r["note"] = json!("A quote only: give wallet to get a dry run and a sign link.");
        return Ok(r);
    }
    let wallet = crate::builders::wallet_arg(a)?;
    let mut args = a.clone();
    for k in ["chain", "wallet"] { args.remove(k); }
    let title = match action_of(a)? { Do::Buy => "Fixed rate on Pendle", Do::Sell => "Sell before maturity on Pendle", Do::Redeem => "Redeem on Pendle" };
    let b = json!({ "chain": a["chain"], "wallet": wallet, "title": title, "actions": [{ "do": "pendle", "args": args }] });
    match crate::bundle::build(b.as_object().unwrap(), ctx).await {
        Ok(mut r) => {
            r["fixed"] = r["pendle"][0].clone();
            r["protocol"] = json!("Pendle");
            r["action"] = r["fixed"]["action"].clone();
            r["balanceOk"] = json!(true);
            r["notes"] = json!(NOTES);
            Ok(r)
        }
        // Too little in the wallet, or a price that moved: the numbers still help, the link stays away.
        Err(e) => {
            let mut r = quote(a, Some(&wallet), ctx).await?;
            let why = e.0.split_once("so no link was made: ").map(|x| x.1.to_string()).unwrap_or(e.0);
            r["wallet"] = json!(wallet);
            r["signLink"] = Value::Null;
            r["signLinkWithheld"] = json!(why);
            Ok(r)
        }
    }
}

/// For a form: the market's name and date, and what it can be paid with (or its PT, to sell): (symbol, what the tool takes as
/// `token`, balance, the most to use). What the wallet holds comes first.
pub struct Form {
    pub pt: String,
    pub unit: String,
    pub day: String,
    pub matured: bool,
    pub pay: Vec<(String, String, String, String)>,
    pub held: Option<String>,
}

pub async fn form(http: &reqwest::Client, tokens: &crate::swap::Catalog, chain: i64, market: &str, wallet: Option<&str>) -> Result<Form, ToolError> {
    let m = open(http, chain, market).await?;
    let mut l: Vec<(String, String)> = m.takes.iter().map(|t| (t.symbol.clone(), t.swap_name())).collect();
    let usdc = crate::swap::resolve_token(http, tokens, "USDC", &chain.to_string()).await.ok().map(|a| ("USDC".to_string(), a.to_lowercase()));
    let coin = Some((crate::swap::native_symbol(chain).to_string(), "ETH".to_string()));
    for x in [usdc, coin].into_iter().flatten() { if !l.iter().any(|t| t.1 == x.1) { l.push(x); } }
    let Some(w) = wallet else { return Ok(Form { pt: m.pt.symbol.clone(), unit: m.unit.clone(), day: m.day("%-d %B %Y"), matured: m.seconds_left() <= 0.0, pay: l.into_iter().map(|(s, t)| (s, t, String::new(), String::new())).collect(), held: None }) };
    let of = |t: String| async move {
        if t == "ETH" { return Some(units(crate::builders::native_balance(http, chain, w).await, 18)); }
        let (b, d) = futures::join!(crate::builders::balance_of(http, chain, &t, w), crate::builders::decimals(http, chain, &t));
        Some(units(b.ok()?, d.ok()?))
    };
    let (mut pay, held) = futures::join!(
        futures::future::join_all(l.into_iter().map(|(s, t)| async move { let b = of(t.clone()).await.unwrap_or_default(); let max = if t == "ETH" { crate::builders::spend_max(&chain.to_string(), "native", &b) } else { b.clone() }; (s, t, b, max) })),
        of(m.pt.address.clone())
    );
    pay.sort_by_key(|p| p.2.parse::<f64>().unwrap_or(0.0) <= 0.0);
    Ok(Form { pt: m.pt.symbol.clone(), unit: m.unit.clone(), day: m.day("%-d %B %Y"), matured: m.seconds_left() <= 0.0, pay, held })
}

pub fn definition(write: &Value) -> Value {
    json!({ "name": "build_pendle", "title": "Pendle fixed rate: buy, sell, redeem (unsigned)",
        "description": "Lock a fixed rate on Pendle by buying a PT with any token, sell a PT before maturity, or redeem it after. Says what you pay, what you get on which date, the yearly rate after price impact and every fee, and what selling right away would give. Dry run and sign link; the calls go to Pendle's own router, exact approval, paid to the wallet itself. A token the market does not take is swapped first (1% BTB fee on that swap; none on the PT trade). Without wallet: a quote only. Markets: pendle_markets.",
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string", "description": "Ethereum, Base, Arbitrum, BNB Chain, Optimism, HyperEVM, Plasma, Monad or Sonic." },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The wallet that signs. Leave out for a quote." },
            "action": { "type": "string", "enum": ["buy", "sell", "redeem"], "description": "Default buy. sell works before maturity, redeem after." },
            "market": { "type": "string", "description": "Market or PT address (pendle_markets), or a name such as \"sUSDe\" when only one live market has it." },
            "token": { "type": "string", "description": "buy: what to pay with. sell, redeem: what to receive (default: the market's own token). Symbol, address, or \"ETH\" for the chain's coin." },
            "amount": { "type": "string", "description": "Whole units of the token paid (buy) or of the PT (sell, redeem), or \"max\"." },
            "slippageBps": { "type": "integer", "minimum": 1, "maximum": 3000, "description": "Default 20 on the PT trade, 50 on a swap around it." }
        }, "required": ["chain", "market", "amount"] },
        "annotations": write.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: &str = "0x28c6c06298d514db089934071355e5743bf21d60";

    /// The same words Pendle's own API returned for this trade on 2026-12-25 (cast calldata of the decoded parameters).
    #[test]
    fn calls_are_encoded_as_pendle_reads_them() {
        let d = buy_data(W, "0x643c3a3ba7af0151ad7e1ab5873a32aa197fd0a2", 7, 100, "0x4c9edd5852cd905f086c759e8383e09bff1e68b3", 9);
        assert!(d.starts_with("0xc81f847a"), "{}", &d[..10]);
        let w: Vec<&str> = (0..(d.len() - 10) / 64).map(|i| &d[10 + i * 64..74 + i * 64]).collect();
        assert_eq!(w.len(), 10 + 10 + 8);
        assert!(w[0].ends_with(&W[2..]) && w[2].ends_with("07") && w[8].ends_with("140") && w[9].ends_with("280"));
        assert_eq!(w[10], w[12]);
        let s = sell_data(W, "0x643c3a3ba7af0151ad7e1ab5873a32aa197fd0a2", 9, COIN, 3);
        assert!(s.starts_with("0x594a88cc") && (s.len() - 10) / 64 == 5 + 10 + 8);
        // The coin is the zero address for Pendle.
        assert_eq!(&s[10 + 5 * 64..74 + 5 * 64], pad_u(0));
        let r = redeem_data(W, "0x44be6a203783175561a5606c00cf2d4a4a95bf1f", 9, "0x9d39a5de30e57443bff2a8307a4256c8797a3497", 3);
        assert!(r.starts_with("0x47f1de22") && (r.len() - 10) / 64 == 4 + 10);
    }

    #[test]
    fn names_with_and_without_a_date() {
        assert_eq!(plain("PT-sUSDe-25FEB2027"), "susde25feb2027");
        assert_eq!(plain("PT sUSDe"), plain("susde"));
    }

    #[test]
    fn the_least_is_never_more_and_never_overflows() {
        assert_eq!(less(10_000, 20), 9_980);
        assert_eq!(less(999, 20), 997);
        assert!(less(u128::MAX / 2, 3000) < u128::MAX / 2);
    }

    #[test]
    fn amounts_keep_their_cents() {
        assert_eq!([exact(1007.375), exact(1_234_567.0), exact(999.999), exact(0.5)], ["1,007.38".to_string(), "1,234,567".into(), "1,000".into(), say(0.5)]);
    }

    #[test]
    fn a_growth_as_a_yearly_rate() {
        assert!((yearly(1.05, YEAR).unwrap() - 5.0).abs() < 1e-9);
        assert!((yearly(1.01, YEAR / 2.0).unwrap() - 2.01).abs() < 1e-9);
        assert!(yearly(0.99, YEAR / 4.0).unwrap() < 0.0);
        assert_eq!(yearly(1.0, 0.0), None);
    }

    fn bought() -> Value {
        json!({ "action": "buy", "growth": 1.007, "expiry": chrono::Utc::now().timestamp() + 62 * 86_400, "daysLeft": 62.0, "maturityText": "25 February 2027", "unit": "USDe", "through": "USDe", "fixedApyPct": 4.19, "fixedApyAllInPct": 4.19, "priceImpactPct": 0.02, "swap": null,
            "atMaturity": { "amount": 1007.0, "unit": "USDe", "paidOutAs": "sUSDe", "usdNow": 1006.5 }, "sellNow": { "amount": 999.5, "unit": "USDe", "lossPct": 0.05 }, "pendleFee": { "pct": 0.02, "usd": 0.21 } })
    }

    #[test]
    fn a_swap_can_eat_the_whole_yield() {
        let mut f = bought();
        assert!(rows(&f).iter().any(|r| r["value"].as_str().unwrap().contains("paid out as sUSDe")));
        assert!(!warnings(&f)[0].contains("less than you pay"));
        add_swap(&mut f, "USDC", "1000", "USDe", "989", Some(1000.0), Some(989.0), true);
        assert!(f["fixedApyAllInPct"].as_f64().unwrap() < 0.0 && f["fixedApyPct"] == 4.19);
        assert!(warnings(&f)[0].contains("less than you pay") && f["btbFeePct"] == 1);
        // A price that is not known is said to be not known.
        let mut f = bought();
        add_swap(&mut f, "X", "1", "USDe", "989", None, Some(989.0), true);
        assert!(f["fixedApyAllInPct"].is_null() && rows(&f).iter().any(|r| r["value"].as_str().unwrap().contains("not known")));
    }

    #[test]
    fn a_refused_price_is_not_a_missing_route() {
        assert!(busy("KyberSwap 429") && busy("KyberSwap 503") && !busy("KyberSwap 400") && !busy("route not found"));
    }

    #[test]
    fn pendles_exit_limit_is_explained() {
        assert!(limit_words("custom error 0xbf881cef").unwrap().contains("each hour"));
        assert!(limit_words("the wallet holds less").is_none());
    }

    #[test]
    fn every_chain_of_the_list_can_be_built() {
        for c in crate::pendle::CHAINS { assert!(deployed(*c).is_ok(), "{c}"); }
        assert!(deployed(137).is_err());
    }

    /// Pendle's contracts, live: a market opens, quotes both ways, and a public wallet's purchase passes its dry run.
    /// PENDLE="1,0x643c...,0xwallet,1000" cargo test pendle_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn pendle_live() {
        let http = reqwest::Client::builder().user_agent("btb-rates").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        let env = std::env::var("PENDLE").unwrap();
        let p: Vec<&str> = env.split(',').collect();
        let m = open(&http, p[0].parse().unwrap(), p[1]).await.ok().unwrap();
        let t = m.takes[0].clone();
        let raw = crate::builders::parse_units(p[3], t.dec).ok().unwrap();
        let buy = trades(&http, &m, Do::Buy, &[(&t, raw)]).await.ok().unwrap().remove(0).unwrap();
        let sell = trades(&http, &m, Do::Sell, &[(&m.gives[0], buy.out)]).await.ok().unwrap().remove(0).unwrap();
        println!("{} takes {} gives {}: {buy:?} {sell:?}", m.pt.symbol, accepted(&m.takes), accepted(&m.gives));
        let call = |to: &str, data, label: &str| Call { to: to.into(), data, value: 0, gas: None, label: label.into() };
        let r = crate::builders::flow(&http, m.chain, p[2], &[call(&t.address, crate::builders::approve_data(ROUTER, raw), "approve"), call(ROUTER, buy_data(p[2], m.market.as_deref().unwrap(), less(buy.out, 20), buy.out, &t.address, raw), "buy")]).await;
        assert_eq!(r["status"], "passed", "{r}");
    }
}
