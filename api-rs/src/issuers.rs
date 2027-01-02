//! Tokenized stocks and funds from the companies that issue them: their own public lists say which tokens exist, where
//! they are, what they are called and what they look like. How many there are is read from the chains themselves. No
//! outside price service is asked, so the catalog stands when one of those limits us (CoinGecko did on 2027-01-01).
//!
//! A list that does not answer keeps its last one (rwa.rs). Memory: about 1 KB a token, 3,000 tokens.

use crate::poolsync::{sel, u256_f};
use crate::rwa::{chain_id_of, Own, Token};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(40);
const XSTOCKS: &str = "https://api.xstocks.fi/api/v1/token";
const ONDO: &str = "https://app.ondo.finance/api/v2/assets";
const ONDO_PLACES: &str = "https://raw.githubusercontent.com/ondoprotocol/ondo-global-markets-token-list/main/tokenlist.json";
const ROBINHOOD: &str = "https://api.robinhood.com/rhj/assets";
const ROBINHOOD_QUOTES: &str = "https://api.robinhood.com/rhj/prices";
const SPIKO: &str = "https://public-api.spiko.io/v0/share-classes";

/// What the lists say of the shares themselves, by ticker.
#[derive(Default)]
struct Shares {
    /// Dollars for one share.
    price: HashMap<String, f64>,
    etf: std::collections::HashSet<String>,
    /// First word of the company's name, in small letters.
    company: HashMap<String, String>,
}

fn first_word(name: &str) -> String {
    name.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).unwrap_or("").to_lowercase()
}

impl Shares {
    /// Whether the ticker means the same company here. Tickers of other countries can be another company's in America:
    /// AIP is Air Liquide in Paris and Arteris in New York.
    fn same(&self, ticker: &str, isin: Option<&str>, name: &str) -> bool {
        isin.is_none_or(|i| i.starts_with("US")) || self.company.get(ticker).is_some_and(|c| *c == first_word(name))
    }
}

/// Wallets of an issuer that hold tokens made ahead and not sold yet: nobody owns those, so they do not count. Found on
/// 2027-01-02 as the biggest holder of every xStock looked at (99% of ANTx, 64% of NVDAx on Ethereum); the same
/// address on every EVM chain. The second one on Solana held about 5 million dollars of every xStock, also of those with
/// 42 holders; whose it is is not published, but sizes agree with the known ones only without it.
type Unsold = (&'static str, &'static [&'static str]);
const UNSOLD: &[(&str, &str, &[&str])] = &[("xStocks", "0x5f7a4c11bde4f218f0025ef444c369d838ffa2ad", &["S7vYFFWH6BjJyEsdrPQpqpYTqLTrPRK6KW3VwsJuRaS", "9U76mo3WuP28s4kYJ9CMH1CiQh6Ph3r5Zg5awZM5vMQd"])];

fn unsold(source: &str) -> Option<Unsold> {
    UNSOLD.iter().find(|u| u.0 == source).map(|u| (u.1, u.2))
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|x: &f64| x.is_finite() && *x > 0.0)
}

fn words(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Only pictures over https.
fn picture(v: &Value) -> Option<String> {
    words(v).filter(|u| u.starts_with("https://") && u.len() < 300)
}

/// Our name of a chain in the issuers' lists; None for one we have no name for.
fn chain(name: &str) -> Option<&'static str> {
    Some(match name.to_lowercase().replace([' ', '-', '_'], "").as_str() {
        "ethereum" | "ethereummainnet" => "ethereum",
        "solana" => "solana",
        "arbitrum" | "arbitrumone" => "arbitrum",
        "binancesmartchain" | "bsc" | "bnbchain" => "bsc",
        "base" => "base",
        "polygon" => "polygon",
        "optimism" => "optimism",
        "mantle" => "mantle",
        "monad" => "monad",
        "xlayer" => "x-layer",
        "ink" => "ink",
        "hyperevm" => "hyperevm",
        "avalanche" => "avalanche",
        "ton" => "the-open-network",
        "stellar" => "stellar",
        "starknet" => "starknet",
        "etherlink" => "etherlink",
        "robinhoodchain" => "robinhood",
        _ => return None,
    })
}

/// The address as the chain writes it: EVM ones in small letters, others as they are, without a "ton:" in front.
fn place(a: &str) -> Option<String> {
    let a = a.trim().rsplit(':').next()?;
    let ok = (20..=80).contains(&a.len()) && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then(|| if a.starts_with("0x") { a.to_lowercase() } else { a.to_string() })
}

struct Listed<'a> {
    source: &'a str,
    issuer: &'a str,
    link: &'a str,
    symbol: String,
    name: String,
    ticker: Option<String>,
    isin: Option<String>,
    logo: Option<String>,
    chains: BTreeMap<String, String>,
}

