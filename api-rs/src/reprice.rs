//! The newest prices in saved wallet answers. A wallet is read in full once an hour, but the pools' prices are read every
//! ten seconds (prices.rs): each time a saved answer goes out, everything in it whose price is known now gets that
//! price, and the totals move with it.
//!
//! - Tokens: balance times the price now.
//! - Deposits: vault shares by the coin they convert to, staked and other tokens by their own price. A lending account
//!   moves only when nothing is borrowed: the read does not say which coins are owed, so its debt cannot follow, and a
//!   health factor beside half moved numbers would be wrong.
//! - Pool positions: the amounts change with the price inside the range, so they are worked out again from the pool's own
//!   price. This needs `chainId`, `pool`, `token0` and `token1` in the row; a position without them keeps its value.
//! - A price more than half off the saved one is not taken: that is a wrong pool more often than a real move, and the
//!   next full read settles it.
//!
//! What no followed pool prices (and everything on Solana) comes from a memory in here: the last price of each such token
//! and when it came. An answer never waits for it: an old one is used and asked for again behind the answer.
//! `dataAge.prices` in the answer says how much is new, how much is still from the read, and how old the oldest price is.

use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Solana's place in the keys here; its mints keep their capitals.
const SOLANA: i64 = 0;
type Key = (i64, String);

// ---- prices no followed pool gives ----

/// A price in the memory is asked for again after this long, when an answer needs it.
const AGAIN: Duration = Duration::from_secs(60);
/// An older one is not used any more.
const GOOD_FOR: Duration = Duration::from_mins(15);
/// Most tokens remembered: about 150 bytes each, 3 MB in all.
const MOST: usize = 20_000;

/// A price, its age in seconds, and whether a followed pool gave it (else a price feed did).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Px {
    pub usd: f64,
    pub age: u64,
    pub pool: bool,
}

struct Kept {
    /// None when nobody could price it; it is remembered so it is not asked for with every answer.
    usd: Option<f64>,
    /// How old the feed said its price was when it came: its quiet coins are often minutes or hours behind.
    behind: u64,
    at: Instant,
    /// The last time it was asked for, with or without an answer.
    tried: Instant,
}

#[derive(Default)]
struct Memory {
    kept: HashMap<Key, Kept>,
    want: HashSet<Key>,
    running: bool,
}

static MEMORY: LazyLock<Mutex<Memory>> = LazyLock::new(Default::default);

pub fn mem_stats() -> (usize, usize) {
    let m = MEMORY.lock().unwrap();
    (m.kept.len(), m.kept.keys().map(|k| k.1.capacity() + std::mem::size_of::<(Key, Kept)>()).sum())
}

/// The last known price of each token, at once: a followed pool's, else the memory's. What is
/// missing there or older than a minute is asked for in the background (when there is a client to ask with).
/// `read_at`: when the prices in the caller's hands came; a remembered one must be newer than that.
pub fn known(http: Option<&reqwest::Client>, keys: &[Key], read_at: Option<Instant>) -> HashMap<Key, Px> {
    let evm: Vec<Key> = keys.iter().filter(|k| k.0 != SOLANA).cloned().collect();
    let mut out: HashMap<Key, Px> = crate::prices::by_address(&evm).into_iter().filter(|p| p.2.live).map(|(c, a, p)| ((c, a), Px { usd: p.usd, age: p.at.elapsed().as_secs(), pool: true })).collect();
    let mut m = MEMORY.lock().unwrap();
    for k in keys {
        if out.contains_key(k) {
            continue;
        }
        let kept = m.kept.get(k);
        if let Some(p) = kept.filter(|p| p.at.elapsed() < GOOD_FOR && read_at.is_none_or(|r| p.at > r)) && let Some(usd) = p.usd {
            out.insert(k.clone(), Px { usd, age: p.at.elapsed().as_secs() + p.behind, pool: false });
        }
        // The prices of a read made just now are as new as any we could ask for.
        if http.is_some() && kept.is_none_or(|p| p.tried.elapsed() > AGAIN) && read_at.is_none_or(|r| r.elapsed() > AGAIN) && m.want.len() < 5_000 {
            m.want.insert(k.clone());
        }
    }
    if let Some(http) = http && !m.want.is_empty() && !m.running {
        m.running = true;
        tokio::spawn(ask(http.clone()));
    }
    out
}

/// Asks for every wanted price, a few hundred tokens at a time, one round after the other.
async fn ask(http: reqwest::Client) {
    loop {
        let (evm, sol): (Vec<Key>, Vec<Key>) = {
            let mut m = MEMORY.lock().unwrap();
            let some: Vec<Key> = m.want.iter().take(400).cloned().collect();
            if some.is_empty() {
                m.running = false;
                return;
            }
            m.want.retain(|k| !some.contains(k));
            some.into_iter().partition(|k| k.0 != SOLANA)
        };
        // In a task of its own: a panic in one round must not leave the memory marked as busy for good.
        let px = tokio::spawn(feed(http.clone(), evm.clone(), sol.iter().map(|k| k.1.clone()).collect())).await.unwrap_or_default();
        let now = Instant::now();
        let mut m = MEMORY.lock().unwrap();
        for k in evm.into_iter().chain(sol) {
            match (px.get(&k).copied(), m.kept.get_mut(&k)) {
                (None, Some(old)) => old.tried = now,
                (new, _) => {
                    m.kept.insert(k, Kept { usd: new.map(|x| x.0), behind: new.map_or(0, |x| x.1), at: now, tried: now });
                }
            }
        }
        if m.kept.len() > MOST {
            m.kept.retain(|_, p| p.at.elapsed() < GOOD_FOR);
        }
        if m.kept.len() > MOST {
            m.kept.clear();
        }
    }
}

