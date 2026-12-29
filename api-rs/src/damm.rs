//! Meteora DAMM v2 on Solana: pools with one range for everybody (mostly every price), where a position is an NFT. Adding
//! by pool address, a wallet's positions with their fees, collecting, taking out and closing.
//!
//! Program id, seeds, layouts and argument orders: Meteora's published IDL of the program (cp_amm) and the accounts on
//! chain. The program keeps its address when it is upgraded.

use crate::soldex::{amounts, balance, disc, fmt_amt, pk, rent_per_byte, short, sig, symbols, symbols_prices, u128_at, u64_at};
use crate::solana::{ata, key, m, pda, Ix, Meta, SOL_MINT, SYSTEM_PROGRAM, TOKEN_2022, TOKEN_PROGRAM};
use crate::solpos::{act, actions, at_least, cut, part, slippage, Coin, Deal};
use crate::soltx::{self, HEAD};
use alloy_primitives::U256;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

pub const DAMM: &str = "cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG";
/// Holds every pool's tokens; the same for all pools (named in the IDL).
const AUTHORITY: &str = "HLnpSz9h2S4hiLQ43rnSD9XkcUThA7B8hQMKmDaiTLcC";
const POOL_BYTES: usize = 1_112;
const POSITION_BYTES: usize = 408;
/// The position's NFT: its mint with the name in it, and the account that holds it.
const NFT_BYTES: u64 = 630;

fn is_kind(d: &[u8], name: &str) -> bool {
    d.get(..8) == Some(&Sha256::digest(format!("account:{name}").as_bytes())[..8])
}

#[derive(Clone, Debug)]
pub struct Pool {
    pub id: String,
    pub mint: [String; 2],
    vault: [String; 2],
    prog: [String; 2],
    dec: [u32; 2],
    liquidity: u128,
    /// Square roots of the prices, raw: the lowest, the highest, the one now.
    lo: f64,
    hi: f64,
    now: f64,
    open: bool,
    /// Fees go back into the pool, so its amounts are counted from what it holds.
    compounds: bool,
    holds: [f64; 2],
    fee_at: [U256; 2],
    /// Mint and vault of the tokens it pays on top.
    rewards: [Option<(String, String)>; 2],
    refuse: Option<String>,
}

fn decode_pool(id: &str, d: &[u8]) -> Option<Pool> {
    if !is_kind(d, "Pool") || d.len() != POOL_BYTES {
        return None;
    }
    let root = |o: usize| Some(u128_at(d, o)? as f64 / 2f64.powi(64)).filter(|x| *x > 0.0);
    let program = |flag: u8| if flag == 1 { TOKEN_2022 } else { TOKEN_PROGRAM }.to_string();
    let wide = |o: usize| U256::from_le_slice(&d[o..o + 32]);
    Some(Pool {
        id: id.into(), mint: [pk(d, 168)?, pk(d, 200)?], vault: [pk(d, 232)?, pk(d, 264)?], prog: [program(d[482]), program(d[483])], dec: [0, 0], liquidity: u128_at(d, 360)?,
        lo: root(424)?, hi: root(440)?, now: root(456)?, open: d[481] == 0, compounds: d[484] == 2, holds: [u64_at(d, 680)? as f64, u64_at(d, 688)? as f64], fee_at: [wide(488), wide(520)],
        rewards: [728usize, 920].map(|o| (d[o] == 1).then(|| Some((pk(d, o + 16)?, pk(d, o + 48)?))).flatten()), refuse: None,
    })
}

