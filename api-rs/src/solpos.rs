//! What BTB does with an open position on a Solana exchange: collect, take out a part, close. One transaction each, built
//! here for Orca, Raydium and Meteora DAMM v2 (Meteora's price bins are in `meteora`). Every one is dry run first.
//!
//! Orca: accounts from its program source (orca-so/whirlpools, programs/whirlpool/src/instructions). Raydium: from its
//! published IDL and source (raydium-io/raydium-clmm, decrease_liquidity.rs): a decrease of nothing collects the fees,
//! and every reward the pool has must be named.

use crate::rangeyield::sol::{array_address, array_start, Kind};
use crate::solana::{ata, key, m, pda, rpc, Ix, SOL_MINT, SYSTEM_PROGRAM, TOKEN_2022, TOKEN_PROGRAM};
use crate::soldex::{disc, pk, sig, sqrt_at, symbols_prices, u128_at, u64_at, Found};
use crate::soltx::{self, MEMO};
use serde_json::{json, Map, Value};

const NONE: &str = "11111111111111111111111111111111";

/// A token the wallet gets from an action.
pub struct Coin {
    pub mint: String,
    pub prog: String,
    pub sym: String,
    pub unit: f64,
    /// In smallest units, as far as it is known before the dry run.
    pub get: f64,
}

/// One action, ready to be put into a transaction.
pub struct Deal<'a> {
    pub wallet: &'a str,
    pub id: &'a str,
    pub manager: &'a str,
    pub dex: &'a str,
    pub action: &'a str,
    pub pct: f64,
    /// The pool's two tokens first, then rewards.
    pub coins: Vec<Coin>,
    pub calls: Vec<Ix>,
    pub units: u32,
}

/// The share of the liquidity an action takes out.
pub fn part(action: &str, pct: f64) -> Result<f64, String> {
    match action {
        "collect" => Ok(0.0),
        "close" => Ok(1.0),
        "remove" if pct > 0.0 && pct <= 100.0 => Ok(pct / 100.0),
        "remove" => Err("percent must be above 0 and at most 100".into()),
        _ => Err("A position on Solana takes collect, remove or close.".into()),
    }
}

/// That share of `liquidity`, exact when it is all of it.
pub fn cut(liquidity: u128, share: f64) -> u128 {
    if share >= 1.0 { liquidity } else { let bps = (share * 10_000.0).round() as u128; liquidity / 10_000 * bps + liquidity % 10_000 * bps / 10_000 }
}

/// The least of each token an exit accepts: what the liquidity is worth at a price `bps` lower or higher, whichever is less.
pub fn at_least(liquidity: f64, sqrt: f64, lo: f64, hi: f64, bps: u64) -> [u64; 2] {
    let k = (1.0 + bps as f64 / 10_000.0).sqrt();
    let (a, b) = (crate::soldex::amounts(liquidity, sqrt / k, lo, hi), crate::soldex::amounts(liquidity, sqrt * k, lo, hi));
    [(a.0.min(b.0) - 1.0).max(0.0) as u64, (a.1.min(b.1) - 1.0).max(0.0) as u64]
}

pub fn slippage(a: &Map<String, Value>) -> u64 {
    a.get("slippageBps").and_then(|v| v.as_u64()).map_or(100, |b| b.clamp(1, 3000))
}

/// The wallet's account that holds a position's NFT, with its token program.
pub async fn nft_account(http: &reqwest::Client, wallet: &str, mint: &str) -> Result<(String, String), String> {
    let ask = || rpc(http, "getTokenAccountsByOwner", json!([wallet, { "mint": mint }, { "encoding": "jsonParsed" }]));
    let r = match ask().await {
        Ok(r) => r,
        Err(_) => {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            ask().await.map_err(|_| "Solana did not answer right now. Try again in a moment.")?
        }
    };
    let x = r["value"].as_array().into_iter().flatten().find(|x| x["account"]["data"]["parsed"]["info"]["tokenAmount"]["amount"] == "1").ok_or("This position does not belong to this wallet.")?;
    if x["account"]["data"]["parsed"]["info"]["state"] == "frozen" {
        return Err("This position is locked, so it cannot be changed here.".into());
    }
    Ok((x["pubkey"].as_str().unwrap_or("").to_string(), x["account"]["owner"].as_str().unwrap_or("").to_string()))
}