/// Prices with their age in seconds, from the same sources in the same order as a wallet read, so a price does not jump
/// between two of them: DefiLlama, then Jupiter for Solana, and BTB from its own quote.
async fn feed(http: reqwest::Client, evm: Vec<Key>, mints: Vec<String>) -> HashMap<Key, (f64, u64)> {
    let mut ids: HashMap<String, Key> = evm.iter().filter_map(|k| Some((format!("{}:{}", crate::portfolio::llama_chain(k.0)?, k.1), k.clone()))).collect();
    ids.extend(mints.iter().map(|m| (format!("solana:{m}"), (SOLANA, m.clone()))));
    let names: Vec<&String> = ids.keys().collect();
    let pages = futures::future::join_all(names.chunks(80).map(|c| {
        let url = format!("https://coins.llama.fi/prices/current/{}", c.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","));
        let http = &http;
        async move { http.get(url).timeout(Duration::from_secs(8)).send().await.ok()?.json::<Value>().await.ok() }
    }));
    let btb: Vec<Key> = evm.iter().filter(|k| k.0 == 1 && crate::btb::is_btb_family(&k.1)).cloned().collect();
    let own = async { if btb.is_empty() { HashMap::new() } else { crate::missed::trial(crate::portfolio::prices(&http, &btb)).await.0 } };
    let (pages, own) = futures::join!(pages, own);
    let now = chrono::Utc::now().timestamp();
    let mut out: HashMap<Key, (f64, u64)> = HashMap::new();
    for (id, c) in pages.iter().flatten().filter_map(|p| p["coins"].as_object()).flatten() {
        // The answer writes an address as it was asked for.
        if let (Some(k), Some(usd)) = (ids.get(id), c["price"].as_f64()) && c["confidence"].as_f64().is_none_or(|x| x >= 0.5) {
            out.insert(k.clone(), (usd, c["timestamp"].as_i64().map_or(0, |t| (now - t).max(0) as u64)));
        }
    }
    out.extend(own.into_iter().map(|(k, p)| (k, (p, 0))));
    let rest: Vec<String> = mints.into_iter().filter(|m| !out.contains_key(&(SOLANA, m.clone()))).collect();
    if !rest.is_empty() {
        out.extend(crate::solana::prices(&http, &rest).await.into_iter().map(|(m, p)| ((SOLANA, m), (p, 0))));
    }
    out
}

// ---- putting them into an answer ----

/// What an answer is priced with: coins in dollars, and pools as token1 per token0 with their age in seconds.
#[derive(Default)]
struct Now {
    tokens: HashMap<Key, Px>,
    pools: HashMap<Key, (f64, u64)>,
    /// Balances read after the answer was (walletcheck.rs), in the token's smallest unit.
    held: HashMap<Key, u128>,
}

/// What was done to one answer.
#[derive(Default, Debug, PartialEq)]
pub struct Done {
    /// Balances that were not the ones of the read any more.
    pub balances: usize,
    pub tokens: usize,
    pub positions: usize,
    tokens_kept: usize,
    positions_kept: usize,
    /// Symbols whose new price was too far off to believe.
    not_taken: Vec<String>,
    /// Seconds: the oldest price a pool gave, and the oldest one from a feed.
    pool_age: Option<u64>,
    feed_age: Option<u64>,
}

impl Done {
    fn saw(&mut self, p: Px) {
        let age = if p.pool { &mut self.pool_age } else { &mut self.feed_age };
        *age = (*age).max(Some(p.age));
    }

    /// For `dataAge.prices`; None for an answer with nothing to price.
    pub fn report(&self) -> Option<Value> {
        let kept = self.tokens_kept + self.positions_kept;
        let new = self.tokens + self.positions;
        if kept + new == 0 {
            return None;
        }
        let s = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let both = |t: usize, p: usize| [(t, "token"), (p, "position")].into_iter().filter(|x| x.0 > 0).map(|x| s(x.0, x.1)).collect::<Vec<_>>().join(" and ");
        let ago = |a: u64| if a < 120 { s(a as usize, "second") } else if a < 7200 { s(a as usize / 60, "minute") } else { s(a as usize / 3600, "hour") };
        let ages: Vec<String> = [(self.pool_age, "read from pools"), (self.feed_age, "from a price feed")].into_iter().filter_map(|(a, what)| Some(format!("{what} at most {} ago", ago(a?)))).collect();
        let mut note = if new == 0 { "Every value is from the read.".to_string() } else { format!("New prices since the read for {} ({}); the totals moved with them.", both(self.tokens, self.positions), ages.join(", ")) };
        if new > 0 && kept > 0 {
            note.push_str(&format!(" The value of {} is still the one of the read, so the totals mix both.", both(self.tokens_kept, self.positions_kept)));
        }
        let mut r = json!({ "tokensUpdated": self.tokens, "tokensFromRead": self.tokens_kept, "positionsUpdated": self.positions, "positionsFromRead": self.positions_kept, "note": note });
        for (k, a) in [("poolPriceSeconds", self.pool_age), ("feedPriceSeconds", self.feed_age)] {
            if let Some(a) = a {
                r[k] = json!(a);
            }
        }
        if !self.not_taken.is_empty() {
            r["notTaken"] = json!(self.not_taken);
            r["notTakenWhy"] = json!("The new price is more than half off the one of the read; the next full read settles which is right.");
        }
        Some(r)
    }
}