impl Pool {
    fn unit(&self, i: usize) -> f64 {
        10f64.powi(self.dec[i] as i32)
    }
    /// Token 1 per token 0, as people read it.
    fn price(&self) -> f64 {
        self.now * self.now * self.unit(0) / self.unit(1)
    }
    /// Every price there is, or close to it.
    fn all_prices(&self) -> bool {
        self.lo < 1e-9 && self.hi > 1e9
    }
    /// The tokens behind some liquidity, in smallest units.
    fn worth(&self, liquidity: u128) -> [f64; 2] {
        if self.compounds {
            let k = if self.liquidity == 0 { 0.0 } else { liquidity as f64 / self.liquidity as f64 };
            return self.holds.map(|h| h * k);
        }
        let (a, b) = amounts(liquidity as f64 / 2f64.powi(64), self.now, self.lo, self.hi);
        [a, b]
    }
    /// The liquidity `amount` of token `side` makes, rounded down.
    fn liquidity_of(&self, side: usize, amount: f64) -> Option<u128> {
        let one = self.worth(1u128 << 100)[side];
        let l = amount / one * 2f64.powi(100);
        (one > 0.0 && l >= 1.0 && l < 2f64.powi(127)).then_some(l as u128)
    }
}

#[derive(Clone, Debug)]
struct Pos {
    nft: String,
    pool: String,
    /// Free, locked for a time, locked for ever.
    liquidity: [u128; 3],
    fee_at: [U256; 2],
    kept: [u64; 2],
}

fn decode_position(d: &[u8]) -> Option<Pos> {
    if !is_kind(d, "Position") || d.len() != POSITION_BYTES {
        return None;
    }
    let wide = |o: usize| U256::from_le_slice(&d[o..o + 32]);
    Some(Pos { pool: pk(d, 8)?, nft: pk(d, 40)?, fee_at: [wide(72), wide(104)], kept: [u64_at(d, 136)?, u64_at(d, 144)?], liquidity: [u128_at(d, 152)?, u128_at(d, 168)?, u128_at(d, 184)?] })
}

impl Pos {
    fn all(&self) -> u128 {
        self.liquidity.iter().fold(0, |a, x| a.saturating_add(*x))
    }
    fn fees(&self, p: &Pool) -> [f64; 2] {
        [0, 1].map(|i| {
            let grown = p.fee_at[i].wrapping_sub(self.fee_at[i]);
            let new = U256::from(self.all()).checked_mul(grown).and_then(|x| u64::try_from(x >> 128usize).ok()).unwrap_or(0);
            self.kept[i] as f64 + new as f64
        })
    }
}

fn position_address(nft: &str) -> String {
    pda(&[b"position", &key(nft)], DAMM)
}
fn nft_address(nft: &str) -> String {
    pda(&[b"position_nft_account", &key(nft)], DAMM)
}