/// Puts a deal into one transaction, runs it and answers as `build_manage_position` does everywhere.
pub async fn act(http: &reqwest::Client, a: &Map<String, Value>, mut d: Deal<'_>) -> Result<Value, String> {
    let accts: Vec<String> = d.coins.iter().map(|c| ata(d.wallet, &c.mint, &c.prog)).collect();
    let (have, blockhash) = futures::join!(soltx::read(http, &accts), crate::solana::latest_blockhash(http));
    let (have, blockhash) = (have?, blockhash?);
    let mut ixs: Vec<Ix> = soltx::budget(d.units).into();
    let mut unwrap = false;
    let mut seen = std::collections::BTreeSet::new();
    for (i, c) in d.coins.iter().enumerate() {
        if have[i].is_none() && seen.insert(accts[i].clone()) {
            ixs.push(soltx::make_account(d.wallet, d.wallet, &c.mint, &c.prog));
            unwrap |= c.mint == SOL_MINT;
        }
    }
    ixs.append(&mut d.calls);
    if unwrap {
        ixs.push(soltx::unwrap(d.wallet));
    }
    let (msg, signers) = soltx::message(http, d.wallet, &ixs, &blockhash, None).await?;
    let tx = crate::solana::with_signatures(&msg, &signers, &[]);
    let mut watch: Vec<soltx::Watch> = Vec::new();
    for (c, acct) in d.coins.iter().zip(&accts) {
        if !watch.iter().any(|w| w.account == *acct) {
            watch.push(soltx::Watch { mint: c.mint.clone(), symbol: c.sym.clone(), account: acct.clone(), unit: c.unit });
        }
    }
    let sim = soltx::dry_run(http, &tx, d.wallet, &watch).await;
    let moved = |mint: &str| -> f64 { sim["changes"].as_array().into_iter().flatten().filter(|x| x["address"] == mint).filter_map(|x| x["amount"].as_f64()).sum() };
    if d.action == "collect" && sim["status"] == "passed" && d.coins.iter().all(|c| c.get < 1.0 && moved(&c.mint) <= 0.0) {
        return Err("There is nothing to collect in this position yet.".into());
    }
    // Closing gives back the rent of the position's accounts.
    let back = if d.action == "close" { moved(SOL_MINT) - d.coins.iter().filter(|c| c.mint == SOL_MINT).map(|c| c.get / c.unit).sum::<f64>() } else { 0.0 };
    let mut receive = Map::new();
    for (i, c) in d.coins.iter().enumerate() {
        // A reward is known from the dry run only.
        let got = if i < 2 { c.get / c.unit } else { moved(&c.mint) };
        if i < 2 || got > 0.0 && !d.coins[..2].iter().any(|x| x.mint == c.mint) {
            receive.insert(c.sym.clone(), sig(got));
        }
    }
    let pair = format!("{}-{}", d.coins[0].sym, d.coins[1].sym);
    let title = match d.action { "collect" => format!("Collect fees from {pair}"), "remove" if d.pct < 100.0 => format!("Take {}% out of {pair}", sig(d.pct)), "remove" => format!("Take all out of {pair}"), _ => format!("Close {pair}") };
    let mut args = json!({ "chain": "solana", "wallet": d.wallet, "tokenId": d.id, "positionManager": d.manager, "action": d.action });
    if d.action == "remove" {
        args["percent"] = json!(d.pct);
    }
    if let Some(s) = a.get("slippageBps") {
        args["slippageBps"] = s.clone();
    }
    let mut out = json!({
        "chain": "Solana", "chainId": "solana", "wallet": d.wallet, "action": d.action, "pair": pair, "dex": d.dex, "tokenId": d.id, "positionManager": d.manager, "heldBy": "wallet",
        "receive": receive, "receiveAs": "native", "steps": [title.clone()], "warnings": [], "simulation": sim, "slippageBps": slippage(a),
        "transaction": { "encoding": "base64", "format": "v0", "signer": d.wallet, "data": tx, "recentBlockhash": blockhash, "part": Value::Null,
            "expires": "About 60 to 90 seconds after it was built: sign and send right away, or build again." },
        "notes": ["One transaction. Fees and rewards earned so far come with it.", "SOL arrives as SOL unless the wallet keeps a wrapped SOL account.", "Nothing was signed or sent. Not financial advice."],
    });
    if back > 0.0005 && back < 0.2 {
        out["rentBackSol"] = sig(back);
    }
    Ok(soltx::finish(out, &title, d.wallet, vec![(title.clone(), args)], "build_manage_position"))
}