fn key(chain: &Value, address: &Value) -> Option<Key> {
    let a = address.as_str().filter(|a| !a.is_empty())?;
    if chain == "solana" {
        return Some((SOLANA, if a == "SOL" { crate::solana::SOL_MINT.into() } else { a.into() }));
    }
    let chain = chain.as_i64()?;
    Some((chain, crate::tokens::wrapped_for_price(chain, &a.to_lowercase())))
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|x| x.is_finite())
}

fn cents(x: f64) -> f64 {
    (x * 100.0).round() / 100.0 + 0.0
}

/// The rows at a path like "/holdings/walletTokens". Never adds a missing field to the answer, as indexing would.
fn list<'a>(v: &'a mut Value, path: &str) -> impl Iterator<Item = &'a mut Value> {
    v.pointer_mut(path).and_then(Value::as_array_mut).into_iter().flatten()
}

fn add(v: &mut Value, path: &str, by: f64) {
    if by != 0.0 && let Some(x) = v.pointer_mut(path) && let Some(old) = x.as_f64() {
        *x = crate::pools::num(cents(old + by));
    }
}

/// Within half of the old value, or a change of a cent or less (the cents of tiny values are too coarse to compare).
fn believable(new: f64, old: f64) -> bool {
    new.is_finite() && (new > old * 0.5 && new < old * 1.5 || (new - old).abs() <= 0.011)
}

/// One token at its price now; how much its value moved. A token without a value keeps none (too thin a market).
fn token(t: &mut Value, now: &Now, done: &mut Done) -> f64 {
    let by = balance(t, now, done);
    by + price(t, now, done)
}

/// The balance the token has now, at the price it already had; how much its value moved.
fn balance(t: &mut Value, now: &Now, done: &mut Done) -> f64 {
    let (Some(chain), Some(a), Some(dec)) = (t["chainId"].as_i64(), t["address"].as_str(), t["decimals"].as_u64()) else { return 0.0 };
    let Some(raw) = now.held.get(&(chain, a.to_lowercase())) else { return 0.0 };
    let new = crate::lite::format_units(&raw.to_string(), dec as usize);
    let field = if t["balance"].is_string() { "balance" } else { "amount" };
    if t[field].as_str().is_none_or(|old| old == new) {
        return 0.0;
    }
    done.balances += 1;
    let px = t["priceUsd"].as_f64();
    t[field] = json!(new);
    let (Some(usd), Some(px)) = (t["usd"].as_f64(), px) else { return 0.0 };
    let worth = cents(new.parse::<f64>().unwrap_or(0.0) * px);
    t["usd"] = crate::pools::num(worth);
    worth - usd
}

fn price(t: &mut Value, now: &Now, done: &mut Done) -> f64 {
    let Some(usd) = t["usd"].as_f64() else { return 0.0 };
    let amount = number(&t["balance"]).or_else(|| number(&t["amount"]));
    let (Some(amount), Some(&px)) = (amount, key(&t["chainId"], &t["address"]).and_then(|k| now.tokens.get(&k))) else {
        done.tokens_kept += 1;
        return 0.0;
    };
    let new = px.usd;
    // Solana rows carry no price: theirs is what the value was made with.
    let old = t["priceUsd"].as_f64().unwrap_or(if amount > 0.0 { usd / amount } else { 0.0 });
    let worth = cents(amount * new);
    if !(believable(new, old) && new > 0.0 || t["priceUsd"].is_null() && believable(worth, usd)) {
        done.tokens_kept += 1;
        done.not_taken.push(t["symbol"].as_str().unwrap_or("?").into());
        return 0.0;
    }
    done.tokens += 1;
    done.saw(px);
    // The price a day ago stays what it was, so the change since then moves with the price.
    if let Some(c) = t["change24hPct"].as_f64().filter(|c| *c > -100.0 && old > 0.0) && !crate::overview::is_stable(t["symbol"].as_str().unwrap_or("")) {
        t["change24hPct"] = json!(cents(((1.0 + c / 100.0) * new / old - 1.0) * 100.0));
    }
    t["priceUsd"] = json!(new);
    t["usd"] = crate::pools::num(worth);
    worth - usd
}

/// A deposit's amounts are texts of a few digits: only when their rounding is less than a thousandth of the amount can
/// a value be made from them.
fn exact_enough(amount: f64) -> bool {
    let step = if amount >= 1000.0 { 0.01 } else if amount >= 1.0 { 1e-4 } else { 1e-6 };
    step / 2.0 <= amount * 1e-3
}

/// A vault share, staked token or other single coin deposit; how much its value moved.
fn deposit(p: &mut Value, now: &Now, done: &mut Done) -> f64 {
    let Some(usd) = p["usd"].as_f64() else { return 0.0 };
    let coin = if p["underlying"].is_object() { &p["underlying"] } else { &*p };
    let amount = number(&coin["amount"]).filter(|a| exact_enough(*a));
    let worth = amount.zip(key(&p["chainId"], &coin["address"]).and_then(|k| now.tokens.get(&k))).map(|(a, px)| (cents(a * px.usd), *px));
    match worth {
        Some((w, px)) if believable(w, usd) => {
            done.positions += 1;
            done.saw(px);
            p["usd"] = crate::pools::num(w);
            w - usd
        }
        _ => {
            done.positions_kept += 1;
            if worth.is_some() {
                done.not_taken.push(p["symbol"].as_str().unwrap_or("?").into());
            }
            0.0
        }
    }
}