fn token(l: Listed, kind: &str) -> Option<Token> {
    let first = l.chains.values().next()?.clone();
    Some(Token {
        id: format!("own-{}-{}", l.symbol.to_lowercase(), first.to_lowercase()), name: l.name, symbol: l.symbol, types: vec![kind.into()], issuer: Some(l.issuer.into()),
        market_cap: 0.0, price: None, nav_price: None, total_supply: None, isin: l.isin, nav_feed_address: None, source: Some(l.source.to_lowercase()), change_30d: None, chains: l.chains,
        own: Some(Own { source: l.source.into(), link: l.link.into(), ticker: l.ticker, logo: l.logo, listed: true, ..Default::default() }),
    })
}

fn kind(shares: &Shares, ticker: Option<&str>) -> &'static str {
    if ticker.is_some_and(|t| shares.etf.contains(t)) { "etf" } else { "stock" }
}

fn xstocks(v: &Value, shares: &Shares) -> Option<Vec<Token>> {
    // "hasNextPage" true would be only a part of all.
    if v["page"]["hasNextPage"] == true {
        return None;
    }
    Some(v["nodes"].as_array()?.iter().filter_map(|x| {
        let chains = x["deployments"].as_array()?.iter().filter_map(|d| Some((chain(d["network"].as_str()?)?.to_string(), place(d["address"].as_str()?)?))).collect();
        let ticker = words(&x["underlyingSymbol"]).filter(|t| !(shares.price.contains_key(t) || shares.etf.contains(t)) || shares.same(t, x["underlyingIsin"].as_str(), x["name"].as_str().unwrap_or("")));
        let k = kind(shares, ticker.as_deref());
        token(Listed { source: "xStocks", issuer: "xStocks (Backed)", link: "https://xstocks.fi", symbol: words(&x["symbol"])?, name: words(&x["name"])?, isin: words(&x["isin"]), logo: picture(&x["logo"]), ticker, chains }, k)
    }).collect())
}

/// `list` names the tokens and their price; `places` is Ondo's own list of contracts.
fn ondo(list: &Value, places: &Value) -> Option<Vec<Token>> {
    let mut at: HashMap<&str, BTreeMap<String, String>> = HashMap::new();
    for p in places["tokens"].as_array()? {
        let (Some(s), Some(c), Some(a)) = (p["symbol"].as_str(), p["chainId"].as_i64(), p["address"].as_str().and_then(place)) else { continue };
        let Some(c) = (match c { 1 => Some("ethereum"), 56 => Some("bsc"), _ => None }) else { continue };
        at.entry(s).or_default().insert(c.into(), a);
    }
    Some(list["assets"].as_array()?.iter().filter_map(|x| {
        let symbol = words(&x["symbol"])?;
        // USDY and OUSG are funds of US government bonds, not shares: no ticker, no instrument type.
        let share = words(&x["ticker"]);
        let kind = if is_etf(x) { "etf" } else if share.is_some() { "stock" } else { "treasury" };
        let name = words(&x["assetName"])?;
        let mut t = token(Listed { source: "Ondo", issuer: "Ondo", link: "https://ondo.finance", name: if share.is_some() { format!("{name} (Ondo Tokenized)") } else { name }, ticker: share, isin: None, logo: picture(&x["iconSrc"]), chains: at.remove(symbol.as_str())?, symbol }, kind)?;
        t.own.as_mut()?.quote = num(&x["primaryMarket"]["price"]);
        Some(t)
    }).collect())
}