/// What can be done with a position that holds `liquidity` and has earned `fees` (smallest units).
pub fn actions(liquidity: u128, fees: [f64; 2]) -> Vec<&'static str> {
    let mut l = Vec::new();
    if fees.iter().any(|x| *x >= 1.0) { l.push("collect"); }
    if liquidity > 0 { l.push("remove"); }
    l.push("close");
    l
}

/// The rewards a pool pays: (index, mint, vault).
fn rewards(kind: Kind, d: &[u8]) -> Vec<(usize, String, String)> {
    (0..3).filter_map(|i| {
        let o = match kind { Kind::Orca => 269 + i * 128, Kind::Raydium => 397 + i * 169 + 57 };
        let mint = pk(d, o).filter(|x| x != NONE)?;
        Some((i, mint, pk(d, o + 32)?))
    }).collect()
}

/// Whether a position may have some of reward `i`: kept already, or the pool's counter moved since.
fn earned(kind: Kind, pool: &[u8], pos: &[u8], i: usize) -> bool {
    let (now, at) = match kind { Kind::Orca => (269 + i * 128 + 112, 144 + i * 24), Kind::Raydium => (397 + i * 169 + 153, 145 + i * 24) };
    u64_at(pos, at + 16) != Some(0) || u128_at(pool, now) != Some(0)
}

/// The calls of one action on Orca. `rewards`: index, mint, vault, token program.
fn orca(f: &Found, wallet: &str, nft: &(String, String), action: &str, liquidity: u128, least: [u64; 2], rewards: &[(usize, String, String, String)]) -> Vec<Ix> {
    let (p, prog) = (&f.pool, crate::rangeyield::sol::ORCA);
    let (w, r) = (|k: &str| m(k, false, true), |k: &str| m(k, false, false));
    let pos = pda(&[b"position", &key(&f.pos.nft)], prog);
    let user = [0, 1].map(|i| ata(wallet, &p.mint[i], &p.prog[i]));
    let edge = [f.pos.lower, f.pos.upper].map(|t| array_address(Kind::Orca, &p.id, array_start(Kind::Orca, t as i64, p.spacing as i64)).unwrap_or_default());
    let ix = |name: &str, args: &[&[u8]], accounts| { let mut data = disc(name); for a in args { data.extend_from_slice(a); } Ix { program: prog.into(), accounts, data } };
    let mut l = Vec::new();
    if liquidity > 0 {
        l.push(ix("decrease_liquidity_v2", &[&liquidity.to_le_bytes(), &least[0].to_le_bytes(), &least[1].to_le_bytes(), &[0]], vec![w(&p.id), r(&p.prog[0]), r(&p.prog[1]), r(MEMO), m(wallet, true, false), w(&pos), r(&nft.0), r(&p.mint[0]), r(&p.mint[1]), w(&user[0]), w(&user[1]), w(&p.vault[0]), w(&p.vault[1]), w(&edge[0]), w(&edge[1])]));
    } else if f.pos.liquidity > 0 {
        l.push(ix("update_fees_and_rewards", &[], vec![w(&p.id), w(&pos), r(&edge[0]), r(&edge[1])]));
    }
    l.push(ix("collect_fees_v2", &[&[0]], vec![r(&p.id), m(wallet, true, false), w(&pos), r(&nft.0), r(&p.mint[0]), r(&p.mint[1]), w(&user[0]), w(&p.vault[0]), w(&user[1]), w(&p.vault[1]), r(&p.prog[0]), r(&p.prog[1]), r(MEMO)]));
    for (i, mint, vault, tp) in rewards {
        l.push(ix("collect_reward_v2", &[&[*i as u8], &[0]], vec![r(&p.id), m(wallet, true, false), w(&pos), r(&nft.0), w(&ata(wallet, mint, tp)), r(mint), w(vault), r(tp), r(MEMO)]));
    }
    if action == "close" {
        let name = if nft.1 == TOKEN_2022 { "close_position_with_token_extensions" } else { "close_position" };
        l.push(ix(name, &[], vec![m(wallet, true, false), w(wallet), w(&pos), w(&f.pos.nft), w(&nft.0), r(&nft.1)]));
    }
    l
}