/// Every protocol in `groups`; how much each kind of position moved.
fn protocols(v: &mut Value, path: &str, now: &Now, done: &mut Done) -> HashMap<String, f64> {
    let mut moved: HashMap<String, f64> = HashMap::new();
    for g in list(v, path) {
        let mut sum = 0.0;
        // What each lending account supplied, by (chain, market).
        let mut supplied: HashMap<(i64, String), f64> = HashMap::new();
        let market = |p: &Value| (p["chainId"].as_i64().unwrap_or(0), p["pool"].as_str().unwrap_or("").to_lowercase());
        let no_debt: HashSet<(i64, String)> = g["positions"].as_array().into_iter().flatten().filter(|p| p["kind"] == "lent" && p["borrowedUsd"].as_f64() == Some(0.0)).map(market).collect();
        for p in list(g, "/positions").filter(|p| p["kind"] == "aToken" && no_debt.contains(&market(p))) {
            let (Some(usd), Some(amount), Some(&px)) = (p["valueUsd"].as_f64(), number(&p["underlying"]["amount"]), key(&p["chainId"], &p["underlying"]["address"]).and_then(|k| now.tokens.get(&k))) else { continue };
            let worth = cents(amount * px.usd);
            if believable(worth, usd) {
                done.saw(px);
                p["valueUsd"] = crate::pools::num(worth);
                *supplied.entry(market(p)).or_default() += worth - usd;
            }
        }
        for p in list(g, "/positions") {
            let kind = p["kind"].as_str().unwrap_or("").to_string();
            let by = match kind.as_str() {
                "aToken" => continue,
                "lent" => match supplied.get(&market(p)) {
                    Some(by) => {
                        done.positions += 1;
                        add(p, "/suppliedUsd", *by);
                        add(p, "/usd", *by);
                        *by
                    }
                    None => {
                        done.positions_kept += 1;
                        0.0
                    }
                },
                // Two coins, or an amount that is not in the row.
                "lp" | "fees" => {
                    done.positions_kept += p["usd"].is_number() as usize;
                    0.0
                }
                _ => deposit(p, now, done),
            };
            sum += by;
            *moved.entry(kind).or_default() += by;
        }
        add(g, "/usd", sum);
    }
    moved
}

/// Both coins' amounts of a range position after the pool's price (token1 per token0) went from `old` to `new`.
/// `range` is None for the full range.
fn amounts_at(a: (f64, f64), old: f64, new: f64, range: Option<(f64, f64)>, worth: (f64, f64)) -> (f64, f64) {
    let (lo, hi) = range.map_or((0.0, f64::INFINITY), |(l, h)| (l.sqrt(), h.sqrt()));
    let (s, t) = (old.sqrt().clamp(lo, hi), new.sqrt().clamp(lo, hi));
    // The liquidity from the side worth more: near an edge the other amount is too small to tell it.
    let liquidity = if a.0 * worth.0 >= a.1 * worth.1 { a.0 / (1.0 / s - 1.0 / hi) } else { a.1 / (s - lo) };
    if !liquidity.is_finite() {
        return a;
    }
    ((a.0 + liquidity * (1.0 / t - 1.0 / s)).max(0.0), (a.1 + liquidity * (t - s)).max(0.0))
}

/// One pool position at the pool's price and both coins' prices now; how much its value and its fees moved.
fn position(p: &Value, now: &Now) -> Option<(Value, f64, f64, [Px; 3])> {
    let (usd, pool) = (p["valueUsd"].as_f64()?, p["pool"].as_str()?.to_lowercase());
    let price = |t: &str| now.tokens.get(&key(&p["chainId"], &p[t])?).copied();
    let (px0, px1) = (price("token0")?, price("token1")?);
    let (p0, p1) = (px0.usd, px1.usd);
    let &(new, age) = now.pools.get(&(p["chainId"].as_i64()?, pool))?;
    let pr = &p["price"];
    let old = pr["current"].as_f64().filter(|x| *x > 0.0)?;
    let range = match (pr["rangeLow"].as_f64(), pr["rangeHigh"].as_f64()) {
        (Some(l), Some(h)) if h > l => Some((l, h)),
        _ if pr["range"] == "full range" => None,
        _ => return None,
    };
    // Written token0 first; two coins with the same name share one entry, and then neither amount is known.
    let two = |v: &Value| -> Option<(f64, f64)> {
        let m = v.as_object().filter(|m| m.len() == 2)?;
        let mut x = m.values().map(Value::as_f64);
        Some((x.next()??, x.next()??))
    };
    let (held, fees) = (two(&p["amounts"])?, two(&p["uncollectedFees"])?);
    let a = amounts_at(held, old, new, range, (p0, p1));
    let worth = cents(a.0 * p0 + a.1 * p1);
    if !believable(worth, usd) || !believable(new, old) {
        return None;
    }
    let mut out = p.clone();
    for (v, x) in out["amounts"].as_object_mut()?.values_mut().zip([a.0, a.1]) {
        *v = crate::positions::round_sig(x);
    }
    out["valueUsd"] = json!(worth);
    let fees_usd = p["uncollectedFeesUsd"].as_f64().unwrap_or(0.0);
    let fees_now = cents(fees.0 * p0 + fees.1 * p1);
    out["uncollectedFeesUsd"] = json!(fees_now);
    out["price"] = crate::positions::price_json(new, range, Some(p0 / p1), pr["unit"].as_str().unwrap_or("").to_string());
    if p["inRange"].is_boolean() {
        out["inRange"] = json!(held != (0.0, 0.0) && range.is_none_or(|(l, h)| new >= l && new < h));
    }
    Some((out, worth - usd, fees_now - fees_usd, [Px { usd: new, age, pool: true }, px0, px1]))
}