fn is_etf(x: &Value) -> bool {
    x["tags"].as_array().into_iter().flatten().any(|t| t["categorySlug"] == "instrument-type" && t["tagSlug"].as_str().is_some_and(|s| s.contains("et")))
}

fn robinhood(list: &Value, quotes: &Value, shares: &Shares) -> Option<Vec<Token>> {
    let mid = middles(quotes);
    Some(list["assets"].as_array()?.iter().filter(|x| x["status"] == "ASSET_STATUS_ACTIVE").filter_map(|x| {
        let symbol = words(&x["tokenSymbol"])?;
        let chains = x["deployments"].as_array()?.iter().filter_map(|d| Some((if d["chainId"] == 4663 { "robinhood" } else { chain(d["networkName"].as_str()?)? }.to_string(), place(d["contractAddress"].as_str()?)?))).collect();
        let quote = mid.get(&symbol).copied().zip(num(&x["currentMultiplier"])).map(|(p, m)| p * m);
        let mut t = token(Listed { source: "Robinhood", issuer: "Robinhood", link: "https://docs.robinhood.com/chain", name: words(&x["tokenName"])?, ticker: Some(symbol.clone()), isin: words(&x["isin"]), logo: picture(&x["logoUrl"]), chains, symbol: symbol.clone() }, kind(shares, Some(&symbol)))?;
        t.own.as_mut()?.quote = quote;
        Some(t)
    }).collect())
}

/// Dollars for one share from what Ondo's list says of the company: its value over its shares. On 2027-01-02 all 141
/// tickers that Robinhood also quotes agreed within 2%.
fn company_prices(list: &Value) -> HashMap<String, f64> {
    list["assets"].as_array().into_iter().flatten().filter_map(|x| {
        let u = &x["underlyingMarket"];
        Some((words(&x["ticker"])?, num(&u["marketCap"])? / num(&u["sharesOutstanding"])?))
    }).collect()
}

/// Between bid and ask of one share; a wide gap is no price.
fn middles(quotes: &Value) -> HashMap<String, f64> {
    quotes["quotes"].as_array().into_iter().flatten().filter(|q| q["currency"] == "USD").filter_map(|q| {
        let (b, a) = (num(&q["bid"])?, num(&q["ask"])?);
        (a >= b && a / b < 1.05).then_some((words(&q["tokenSymbol"])?, (a + b) / 2.0))
    }).collect()
}

fn spiko(v: &Value) -> Option<Vec<Token>> {
    Some(v.as_array()?.iter().filter_map(|x| {
        let name = words(&x["data"]["en"]["name"])?;
        let chains = x["tokens"].as_array()?.iter().filter_map(|d| Some((chain(d["network"].as_str()?)?.to_string(), place(d["address"].as_str()?)?))).collect();
        // A class of shares its own list gives no symbol keeps the name.
        token(Listed { source: "Spiko", issuer: "Spiko", link: "https://www.spiko.io", symbol: words(&x["symbol"]).unwrap_or_else(|| name.clone()), name, ticker: None, isin: words(&x["isin"]), logo: None, chains }, "money-market-fund")
    }).collect())
}

async fn ask(http: &reqwest::Client, url: &str) -> Option<Value> {
    let r = http.get(url).header("accept", "application/json").timeout(WAIT).send().await.ok()?.error_for_status();
    match r {
        Ok(r) => r.json().await.ok(),
        Err(e) => {
            tracing::warn!(error = %e.without_url(), "issuers: a list did not answer");
            None
        }
    }
}

/// Dollars for one share by ticker, as the lists had them last.
static SHARE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, f64>>> = std::sync::LazyLock::new(Default::default);