/// The calls of one action on Raydium.
fn raydium(f: &Found, wallet: &str, nft: &(String, String), action: &str, liquidity: u128, least: [u64; 2], rewards: &[(usize, String, String, String)]) -> Vec<Ix> {
    let (p, prog) = (&f.pool, crate::rangeyield::sol::RAYDIUM);
    let (w, r) = (|k: &str| m(k, false, true), |k: &str| m(k, false, false));
    let pos = pda(&[b"position", &key(&f.pos.nft)], prog);
    let user = [0, 1].map(|i| ata(wallet, &p.mint[i], &p.prog[i]));
    let edge = [f.pos.lower, f.pos.upper].map(|t| array_address(Kind::Raydium, &p.id, array_start(Kind::Raydium, t as i64, p.spacing as i64)).unwrap_or_default());
    let old = pda(&[b"position", &key(&p.id), &f.pos.lower.to_be_bytes(), &f.pos.upper.to_be_bytes()], prog);
    let mut data = disc("decrease_liquidity_v2");
    data.extend_from_slice(&liquidity.to_le_bytes());
    data.extend_from_slice(&least[0].to_le_bytes());
    data.extend_from_slice(&least[1].to_le_bytes());
    let mut accounts = vec![m(wallet, true, false), r(&nft.0), w(&pos), w(&p.id), r(&old), w(&p.vault[0]), w(&p.vault[1]), w(&edge[0]), w(&edge[1]), w(&user[0]), w(&user[1]), r(TOKEN_PROGRAM), r(TOKEN_2022), r(MEMO), r(&p.mint[0]), r(&p.mint[1])];
    accounts.push(w(&pda(&[b"pool_tick_array_bitmap_extension", &key(&p.id)], prog)));
    for (_, mint, vault, tp) in rewards {
        accounts.extend([w(vault), w(&ata(wallet, mint, tp)), r(mint)]);
    }
    let mut l = vec![Ix { program: prog.into(), accounts, data }];
    if action == "close" {
        l.push(Ix { program: prog.into(), accounts: vec![m(wallet, true, true), w(&f.pos.nft), w(&nft.0), w(&pos), r(SYSTEM_PROGRAM), r(&nft.1)], data: disc("close_position") });
    }
    l
}