/// Every pool position in the list; how much their values and their fees moved.
fn positions(v: &mut Value, path: &str, now: &Now, done: &mut Done) -> (f64, f64) {
    let (mut value, mut fees) = (0.0, 0.0);
    for p in list(v, path) {
        match position(p, now) {
            Some((new, v, f, used)) => {
                *p = new;
                done.positions += 1;
                used.into_iter().for_each(|x| done.saw(x));
                value += v;
                fees += f;
            }
            None => done.positions_kept += p["valueUsd"].is_number() as usize,
        }
    }
    (value, fees)
}

fn tokens(v: &mut Value, path: &str, now: &Now, done: &mut Done) -> f64 {
    list(v, path).map(|t| token(t, now, done)).sum()
}

/// wallet_overview: tokens, deposits and pools, then every total made from them.
fn overview(v: &mut Value, now: &Now, done: &mut Done) {
    let id = |t: &Value| (t["chainId"].to_string(), t["address"].as_str().unwrap_or("").to_lowercase());
    let mut wallet = tokens(v, "/holdings/walletTokens", now, done);
    // `swappable` shows most of the same tokens again, so its moves are not added, but for those the wallet's total holds
    // and its list does not: the ones after the first 80. What a protocol lists is counted there.
    let mut seen: HashSet<_> = v["holdings"]["walletTokens"].as_array().into_iter().flatten().map(id).collect();
    seen.extend(v["holdings"]["protocols"].as_array().into_iter().flatten().flat_map(|g| g["positions"].as_array().into_iter().flatten()).map(id));
    for t in list(v, "/swappable") {
        if seen.contains(&id(t)) {
            token(t, now, &mut Done::default());
        } else {
            wallet += token(t, now, done);
        }
    }
    let deposits: f64 = protocols(v, "/holdings/protocols", now, done).values().sum();
    let (pools, fees) = positions(v, "/holdings/liquidityPools", now, done);
    for (k, by) in [("walletUsd", wallet), ("protocolsUsd", deposits), ("liquidityPoolsUsd", pools), ("defiUsd", deposits + pools), ("uncollectedFeesUsd", fees)] {
        add(v, &format!("/breakdown/{k}"), by);
    }
    add(v, "/netWorthUsd", wallet + deposits + pools);
    let part = |k: &str| v["breakdown"][k].as_f64().unwrap_or(0.0);
    let (all, parts) = (part("walletUsd") + part("defiUsd"), [("walletSharePct", part("walletUsd")), ("defiSharePct", part("defiUsd")), ("borrowedSharePct", part("debtUsd"))]);
    for (k, x) in parts {
        if all > 0.0 && v["breakdown"][k].is_number() {
            v["breakdown"][k] = crate::pools::num(cents(x / all * 100.0));
        }
    }
    let (day, most) = crate::overview::moved_today(v["holdings"]["walletTokens"].as_array().map(Vec::as_slice).unwrap_or_default());
    if !most.is_null() {
        v["movedMostToday"] = most;
        v["change24hUsd"] = crate::pools::num(cents(day));
        let net = v["netWorthUsd"].as_f64().unwrap_or(0.0);
        v["change24hPct"] = crate::pools::num(if net > 0.0 { cents(day / net * 100.0) } else { 0.0 });
    }
    // A pool position may have left its range, or come back. (Solana's rows are never moved here.)
    if v["chain"] != "Solana" && let Some(w) = v["warnings"].as_array() {
        let mut w: Vec<Value> = w.iter().filter(|w| !w["type"].as_str().unwrap_or("").starts_with("lp_")).cloned().collect();
        w.extend(v["holdings"]["liquidityPools"].as_array().into_iter().flatten().filter_map(crate::overview::lp_warning));
        v["warnings"] = json!(w);
    }
    crate::overview::split(v);
    v["headline"] = json!(crate::overview::headline(v));
}

/// wallet_portfolio: deposits by protocol and kind; for a Solana wallet also its tokens.
fn portfolio(v: &mut Value, now: &Now, done: &mut Done) {
    let moved = protocols(v, "/protocols", now, done);
    let deposits: f64 = moved.values().sum();
    for (k, by) in moved {
        add(v, &format!("/byKind/{k}"), by);
    }
    let wallet = tokens(v, "/walletTokens", now, done);
    for (path, by) in [("/totalUsd", deposits), ("/walletUsd", wallet), ("/byKind/wallet", wallet), ("/netUsd", deposits + wallet)] {
        add(v, path, by);
    }
}

fn with(v: &mut Value, now: &Now) -> Done {
    let mut done = Done::default();
    if v["holdings"]["walletTokens"].is_array() && v["netWorthUsd"].is_number() {
        overview(v, now, &mut done);
    } else if v["protocols"].is_array() && v["totalUsd"].is_number() {
        portfolio(v, now, &mut done);
    } else if v["tokens"].is_array() && v["totalUsd"].is_number() {
        let moved = tokens(v, "/tokens", now, &mut done);
        add(v, "/totalUsd", moved);
        done.tokens_kept += v["tokensOmitted"]["count"].as_u64().unwrap_or(0).saturating_sub(v["tokensOmitted"]["withoutPrice"].as_u64().unwrap_or(0)) as usize;
    } else if v["positions"].is_array() && v["totals"].is_object() {
        let (value, fees) = positions(v, "/positions", now, &mut done);
        add(v, "/totals/valueUsd", value);
        add(v, "/totals/uncollectedFeesUsd", fees);
        v["totals"]["inRange"] = json!(v["positions"].as_array().into_iter().flatten().filter(|p| p["inRange"] == true).count());
    }
    done.not_taken.sort();
    done.not_taken.dedup();
    done
}