/// Every list with its name; None for one that did not answer. How many there are comes after, from `measure`.
pub async fn all(http: &reqwest::Client) -> Vec<(&'static str, Option<Vec<Token>>)> {
    let (o, op, r, rq, s) = futures::join!(ask(http, ONDO), ask(http, ONDO_PLACES), ask(http, ROBINHOOD), ask(http, ROBINHOOD_QUOTES), ask(http, SPIKO));
    let mut shares = Shares { price: rq.as_ref().map(middles).unwrap_or_default(), ..Default::default() };
    for x in o.iter().flat_map(|v| v["assets"].as_array().into_iter().flatten()).filter(|x| is_etf(x)) {
        shares.etf.extend(words(&x["ticker"]));
    }
    for (list, ticker, name) in [(o.as_ref(), "ticker", "assetName"), (r.as_ref(), "tokenSymbol", "tokenName")] {
        shares.company.extend(list.iter().flat_map(|v| v["assets"].as_array().into_iter().flatten()).filter_map(|x| Some((words(&x[ticker])?, first_word(x[name].as_str()?)))));
    }
    for (t, p) in o.as_ref().map(company_prices).unwrap_or_default() {
        shares.price.entry(t).or_insert(p);
    }
    // Ondo's answer carries a day of prices for every token: dropped before the next big list is read.
    let ondo_list = o.as_ref().zip(op.as_ref()).and_then(|(a, b)| ondo(a, b));
    drop((o, op));
    let x = ask(http, XSTOCKS).await.and_then(|v| xstocks(&v, &shares));
    let r = r.as_ref().and_then(|v| robinhood(v, rq.as_ref().unwrap_or(&Value::Null), &shares));
    if !shares.price.is_empty() {
        *SHARE.write().unwrap() = shares.price;
    }
    [("xStocks", x), ("Ondo", ondo_list), ("Robinhood", r), ("Spiko", s.as_ref().and_then(spiko))].map(|(n, l)| (n, l.filter(|l| !l.is_empty()))).into()
}

/// Counts the listed tokens on every chain they are on, and gives their size.
pub async fn measure(http: &reqwest::Client, list: &mut [&mut Token]) {
    count(http, list).await;
    let share = SHARE.read().unwrap();
    list.iter_mut().for_each(|t| value(t, &share));
}

/// Reads from each chain how many of every token there are. A chain that gives no answer is left out, never counted as 0.
async fn count(http: &reqwest::Client, list: &mut [&mut Token]) {
    let mut by: BTreeMap<i64, Vec<(usize, String, String)>> = BTreeMap::new();
    let mut sol: Vec<(usize, String)> = Vec::new();
    for (i, t) in list.iter_mut().enumerate() {
        t.own.as_mut().map(|o| o.supplies.clear());
        for (c, a) in &t.chains {
            match chain_id_of(c).filter(|id| crate::rpcpool::has_chain(*id)) {
                Some(id) if a.starts_with("0x") => by.entry(id).or_default().push((i, c.clone(), a.clone())),
                _ if c == "solana" => sol.push((i, a.clone())),
                _ => {}
            }
        }
    }
    let own: Vec<Option<Unsold>> = list.iter().map(|t| unsold(t.own.as_ref().map_or("", |o| &o.source))).collect();
    let own = &own;
    let evm = futures::future::join_all(by.into_iter().map(|(id, l)| async move {
        // Without such a wallet the zero address is asked, so every token has three answers.
        let calls: Vec<(String, Vec<u8>)> = l.iter().flat_map(|(i, _, a)| {
            let mut held = sel("balanceOf(address)");
            held.extend([0u8; 12]);
            held.extend(crate::poolsync::hexb(own[*i].map_or("0x0000000000000000000000000000000000000000", |o| o.0)));
            [(a.clone(), sel("totalSupply()")), (a.clone(), sel("decimals()")), (a.clone(), held)]
        }).collect();
        (crate::positions::mc(http, id, &calls).await, l)
    })).await;
    for (r, l) in evm {
        let n = |i: usize| r.get(i)?.as_ref().filter(|b| b.len() >= 32).map(|b| u256_f(b, 0));
        for (k, (i, c, _)) in l.into_iter().enumerate() {
            // Not knowing what is unsold would make the size too big: then the chain counts as not read.
            let held = if own[i].is_some() { n(3 * k + 2) } else { Some(0.0) };
            if let (Some(s), Some(d), Some(h)) = (n(3 * k), n(3 * k + 1).filter(|d| *d <= 36.0), held) {
                keep(list[i], c, (s - h).max(0.0) / 10f64.powi(d as i32));
            }
        }
    }
    let mut held: HashMap<&str, Option<HashMap<String, f64>>> = HashMap::new();
    for w in own.iter().flatten().flat_map(|o| o.1).copied() {
        if !held.contains_key(w) {
            held.insert(w, holds(http, w).await);
        }
    }
    for part in sol.chunks(100) {
        let keys: Vec<&String> = part.iter().map(|p| &p.1).collect();
        let Ok(v) = crate::solana::rpc_any(http, "getMultipleAccounts", json!([keys, { "encoding": "jsonParsed" }])).await else { continue };
        let now = chrono::Utc::now().timestamp();
        for ((i, mint), x) in part.iter().zip(v["value"].as_array().into_iter().flatten()) {
            let h = match own[*i] {
                Some(o) => o.1.iter().map(|w| held[w].as_ref().map(|m| m.get(mint).copied().unwrap_or(0.0))).sum(),
                None => Some(0.0),
            };
            if let Some(s) = h.and_then(|h| minted(&x["data"]["parsed"]["info"], h, now)) {
                keep(list[*i], "solana".into(), s);
            }
        }
    }
}