/// `build_manage_position` for an Orca or Raydium position.
pub async fn manage(http: &reqwest::Client, a: &Map<String, Value>, wallet: &str, f: Found, action: &str, pct: f64) -> Result<Value, String> {
    let share = part(action, pct)?;
    let (p, kind) = (&f.pool, f.pos.kind);
    if action == "remove" && f.pos.liquidity == 0 {
        return Err("There is nothing left in this position.".into());
    }
    let prog = crate::soldex::program(kind);
    let keys = [p.id.clone(), pda(&[b"position", &key(&f.pos.nft)], prog)];
    let (nft, raw) = futures::join!(nft_account(http, wallet, &f.pos.nft), soltx::read(http, &keys));
    let (nft, raw) = (nft?, raw?);
    let (Some((_, pool)), Some((_, pos))) = (&raw[0], &raw[1]) else { return Err("Could not read this position right now. Try again in a moment.".into()) };
    // Raydium wants every reward the pool has; on Orca only those that may have earned something.
    let list: Vec<_> = rewards(kind, pool).into_iter().filter(|r| kind == Kind::Raydium || earned(kind, pool, pos, r.0)).collect();
    let mints: Vec<String> = list.iter().map(|r| r.1.clone()).collect();
    let (owners, (sym, _)) = futures::join!(async { if mints.is_empty() { Ok(vec![]) } else { soltx::read(http, &mints).await } }, async { if mints.is_empty() { Default::default() } else { symbols_prices(http, &mints).await } });
    let mut coins: Vec<Coin> = (0..2).map(|i| Coin { mint: p.mint[i].clone(), prog: p.prog[i].clone(), sym: f.sym[i].clone(), unit: 10f64.powi(p.dec[i] as i32), get: f.held[i] * share + f.fees[i] }).collect();
    let mut pay = Vec::new();
    for ((i, mint, vault), o) in list.into_iter().zip(owners?) {
        let (tp, d) = o.ok_or("Could not read a reward token of this pool. Try again in a moment.")?;
        coins.push(Coin { sym: sym.get(&mint).cloned().unwrap_or_else(|| crate::soldex::short(&mint)), unit: 10f64.powi(d.get(44).copied().unwrap_or(0) as i32), mint: mint.clone(), prog: tp.clone(), get: 0.0 });
        pay.push((i, mint, vault, tp));
    }
    let out = cut(f.pos.liquidity, share);
    let least = if out == 0 { [0, 0] } else { at_least(out as f64, p.sqrt as f64 / 2f64.powi(64), sqrt_at(f.pos.lower), sqrt_at(f.pos.upper), slippage(a)) };
    let calls = match kind { Kind::Orca => orca(&f, wallet, &nft, action, out, least, &pay), Kind::Raydium => raydium(&f, wallet, &nft, action, out, least, &pay) };
    act(http, a, Deal { wallet, id: &f.pos.nft, manager: prog, dex: crate::soldex::dex_name(kind), action, pct, coins, calls, units: 450_000 }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_of_a_position() {
        assert_eq!((part("collect", 0.0), part("close", 0.0), part("remove", 50.0)), (Ok(0.0), Ok(1.0), Ok(0.5)));
        assert!(part("remove", 0.0).is_err() && part("remove", 101.0).is_err() && part("increase", 5.0).is_err());
        assert_eq!((cut(1_000_001, 0.5), cut(u128::MAX, 1.0), cut(u128::MAX, 0.25), cut(7, 0.0)), (500_000, u128::MAX, u128::MAX / 4, 0));
        assert_eq!(cut(3, 0.0001), 0);
    }

    #[test]
    fn an_exit_has_a_floor() {
        // Price 1, range from a quarter to four: both tokens, one of them less at either side.
        let now = crate::soldex::amounts(1e9, 1.0, 0.5, 2.0);
        let l = at_least(1e9, 1.0, 0.5, 2.0, 100);
        assert!((l[0] as f64) < now.0 && l[0] as f64 > now.0 * 0.98 && (l[1] as f64) < now.1 && l[1] as f64 > now.1 * 0.98, "{l:?} {now:?}");
        // Out of range on one side: nothing is asked of the token that is not there.
        assert_eq!(at_least(1e9, 3.0, 0.5, 2.0, 100)[0], 0);
        assert_eq!(slippage(&Map::new()), 100);
        assert_eq!(actions(0, [0.0, 0.0]), ["close"]);
        assert_eq!(actions(5, [0.0, 3.0]), ["collect", "remove", "close"]);
    }
}