/// The coins and pools an answer can be priced with.
fn needs(v: &Value) -> (HashSet<Key>, HashSet<Key>) {
    let (mut coins, mut pools) = (HashSet::new(), HashSet::new());
    let rows = |v: &Value| v.as_array().cloned().unwrap_or_default();
    for t in [&v["tokens"], &v["walletTokens"], &v["holdings"]["walletTokens"], &v["swappable"]].into_iter().filter_map(Value::as_array).flatten().filter(|t| t["usd"].is_number()) {
        coins.extend(key(&t["chainId"], &t["address"]));
    }
    for p in rows(&v["protocols"]).iter().chain(&rows(&v["holdings"]["protocols"])).filter_map(|g| g["positions"].as_array()).flatten() {
        coins.extend(key(&p["chainId"], if p["underlying"].is_object() { &p["underlying"]["address"] } else if p["kind"] == "lp" { &Value::Null } else { &p["address"] }));
    }
    for p in rows(&v["positions"]).iter().chain(&rows(&v["holdings"]["liquidityPools"])).filter(|p| p["valueUsd"].is_number()) {
        if let (Some(c), Some(pool)) = (p["chainId"].as_i64(), p["pool"].as_str()) {
            coins.extend([key(&p["chainId"], &p["token0"]), key(&p["chainId"], &p["token1"])].into_iter().flatten());
            pools.insert((c, pool.to_lowercase()));
        }
    }
    (coins, pools)
}