/// Raw tokens a Solana wallet holds, by mint. None when one of the two token programs did not answer.
async fn holds(http: &reqwest::Client, wallet: &str) -> Option<HashMap<String, f64>> {
    let mut m = HashMap::new();
    for program in ["TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb", "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"] {
        let v = crate::solana::rpc_any(http, "getTokenAccountsByOwner", json!([wallet, { "programId": program }, { "encoding": "jsonParsed" }])).await.ok()?;
        for a in v["value"].as_array()? {
            let i = &a["account"]["data"]["parsed"]["info"];
            if let (Some(mint), Some(x)) = (i["mint"].as_str(), i["tokenAmount"]["amount"].as_str().and_then(|x| x.parse::<f64>().ok())) {
                *m.entry(mint.to_string()).or_insert(0.0) += x;
            }
        }
    }
    Some(m)
}

fn keep(t: &mut Token, chain: String, supply: f64) {
    if let Some(o) = &mut t.own {
        o.supplies.insert(chain, supply);
    }
}

/// Tokens of a Solana mint without the `unsold` raw ones, as wallets show them: an issuer can set how much one raw token counts for (after a split).
fn minted(info: &Value, unsold: f64, now: i64) -> Option<f64> {
    let raw = (info["supply"].as_str()?.parse::<f64>().ok()? - unsold).max(0.0);
    let d = info["decimals"].as_i64().filter(|d| (0..=36).contains(d))?;
    let by = info["extensions"].as_array().into_iter().flatten().find(|e| e["extension"] == "scaledUiAmountConfig").map(|e| {
        let s = &e["state"];
        let next = s["newMultiplierEffectiveTimestamp"].as_i64().is_some_and(|t| t <= now);
        num(&s[if next { "newMultiplier" } else { "multiplier" }]).unwrap_or(1.0)
    });
    Some(raw / 10f64.powi(d as i32) * by.unwrap_or(1.0))
}