/// Pools with their tokens' decimals, and why a token cannot be deposited.
async fn read_pools(http: &reqwest::Client, ids: &[String]) -> Result<HashMap<String, Pool>, String> {
    let mut pools: Vec<Pool> = ids.iter().zip(soltx::read(http, ids).await?).filter_map(|(id, a)| a.filter(|x| x.0 == DAMM).and_then(|x| decode_pool(id, &x.1))).collect();
    let mints: Vec<String> = pools.iter().flat_map(|p| p.mint.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let read: HashMap<String, (String, Vec<u8>)> = mints.iter().cloned().zip(soltx::read(http, &mints).await?).filter_map(|(k, a)| Some((k, a?))).collect();
    let now = chrono::Utc::now().timestamp();
    pools.retain_mut(|p| (0..2).all(|i| {
        let Some((owner, d)) = read.get(&p.mint[i]) else { return false };
        p.dec[i] = d.get(44).copied().unwrap_or(0) as u32;
        p.prog[i] = owner.clone();
        if let Err(e) = soltx::mint_rules(owner, d, now) { p.refuse = Some(e); }
        true
    }));
    Ok(pools.into_iter().map(|p| (p.id.clone(), p)).collect())
}

pub async fn read_pool(http: &reqwest::Client, id: &str) -> Result<Pool, String> {
    read_pools(http, &[id.to_string()]).await?.remove(id).ok_or("This is not a Meteora DAMM v2 pool.".into())
}

pub async fn pool_price(http: &reqwest::Client, id: &str) -> Result<Value, String> {
    let p = read_pool(http, id).await?;
    let sym = symbols(http, &p.mint).await;
    let s = |i: usize| sym.get(&p.mint[i]).cloned().unwrap_or_else(|| short(&p.mint[i]));
    let price = p.price();
    Ok(json!({
        "chain": "Solana", "chainId": "solana", "pool": id, "dex": "Meteora DAMM v2", "pair": format!("{}-{}", s(0), s(1)),
        "token0": { "address": p.mint[0], "symbol": s(0), "decimals": p.dec[0] }, "token1": { "address": p.mint[1], "symbol": s(1), "decimals": p.dec[1] },
        "price1Per0": price, "price0Per1": if price > 0.0 { 1.0 / price } else { 0.0 }, "oneRangeForAll": true,
        "source": "Read from the pool account on Solana just now.",
    }))
}

fn row(pos: &Pos, p: &Pool, wallet: &str, sym: &HashMap<String, String>, px: &HashMap<String, f64>) -> Value {
    let s = [0, 1].map(|i| sym.get(&p.mint[i]).cloned().unwrap_or_else(|| short(&p.mint[i])));
    let (held, fees) = (p.worth(pos.all()), pos.fees(p));
    let usd = |x: [f64; 2]| Some(x[0] / p.unit(0) * px.get(&p.mint[0])? + x[1] / p.unit(1) * px.get(&p.mint[1])?);
    let round = |v: Option<f64>| v.map(|v| (v * 100.0).round() / 100.0);
    let two = |x: [f64; 2]| { let mut o = Map::new(); for i in 0..2 { o.insert(s[i].clone(), sig(x[i] / p.unit(i))); } o };
    let k = p.unit(0) / p.unit(1);
    let mut v = json!({
        "chain": "Solana", "chainId": "solana", "dex": "Meteora", "poolKind": "DAMM v2", "pair": format!("{}-{}", s[0], s[1]), "pool": format!("solana:{}", p.id), "token0": p.mint[0], "token1": p.mint[1],
        "tokenId": pos.nft, "positionManager": DAMM, "heldBy": "wallet", "owner": wallet, "inRange": pos.all() > 0 && p.now >= p.lo && p.now <= p.hi,
        "price": crate::positions::price_json(p.price(), (!p.all_prices()).then(|| (p.lo * p.lo * k, p.hi * p.hi * k)), None, format!("{} per {}", s[1], s[0])),
        "amounts": two(held), "uncollectedFees": two(fees), "valueUsd": round(usd(held)), "uncollectedFeesUsd": round(usd(fees)), "closed": pos.all() == 0,
    });
    let locked = pos.liquidity[1].saturating_add(pos.liquidity[2]);
    if locked > 0 {
        v["lockedPct"] = sig(locked as f64 / pos.all() as f64 * 100.0);
    }
    v
}

/// The DAMM v2 positions among a wallet's NFTs.
async fn find(http: &reqwest::Client, nfts: &[String]) -> Result<Vec<(Pos, Pool)>, String> {
    if nfts.is_empty() {
        return Ok(vec![]);
    }
    let keys: Vec<String> = nfts.iter().map(|n| position_address(n)).collect();
    let list: Vec<Pos> = soltx::read(http, &keys).await?.into_iter().flatten().filter(|x| x.0 == DAMM).filter_map(|x| decode_position(&x.1)).collect();
    if list.is_empty() {
        return Ok(vec![]);
    }
    let ids: Vec<String> = list.iter().map(|p| p.pool.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let pools = read_pools(http, &ids).await?;
    Ok(list.into_iter().filter_map(|p| { let pool = pools.get(&p.pool)?.clone(); Some((p, pool)) }).collect())
}

pub async fn positions(http: &reqwest::Client, wallet: &str, nfts: &[String]) -> Result<Vec<Value>, String> {
    let list = find(http, nfts).await?;
    if list.is_empty() {
        return Ok(vec![]);
    }
    let mints: Vec<String> = list.iter().flat_map(|x| x.1.mint.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let (sym, px) = symbols_prices(http, &mints).await;
    let mut rows: Vec<Value> = list.iter().map(|(p, pool)| row(p, pool, wallet, &sym, &px)).collect();
    rows.retain(|r| r["valueUsd"].is_null() || r["valueUsd"].as_f64().unwrap_or(0.0) + r["uncollectedFeesUsd"].as_f64().unwrap_or(0.0) >= 0.01);
    Ok(rows)
}

async fn one(http: &reqwest::Client, id: &str) -> Result<(Pos, Pool), String> {
    find(http, &[id.to_string()]).await?.into_iter().next().ok_or("Could not read this position right now. Try again in a moment.".into())
}

pub async fn details(http: &reqwest::Client, wallet: &str, id: &str) -> Result<Value, String> {
    let (x, own) = futures::join!(one(http, id), crate::solpos::nft_account(http, wallet, id));
    let ((pos, p), _) = (x?, own?);
    let (sym, px) = symbols_prices(http, &p.mint).await;
    let mut v = row(&pos, &p, wallet, &sym, &px);
    let mut can = actions(pos.liquidity[0], pos.fees(&p));
    if pos.liquidity[1] > 0 || pos.liquidity[2] > 0 {
        can.retain(|x| *x != "close");
        v["warnings"] = json!(["Part of this position is locked. Only the free part can be taken out."]);
    }
    v["actions"] = json!(can);
    v["note"] = json!("Read live from Solana. Build an action with build_manage_position.");
    Ok(v)
}

// ---- instructions ----

fn event_authority() -> String {
    pda(&[b"__event_authority"], DAMM)
}

/// Every call ends with the two accounts its log goes through.
fn ix(name: &str, args: &[&[u8]], mut accounts: Vec<Meta>) -> Ix {
    let mut data = disc(name);
    for a in args {
        data.extend_from_slice(a);
    }
    accounts.extend([m(&event_authority(), false, false), m(DAMM, false, false)]);
    Ix { program: DAMM.into(), accounts, data }
}

fn w(k: &str) -> Meta {
    m(k, false, true)
}
fn r(k: &str) -> Meta {
    m(k, false, false)
}

/// The accounts taking out and collecting share.
fn exit_metas(wallet: &str, p: &Pool, nft: &str, held: &str) -> Vec<Meta> {
    let user = [0, 1].map(|i| ata(wallet, &p.mint[i], &p.prog[i]));
    vec![r(AUTHORITY), w(&p.id), w(&position_address(nft)), w(&user[0]), w(&user[1]), w(&p.vault[0]), w(&p.vault[1]), r(&p.mint[0]), r(&p.mint[1]), r(held), m(wallet, true, false), r(&p.prog[0]), r(&p.prog[1])]
}

pub async fn manage(http: &reqwest::Client, a: &Map<String, Value>, wallet: &str, id: &str, action: &str, pct: f64) -> Result<Value, String> {
    let share = part(action, pct)?;
    let (x, own) = futures::join!(one(http, id), crate::solpos::nft_account(http, wallet, id));
    let ((pos, p), (held, _)) = (x?, own?);
    if action == "close" && (pos.liquidity[1] > 0 || pos.liquidity[2] > 0) {
        return Err("Part of this position is locked, so it cannot be closed. Take out the free part with remove.".into());
    }
    if action == "remove" && pos.liquidity[0] == 0 {
        return Err(if pos.all() > 0 { "This position is locked, so nothing can be taken out.".into() } else { "There is nothing left in this position.".to_string() });
    }
    let out = cut(pos.liquidity[0], share);
    let least = if out == 0 {
        [0, 0]
    } else if p.compounds {
        p.worth(out).map(|x| (x * (1.0 - slippage(a) as f64 / 10_000.0) - 1.0).max(0.0) as u64)
    } else {
        at_least(out as f64 / 2f64.powi(64), p.now, p.lo, p.hi, slippage(a))
    };
    let mut calls = Vec::new();
    if out > 0 {
        calls.push(ix("remove_liquidity", &[&out.to_le_bytes(), &least[0].to_le_bytes(), &least[1].to_le_bytes()], exit_metas(wallet, &p, id, &held)));
    }
    calls.push(ix("claim_position_fee", &[], exit_metas(wallet, &p, id, &held)));
    let mints: Vec<String> = p.mint.iter().cloned().chain(p.rewards.iter().flatten().map(|x| x.0.clone())).collect();
    let (names, extra) = futures::join!(symbols_prices(http, &mints), async { if mints.len() > 2 { soltx::read(http, &mints[2..]).await } else { Ok(vec![]) } });
    let name = |k: &String| names.0.get(k).cloned().unwrap_or_else(|| short(k));
    let (mine, fees) = (p.worth(out), pos.fees(&p));
    let mut coins: Vec<Coin> = (0..2).map(|i| Coin { mint: p.mint[i].clone(), prog: p.prog[i].clone(), sym: name(&p.mint[i]), unit: p.unit(i), get: mine[i] + fees[i] }).collect();
    let mut extra = extra?.into_iter();
    for (i, x) in p.rewards.iter().enumerate() {
        let Some((mint, vault)) = x else { continue };
        let (tp, d) = extra.next().flatten().ok_or("Could not read a reward token of this pool. Try again in a moment.")?;
        calls.push(ix("claim_reward", &[&[i as u8], &[0]], vec![r(AUTHORITY), w(&p.id), w(&position_address(id)), w(vault), r(mint), w(&ata(wallet, mint, &tp)), r(&held), m(wallet, true, false), r(&tp)]));
        coins.push(Coin { mint: mint.clone(), sym: name(mint), unit: 10f64.powi(d.get(44).copied().unwrap_or(0) as i32), prog: tp, get: 0.0 });
    }
    if action == "close" {
        calls.push(ix("close_position", &[], vec![w(id), w(&held), w(&p.id), w(&position_address(id)), r(AUTHORITY), w(wallet), m(wallet, true, false), r(TOKEN_2022)]));
    }
    act(http, a, Deal { wallet, id, manager: DAMM, dex: "Meteora", action, pct, coins, calls, units: 400_000 }).await
}

/// `build_add_liquidity` for a DAMM v2 pool: a new position in the pool's one range.
pub async fn build_add(http: &reqwest::Client, a: &Map<String, Value>, pool_id: &str) -> Result<Value, String> {
    let s = |k: &str| a.get(k).and_then(|v| v.as_str()).map(|x| x.trim().to_string());
    let wallet = s("wallet").filter(|w| crate::solana::is_address(w)).ok_or("wallet must be a Solana address for a Solana pool")?;
    let want = s("token").ok_or("token is required: which of the pool's two tokens the amount is in")?.to_lowercase();
    let amount: f64 = s("amount").ok_or("amount is required")?.parse().ok().filter(|x: &f64| x.is_finite() && *x > 0.0).ok_or("amount must be a plain number above zero, e.g. \"100\" or \"0.5\"")?;
    if ["minPrice", "maxPrice", "rangePct", "rangeTicks", "rangeUsd"].iter().any(|k| a.get(*k).is_some_and(|v| !v.is_null())) {
        return Err("This Meteora DAMM v2 pool has one range for everybody. Leave the range out.".into());
    }
    let p = read_pool(http, pool_id).await?;
    if let Some(why) = &p.refuse {
        return Err(why.clone());
    }
    if !p.open {
        return Err("This Meteora pool is closed for now.".into());
    }
    let user = [0, 1].map(|i| ata(&wallet, &p.mint[i], &p.prog[i]));
    let ((sym, px), bals, blockhash, rent, have) = futures::join!(
        symbols_prices(http, &p.mint), futures::future::join(balance(http, &wallet, &p.mint[0], &p.prog[0]), balance(http, &wallet, &p.mint[1], &p.prog[1])),
        crate::solana::latest_blockhash(http), rent_per_byte(http), soltx::read(http, &user),
    );
    let (bals, have) = ([bals.0, bals.1], have?);
    let off = match (px.get(&p.mint[0]), px.get(&p.mint[1])) {
        (Some(x), Some(y)) if *x > 0.0 && *y > 0.0 => { let r = p.price() / (x / y); (r.max(1.0 / r) - 1.0) * 100.0 }
        _ => 0.0,
    };
    if off > 10.0 {
        return Err(format!("This pool trades {off:.0}% away from the market price. A deposit there would lose money at once, so no link was made. Choose another pool."));
    }
    let syms = [0, 1].map(|i| sym.get(&p.mint[i]).cloned().unwrap_or_else(|| short(&p.mint[i])));
    let side = (0..2).find(|i| want == p.mint[*i].to_lowercase() || want == syms[*i].to_lowercase() || want == "wsol" && p.mint[*i] == SOL_MINT).ok_or_else(|| format!("token must be {} ({}) or {} ({}).", syms[0], p.mint[0], syms[1], p.mint[1]))?;
    let liquidity = p.liquidity_of(side, (amount * p.unit(side)).floor()).ok_or("At this price the pool takes only the other token, or the amount is too small.")?;
    let need = p.worth(liquidity).map(f64::ceil);
    let bps = slippage(a);
    let is_sol = |i: usize| p.mint[i] == SOL_MINT;
    let own = rent * (HEAD * 3 + POSITION_BYTES as u64 + NFT_BYTES);
    let tokens = (0..2).filter(|i| !is_sol(*i) && have[*i].is_none()).count() as u64 * rent * (HEAD + 170);
    let passing = rent * if (0..2).any(|i| is_sol(i) && have[i].is_none()) { HEAD * 2 + 165 } else { HEAD };
    let to_open = soltx::network_fee(2, 350_000) + own + tokens + passing;
    let spendable = |i: usize| if is_sol(i) { (bals[i] - to_open as f64).max(0.0) } else { bals[i] };
    // The program takes what the liquidity needs at that moment, never more than this.
    let max = [0, 1].map(|i| (need[i] * (1.0 + bps as f64 / 10_000.0)).ceil().min(spendable(i)).max(need[i]));
    let short_of: Vec<String> = (0..2).filter(|i| spendable(*i) < need[*i]).map(|i| syms[i].clone()).collect();
    let given = s("positionMint").filter(|k| crate::solana::is_address(k));
    let made = if given.is_some() { None } else {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
        Some(ed25519_dalek::SigningKey::from_bytes(&seed))
    };
    let nft = given.clone().or_else(|| made.as_ref().map(|k| bs58::encode(k.verifying_key().to_bytes()).into_string())).ok_or("no position key")?;
    let (position, held) = (position_address(&nft), nft_address(&nft));
    let mut ixs: Vec<Ix> = soltx::budget(350_000).into();
    let mut unwrap = false;
    for i in 0..2 {
        if have[i].is_none() {
            ixs.push(soltx::make_account(&wallet, &wallet, &p.mint[i], &p.prog[i]));
            unwrap |= is_sol(i);
        }
        if is_sol(i) && max[i] > 0.0 {
            ixs.extend(soltx::wrap(&wallet, max[i] as u64));
        }
    }
    ixs.push(ix("create_position", &[], vec![r(&wallet), m(&nft, true, true), w(&held), w(&p.id), w(&position), r(AUTHORITY), m(&wallet, true, true), r(TOKEN_2022), r(SYSTEM_PROGRAM)]));
    ixs.push(ix("add_liquidity", &[&liquidity.to_le_bytes(), &(max[0] as u64).to_le_bytes(), &(max[1] as u64).to_le_bytes()], vec![w(&p.id), w(&position), w(&user[0]), w(&user[1]), w(&p.vault[0]), w(&p.vault[1]), r(&p.mint[0]), r(&p.mint[1]), r(&held), m(&wallet, true, false), r(&p.prog[0]), r(&p.prog[1])]));
    if unwrap {
        ixs.push(soltx::unwrap(&wallet));
    }
    let blockhash = blockhash?;
    let (msg, signers) = soltx::message(http, &wallet, &ixs, &blockhash, None).await?;
    use ed25519_dalek::Signer;
    let sigs: Vec<(String, [u8; 64])> = made.iter().map(|k| (nft.clone(), k.sign(&msg).to_bytes())).collect();
    let tx = crate::solana::with_signatures(&msg, &signers, &sigs);
    let sim = if short_of.is_empty() {
        let watch: Vec<soltx::Watch> = (0..2).map(|i| soltx::Watch { mint: p.mint[i].clone(), symbol: syms[i].clone(), account: user[i].clone(), unit: p.unit(i) }).collect();
        soltx::dry_run(http, &tx, &wallet, &watch).await
    } else {
        json!({ "status": "skipped", "reason": format!("Wallet does not hold enough {}. Swap for it first, then build again to get a sign link.", short_of.join(" and ")) })
    };
    let pair = format!("{}-{}", syms[0], syms[1]);
    let human = |x: f64, i: usize| fmt_amt(x, p.dec[i]);
    let mut deposit = Map::new();
    for i in 0..2 {
        deposit.insert(syms[i].clone(), json!({ "address": p.mint[i], "amount": human(need[i], i), "max": human(max[i], i), "walletBalance": human(bals[i], i) }));
    }
    let k = p.unit(0) / p.unit(1);
    let mut out = json!({
        "pool": format!("solana:{}", p.id), "poolAddress": p.id, "pair": pair, "dex": "Meteora DAMM v2", "chain": "Solana", "chainId": "solana", "wallet": wallet, "deposit": deposit,
        "range": { "full": p.all_prices(), "priceLow": if p.all_prices() { Value::Null } else { sig(p.lo * p.lo * k) }, "priceHigh": if p.all_prices() { Value::Null } else { sig(p.hi * p.hi * k) }, "priceNow": sig(p.price()), "inRangeNow": p.now >= p.lo && p.now <= p.hi, "unit": format!("{} per {}", syms[1], syms[0]) },
        "slippageBps": bps, "missingTokens": short_of, "solToOpen": { "sol": to_open as f64 / 1e9, "backOnCloseSol": own as f64 / 1e9 }, "rentSol": (own + tokens) as f64 / 1e9, "position": nft,
        "steps": [format!("Open the {pair} position on Meteora and deposit {} {} and {} {}", human(need[0], 0), syms[0], human(need[1], 1), syms[1])], "simulation": sim,
        "transaction": { "encoding": "base64", "format": "v0", "signer": wallet, "data": tx, "recentBlockhash": blockhash, "signedBy": if given.is_some() { json!([]) } else { json!([nft]) }, "stillToSign": if given.is_some() { json!([wallet, nft]) } else { json!([wallet]) },
            "expires": "About 60 to 90 seconds after it was built: sign and send right away, or build again." },
        "afterwards": "The position belongs to the wallet. wallet_positions shows it with its fees; build_manage_position collects, takes out and closes.",
        "notes": ["One transaction. This pool has one range for everybody, so there is none to choose.", "Impermanent loss applies to non-stable pairs.", "Nothing was signed or sent. Not financial advice."],
    });
    if off > 3.0 {
        out["warnings"] = json!([format!("This pool trades {off:.1}% away from the market price, which can cost you part of the deposit.")]);
    }
    let mut args = a.clone();
    args.insert("pool".into(), json!(format!("solana:{}", p.id)));
    args.remove("positionMint");
    Ok(soltx::finish(out, &format!("Add liquidity to {pair}"), &wallet, vec![(format!("Open the {pair} position"), Value::Object(args))], "build_add_liquidity"))
}

#[cfg(test)]
#[path = "damm/tests.rs"]
mod tests;