/// Puts the newest prices into a wallet answer read at `read_at`, and says what it did.
pub fn refresh(http: &reqwest::Client, v: &mut Value, read_at: Instant, held: HashMap<Key, u128>) -> Done {
    let (coins, pools) = needs(v);
    let coins: Vec<Key> = coins.into_iter().collect();
    let pools = pools
        .into_iter()
        .filter_map(|k| {
            let p = crate::prices::pool_price(&Map::from_iter([("pool".to_string(), json!(format!("{}:{}", k.0, k.1)))])).ok()?;
            // A pool nobody read lately has no price now.
            let age = p["secondsAgo"].as_u64().filter(|s| *s < 120)?;
            Some((k, (p["price1Per0"].as_f64()?, age)))
        })
        .collect();
    with(v, &Now { tokens: known(Some(http), &coins, Some(read_at)), pools, held })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ETH: &str = "0x0000000000000000000000000000000000000000";
    const USDC: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";

    fn px(usd: f64, age: u64) -> Px {
        Px { usd, age, pool: true }
    }

    fn now(eth: f64) -> Now {
        let k = |a: &str| (1, crate::tokens::wrapped_for_price(1, a));
        Now { tokens: HashMap::from([(k(ETH), px(eth, 4)), (k(USDC), px(1.0, 7))]), pools: HashMap::from([((1, "0xpool".into()), (eth, 5))]), ..Default::default() }
    }

    #[test]
    fn a_token_list_moves_with_the_price() {
        let mut v = json!({ "totalUsd": 3010.0, "tokens": [
            { "chainId": 1, "address": ETH, "symbol": "ETH", "balance": "2", "priceUsd": 1500.0, "usd": 3000.0 },
            { "chainId": 1, "address": "0xabc", "symbol": "ABC", "balance": "10", "priceUsd": 1.0, "usd": 10.0 },
            { "chainId": 1, "address": ETH, "symbol": "ETH", "balance": "9", "priceUsd": 1500.0, "usd": null } ] });
        let d = with(&mut v, &now(1600.0));
        assert_eq!((d.tokens, d.tokens_kept, d.pool_age, d.feed_age), (1, 1, Some(4), None));
        assert_eq!((v["totalUsd"].as_f64(), v["tokens"][0]["usd"].as_f64(), v["tokens"][0]["priceUsd"].as_f64()), (Some(3210.0), Some(3200.0), Some(1600.0)));
        assert!(v["tokens"][2]["usd"].is_null());
        // A price from a wrong pool changes nothing, and is named.
        let d = with(&mut v, &now(4.7e48));
        assert_eq!((d.tokens, d.not_taken.clone(), v["totalUsd"].as_f64()), (0, vec!["ETH".to_string()], Some(3210.0)));
        assert!(d.report().unwrap()["note"].as_str().unwrap().contains("Every value is from the read"));
    }

    /// The parts must add up to the total, and the sentence must say the same.
    fn adds_up(v: &Value) {
        let b = &v["breakdown"];
        let f = |x: &Value| x.as_f64().unwrap_or(0.0);
        let near = |a: f64, b: f64| assert!((a - b).abs() < 0.03, "{a} and {b}");
        near(f(&v["netWorthUsd"]), f(&b["walletUsd"]) + f(&b["protocolsUsd"]) + f(&b["liquidityPoolsUsd"]) - f(&b["debtUsd"]));
        near(f(&b["defiUsd"]), f(&b["protocolsUsd"]) + f(&b["liquidityPoolsUsd"]));
        near(f(&b["walletSharePct"]) + f(&b["defiSharePct"]), 100.0);
        assert!(v["headline"].as_str().unwrap().starts_with(&format!("Net worth {} ", crate::overview::money(f(&v["netWorthUsd"])))), "{}", v["headline"]);
    }

    fn sample() -> Value {
        json!({ "headline": "", "netWorthUsd": 13010.0, "change24hUsd": 0.0, "change24hPct": 0.0, "movedMostToday": null, "notRead": [], "opportunities": [],
            "warnings": [{ "type": "aave_health", "severity": "warning" }],
            "breakdown": { "walletUsd": 3010.0, "defiUsd": 12000.0, "protocolsUsd": 9000.0, "liquidityPoolsUsd": 3000.0, "debtUsd": 2000.0, "uncollectedFeesUsd": 15.0, "stakingRewardsUsd": 0.0, "walletSharePct": 20.0, "defiSharePct": 80.0, "borrowedSharePct": 13.3 },
            "holdings": {
                "walletTokens": [{ "chainId": 1, "address": ETH, "symbol": "ETH", "chain": "ethereum", "amount": "2", "priceUsd": 1500.0, "usd": 3000.0, "change24hPct": 25.0 }],
                "protocols": [
                    { "protocol": "Vaults", "usd": 1500.0, "positions": [{ "kind": "vault", "chainId": 1, "address": "0xvault", "symbol": "vETH", "amount": "0.9", "usd": 1500.0, "underlying": { "symbol": "WETH", "amount": "1", "address": "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2" } }] },
                    { "protocol": "Aave V3", "usd": 1500.0, "positions": [
                        { "kind": "lent", "chainId": 1, "pool": "0xA", "suppliedUsd": 1500.0, "borrowedUsd": 0.0, "usd": 1500.0 },
                        { "kind": "aToken", "chainId": 1, "pool": "0xa", "address": "0xaweth", "valueUsd": 1500.0, "usd": null, "underlying": { "amount": 1.0, "address": "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2" } } ] },
                    { "protocol": "SparkLend", "usd": 4000.0, "positions": [
                        { "kind": "lent", "chainId": 1, "pool": "0xB", "suppliedUsd": 6000.0, "borrowedUsd": 2000.0, "usd": 4000.0, "healthFactor": 1.4 },
                        { "kind": "aToken", "chainId": 1, "pool": "0xb", "address": "0xspweth", "valueUsd": 6000.0, "usd": null, "underlying": { "amount": 4.0, "address": "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2" } } ] } ],
                "liquidityPools": [{ "chainId": 1, "chain": "Ethereum", "pool": "0xPool", "token0": ETH, "token1": USDC, "pair": "ETH-USDC", "valueUsd": 3000.0, "uncollectedFeesUsd": 15.0, "inRange": true,
                    "price": { "current": 1500.0, "rangeLow": 1400.0, "rangeHigh": 1550.0, "unit": "USDC per ETH" }, "amounts": { "ETH": 0.638889, "USDC": 2041.67 }, "uncollectedFees": { "ETH": 0.005, "USDC": 7.5 } }] },
            "swappable": [
                { "chainId": 1, "address": ETH, "symbol": "ETH", "balance": "2", "priceUsd": 1500.0, "usd": 3000.0 },
                { "chainId": 1, "address": "0xvault", "symbol": "vETH", "balance": "1", "priceUsd": 1500.0, "usd": 1500.0 },
                { "chainId": 1, "address": USDC, "symbol": "USDC", "balance": "10", "priceUsd": 0.9, "usd": 9.0 } ] })
    }

    #[test]
    fn an_overview_stays_in_step_with_itself() {
        let mut v = sample();
        // In tests the vault's own token has a price too: it is counted under its protocol, never again as a token.
        let mut n = now(1600.0);
        n.tokens.insert((1, "0xvault".into()), Px { usd: 1600.0, age: 9000, pool: false });
        let d = with(&mut v, &n);
        adds_up(&v);
        let b = &v["breakdown"];
        // ETH +200, and the USDC that only `swappable` lists +1.
        assert_eq!(b["walletUsd"].as_f64(), Some(3211.0));
        assert_eq!(v["swappable"][1]["usd"].as_f64(), Some(1600.0));
        // The vault and the Aave account without debt +100 each; the one with a debt stays.
        assert_eq!((b["protocolsUsd"].as_f64(), b["debtUsd"].as_f64()), (Some(9200.0), Some(2000.0)));
        assert_eq!(v["holdings"]["protocols"][2]["usd"].as_f64(), Some(4000.0));
        assert_eq!(v["holdings"]["protocols"][1]["positions"][0]["suppliedUsd"].as_f64(), Some(1600.0));
        // The position left its range upwards: all USDC, and a warning.
        let p = &v["holdings"]["liquidityPools"][0];
        assert_eq!((p["inRange"].as_bool(), p["amounts"]["ETH"].as_f64()), (Some(false), Some(0.0)));
        assert!(v["warnings"].as_array().unwrap().iter().any(|w| w["type"] == "lp_out_of_range") && v["warnings"].as_array().unwrap().len() == 2);
        assert_eq!((d.tokens, d.positions, d.positions_kept), (2, 3, 1));
        // 25% up at 1500 is 33.33% up at 1600.
        assert_eq!((v["movedMostToday"]["change24hPct"].as_f64(), v["change24hUsd"].as_f64()), (Some(33.33), Some(799.94)));
        let note = d.report().unwrap();
        assert!(note["note"].as_str().unwrap().contains("the totals mix both"), "{note}");
    }

    #[test]
    fn a_new_balance_moves_the_totals_without_a_price() {
        let mut v = json!({ "totalUsd": 3010.0, "tokens": [
            { "chainId": 1, "address": ETH, "symbol": "ETH", "decimals": 18, "balance": "2", "priceUsd": 1500.0, "usd": 3000.0 },
            { "chainId": 1, "address": "0xABC", "symbol": "ABC", "decimals": 6, "balance": "10", "priceUsd": 1.0, "usd": 10.0 },
            { "chainId": 1, "address": "0xdef", "symbol": "DEF", "decimals": 6, "balance": "5", "priceUsd": null, "usd": null } ] });
        let k = |a: &str| (1, a.to_string());
        let mut n = now(1600.0);
        n.held = HashMap::from([(k(&ETH.to_lowercase()), 3 * 10u128.pow(18)), (k("0xabc"), 0), (k("0xdef"), 7_000_000)]);
        let d = with(&mut v, &n);
        // 3 ETH at the new price, no ABC left, and DEF has its amount without a value.
        assert_eq!((v["totalUsd"].as_f64(), d.balances), (Some(4800.0), 3));
        assert_eq!((v["tokens"][0]["balance"].as_str(), v["tokens"][1]["usd"].as_f64(), v["tokens"][2]["balance"].as_str()), (Some("3"), Some(0.0), Some("7")));
        // Put in once: the same balances again change nothing.
        assert_eq!((with(&mut v, &n).balances, v["totalUsd"].as_f64()), (0, Some(4800.0)));
    }

    #[test]
    fn an_overview_takes_new_balances() {
        let mut v = sample();
        v["holdings"]["walletTokens"][0]["decimals"] = json!(18);
        v["swappable"][0]["decimals"] = json!(18);
        let mut n = now(1500.0);
        n.held = HashMap::from([((1, ETH.to_lowercase()), 10u128.pow(18))]);
        let before = v["netWorthUsd"].as_f64().unwrap();
        with(&mut v, &n);
        adds_up(&v);
        assert_eq!(v["holdings"]["walletTokens"][0]["amount"], "1");
        assert!((v["netWorthUsd"].as_f64().unwrap() - (before - 1500.0)).abs() < 2.0, "counted once: {}", v["netWorthUsd"]);
    }

    #[test]
    fn nothing_known_changes_nothing() {
        let (mut v, before) = (sample(), sample());
        let d = with(&mut v, &Now::default());
        assert_eq!((d.tokens, d.positions), (0, 0));
        assert_eq!((&v["netWorthUsd"], &v["breakdown"]["walletUsd"], &v["holdings"]), (&before["netWorthUsd"], &before["breakdown"]["walletUsd"], &before["holdings"]));
    }

    /// Against the pool formula itself, from a known liquidity.
    #[test]
    fn a_range_position_follows_the_formula() {
        let (l, lo, hi) = (1000.0f64, 1400.0f64, 1700.0f64);
        let exact = |p: f64| { let s = p.clamp(lo, hi).sqrt(); (l * (1.0 / s - 1.0 / hi.sqrt()), l * (s - lo.sqrt())) };
        for old in [1300.0, 1401.0, 1500.0, 1699.0, 1800.0] {
            for new in [1250.0, 1402.0, 1550.0, 1698.0, 1900.0] {
                let six = |x: f64| crate::positions::round_sig(x).as_f64().unwrap();
                let (a, want) = (exact(old), exact(new));
                let got = amounts_at((six(a.0), six(a.1)), old, new, Some((lo, hi)), (new, 1.0));
                let (v, w) = (got.0 * new + got.1, want.0 * new + want.1);
                assert!((v / w - 1.0).abs() < 1e-5, "{old} to {new}: {v} for {w}");
            }
        }
        // Full range: x times y stays the same.
        let (x, y) = amounts_at((2.0, 3000.0), 1500.0, 1600.0, None, (1600.0, 1.0));
        assert!((x * y - 6000.0).abs() < 1e-6 && (y / x - 1600.0).abs() < 1e-6);
        assert_eq!(amounts_at((0.0, 0.0), 1500.0, 1600.0, None, (1600.0, 1.0)), (0.0, 0.0));
    }

    #[test]
    fn a_solana_wallet_moves_too() {
        let mint = "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN";
        let mut n = Now::default();
        n.tokens.insert((SOLANA, crate::solana::SOL_MINT.into()), px(110.0, 3));
        n.tokens.insert((SOLANA, mint.into()), px(0.55, 3));
        let row = |a: &str, amount: &str, usd: f64| json!({ "chainId": "solana", "chain": "Solana", "address": a, "symbol": a, "amount": amount, "usd": usd });
        let mut v = json!({ "chain": "Solana", "totalUsd": 50.0, "walletUsd": 200.0, "netUsd": 250.0, "byKind": { "wallet": 200.0, "token": 50.0 }, "walletTokens": [row("SOL", "2", 200.0)], "protocols": [{ "protocol": "Jupiter", "usd": 50.0, "positions": [{ "chainId": "solana", "address": mint, "symbol": "JUP", "kind": "token", "amount": "100", "usd": 50.0 }] }] });
        with(&mut v, &n);
        assert_eq!((v["totalUsd"].as_f64(), v["walletUsd"].as_f64(), v["netUsd"].as_f64(), v["byKind"]["token"].as_f64()), (Some(55.0), Some(220.0), Some(275.0), Some(55.0)));
        let mut o = json!({ "chain": "Solana", "headline": "", "netWorthUsd": 200.0, "warnings": [], "opportunities": [], "breakdown": { "walletUsd": 200.0, "defiUsd": 0.0, "protocolsUsd": 0.0, "liquidityPoolsUsd": 0.0, "debtUsd": 0, "walletSharePct": 100.0, "defiSharePct": 0.0 }, "holdings": { "walletTokens": [row("SOL", "2", 200.0)], "protocols": [], "liquidityPools": [] } });
        with(&mut o, &n);
        adds_up(&o);
        assert!(o.get("swappable").is_none(), "no field is added");
        assert_eq!(o["headline"], "Net worth $220.00 on Solana ($0.00 in protocols, $220.00 in the wallet). Nothing needs attention.");
    }

    #[test]
    fn small_amounts_are_not_guessed() {
        // 0.000123 of a coin is written with three digits: not enough to make a value from.
        assert!(!exact_enough(0.000123) && exact_enough(0.0123) && exact_enough(1.5) && exact_enough(12_345.0));
        assert!(believable(0.02, 0.01) && !believable(2.0, 1.0) && !believable(f64::NAN, 1.0));
    }
}