/// The supply over the chains that were read, and its size where the issuer or the share itself has a price. Our count
/// goes before the size others give when nearly every chain answered (TON and Mantle are not read yet).
fn value(t: &mut Token, share: &HashMap<String, f64>) {
    let Some(o) = &mut t.own else { return };
    if o.source == "xStocks" {
        // xStocks count dividends and splits in the number of tokens, so one token is one share.
        o.quote = o.ticker.as_ref().and_then(|k| share.get(k)).copied();
    }
    if o.supplies.is_empty() {
        return;
    }
    let supply: f64 = o.supplies.values().sum();
    let most = o.supplies.len() * 5 >= t.chains.len() * 4;
    // Zero on a part of its chains does not mean that there are none.
    if most || (t.total_supply.is_none() && supply > 0.0) {
        t.total_supply = Some(supply);
    }
    if let Some(q) = o.quote.filter(|_| most || t.market_cap <= 0.0) {
        t.market_cap = supply * q;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xstocks_list() {
        let shares = Shares { price: HashMap::from([("NVDA".into(), 134.0)]), etf: ["SPY".to_string()].into(), company: HashMap::from([("AIP".into(), "arteris".into()), ("ACN".into(), "accenture".into())]) };
        assert!(!shares.same("AIP", Some("FR0000120073"), "Air Liquide xStock") && shares.same("ACN", Some("IE00B4BNMY34"), "Accenture xStock") && shares.same("NVDA", Some("US67066G1040"), "NVIDIA xStock"));
        let d = |n: &str, a: &str| json!({ "network": n, "address": a });
        let v = json!({ "page": { "hasNextPage": false }, "nodes": [
            { "symbol": "NVDAx", "name": "NVIDIA xStock", "isin": "CH1", "underlyingSymbol": "NVDA", "logo": "https://x/NVDAx.png", "deployments": [d("Ethereum", "0xC845b2894dBddd03858fd2D643B4eF725fE0849d"), d("Ton", "ton:EQCva-Of7acQdU_piADdlcbzsFtA-xJwZoctz8ZOXBdBoaB8"), d("Solana", "Xsc9qvGR1efVDFGLrVsmkzv3qi45LTBjeUKSPmx9qEh"), d("Somewhere", "0x01")] },
            { "symbol": "SPYx", "name": "SP500 xStock", "underlyingSymbol": "SPY", "logo": "javascript:x", "deployments": [d("Solana", "XsoCS1TfEyfFhfvj8EtZ528L3CaKBDBRqRapnBbDF2W")] },
            { "symbol": "NONEx", "name": "Nowhere", "deployments": [] }] });
        let mut l = xstocks(&v, &shares).unwrap();
        assert_eq!(l.iter().map(|t| (t.symbol.as_str(), t.types[0].as_str(), t.chains.len())).collect::<Vec<_>>(), [("NVDAx", "stock", 3), ("SPYx", "etf", 1)]);
        assert_eq!(l[0].chains["ethereum"], "0xc845b2894dbddd03858fd2d643b4ef725fe0849d");
        assert!(l[0].chains["the-open-network"].starts_with("EQCva") && l[1].own.as_ref().unwrap().logo.is_none());
        // No chain was read: nothing is known, which is not the same as none.
        value(&mut l[0], &shares.price);
        assert!(l[0].total_supply.is_none());
        keep(&mut l[0], "ethereum".into(), 10.0);
        keep(&mut l[0], "solana".into(), 5.0);
        value(&mut l[0], &shares.price);
        assert_eq!((l[0].total_supply, l[0].market_cap), (Some(15.0), 15.0 * 134.0));
        // Only one chain of three answered: the size known from before stays.
        l[0].own.as_mut().unwrap().supplies.remove("solana");
        value(&mut l[0], &shares.price);
        assert_eq!((l[0].total_supply, l[0].market_cap), (Some(15.0), 15.0 * 134.0));
        // A share nobody gave a price for has a supply but no size.
        keep(&mut l[1], "solana".into(), 5.0);
        value(&mut l[1], &shares.price);
        assert_eq!((l[1].total_supply, l[1].market_cap), (Some(5.0), 0.0));
        assert!(xstocks(&json!({ "page": { "hasNextPage": true }, "nodes": [] }), &shares).is_none() && xstocks(&json!({}), &shares).is_none());
    }

    #[test]
    fn ondo_and_robinhood_lists() {
        let a = "0xAcE8E719899F6E91831B18AE746C9A965c2119F1";
        let tag = |t: &str| json!([{ "categorySlug": "instrument-type", "tagSlug": t }]);
        let list = json!({ "assets": [{ "symbol": "NVDAon", "ticker": "NVDA", "assetName": "NVIDIA", "iconSrc": "https://o/n.png", "tags": tag("stock"), "primaryMarket": { "price": "135.5" } }, { "symbol": "SPYon", "ticker": "SPY", "assetName": "SPY", "tags": tag("etf"), "primaryMarket": {} }, { "symbol": "NEWon", "ticker": "NEW", "assetName": "Not placed yet" }] });
        let places = json!({ "tokens": [{ "symbol": "NVDAon", "chainId": 1, "address": a }, { "symbol": "NVDAon", "chainId": 56, "address": a }, { "symbol": "SPYon", "chainId": 1, "address": a }, { "symbol": "USDon", "chainId": 1, "address": a }] });
        let l = ondo(&list, &places).unwrap();
        assert_eq!(l.iter().map(|t| (t.symbol.as_str(), t.types[0].as_str(), t.chains.len(), t.own.as_ref().unwrap().quote)).collect::<Vec<_>>(), [("NVDAon", "stock", 2, Some(135.5)), ("SPYon", "etf", 1, None)]);
        let assets = json!({ "assets": [{ "tokenSymbol": "CRM", "tokenName": "Salesforce", "status": "ASSET_STATUS_ACTIVE", "currentMultiplier": "1.5", "deployments": [{ "chainId": 4663, "contractAddress": a }] }, { "tokenSymbol": "OLD", "tokenName": "Gone", "status": "ASSET_STATUS_INACTIVE", "deployments": [{ "chainId": 4663, "contractAddress": a }] }] });
        let q = |b: &str, a: &str| json!({ "quotes": [{ "tokenSymbol": "CRM", "currency": "USD", "bid": b, "ask": a }] });
        let r = robinhood(&assets, &q("99", "101"), &Shares::default()).unwrap();
        assert!(r.len() == 1 && r[0].chains["robinhood"] == a.to_lowercase() && r[0].own.as_ref().unwrap().quote == Some(150.0));
        let c = company_prices(&json!({ "assets": [{ "ticker": "NVDA", "underlyingMarket": { "marketCap": "3236400000000", "sharesOutstanding": "24000000000" } }, { "ticker": "X", "underlyingMarket": { "marketCap": "5", "sharesOutstanding": "0" } }] }));
        assert!(c.len() == 1 && (c["NVDA"] - 134.85).abs() < 1e-9);
        // Too far apart, or nobody asks: no price.
        assert!(middles(&q("50", "101")).is_empty() && middles(&q("0", "101")).is_empty());
    }

    #[test]
    fn a_split_on_solana_counts() {
        let e = |m: &str, n: &str, at: i64| json!({ "supply": "1000", "decimals": 2, "extensions": [{ "extension": "scaledUiAmountConfig", "state": { "multiplier": m, "newMultiplier": n, "newMultiplierEffectiveTimestamp": at } }] });
        assert_eq!(minted(&e("1", "10", 500), 0.0, 400), Some(10.0));
        assert_eq!(minted(&e("1", "10", 500), 900.0, 600), Some(10.0));
        assert_eq!(minted(&json!({ "supply": "1000", "decimals": 2 }), 2000.0, 0), Some(0.0));
        assert_eq!(minted(&Value::Null, 0.0, 0), None);
    }

    /// cargo test issuers_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks the issuers and public nodes"]
    async fn issuers_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        println!("robinhood nodes: {}", crate::rpcpool::has_chain(4663));
        for (name, l) in all(&http).await {
            let Some(mut l) = l else { println!("{name}: NO ANSWER"); continue };
            measure(&http, &mut l.iter_mut().collect::<Vec<_>>()).await;
            let read = l.iter().filter(|t| t.total_supply.is_some()).count();
            println!("{name}: {} tokens, {read} counted, {} exist, {} with a price, ${:.0}", l.len(), l.iter().filter(|t| t.total_supply.is_some_and(|s| s > 0.0)).count(), l.iter().filter(|t| t.own.as_ref().unwrap().quote.is_some()).count(), l.iter().map(|t| t.market_cap).sum::<f64>());
            l.sort_by(|a, b| b.market_cap.total_cmp(&a.market_cap));
            for t in l.iter().take(6) {
                println!("  {} {:?} supply {:?} quote {:?} size {:.0} of {} chains read {}", t.symbol, t.types, t.total_supply, t.own.as_ref().unwrap().quote, t.market_cap, t.chains.len(), t.own.as_ref().unwrap().supplies.len());
            }
            std::fs::write(std::env::temp_dir().join(format!("issuer-{name}.json")), serde_json::to_string(&l).unwrap()).unwrap();
        }
    }
}
