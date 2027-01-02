//! BTB's own products on Ethereum, ready to sign: Bear NFT mint, stake, unstake and claim; BTB to BTBB and back;
//! BTB to the trading wrapper and back; FLIP up and down. Nothing signs or sends; each build has a dry run and a
//! sign link.

use crate::launchpads::{call, calldata, eth, selector, tx, word, T};
use crate::signlink::with_sign_link;
use serde_json::{json, Value};

const CHAIN: i64 = 1;
pub const BTB: &str = "0x88888888c90CD71B35830daBFD24743DbC135B51";
pub const BTBB: &str = "0x88888880d5Ca13018D2dC11e2e4744BD91a5656f";
pub const BEAR: &str = "0x88888888aBa934ceA0b4f0000FeA62F1397D02A0";
pub const STAKING: &str = "0x8888888Faf81E6a98deb2B90A05B46b6E903e927";
pub const WRAPPER: &str = "0x88888805E7e3d5c7FB002AD98f08250E79c298dC";
pub const FLIP: &str = "0x8888889C878a0aE26033799517461af33a8E50a0";
const USDC: &str = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";
const MAX_IDS: usize = 200;
/// Bears minted in one transaction. Each takes about 116,000 gas and Ethereum refuses a transaction over 16,777,216, so
/// more go in further transactions (staking or unstaking 200 fits in one).
const MINT_TX: u128 = 100;

fn mint_parts(n: u128) -> Vec<u128> {
    (0..n.div_ceil(MINT_TX)).map(|i| (n - i * MINT_TX).min(MINT_TX)).collect()
}

fn q(sig: &str, args: &[T]) -> String {
    calldata(sig, args)
}
async fn u(http: &reqwest::Client, to: &str, sig: &str, args: Vec<T>) -> u128 {
    call(http, CHAIN, to, &q(sig, &args)).await.map(|b| word(&b, 0)).unwrap_or(0)
}
fn units(raw: u128, dec: usize) -> String {
    crate::lite::format_units(&raw.to_string(), dec)
}
fn parse(amount: &str, dec: u32) -> Result<u128, String> {
    crate::swap::to_base_units(amount, dec).parse::<u128>().map_err(|_| "amount is not a number".to_string())
}

/// What the staking contract had credited to one staked Bear up to a block (BTBB, before the 1% claim fee), with the
/// block's time. Fees not collected yet count too, so the difference between two blocks is exactly what one Bear earned.
#[derive(Clone, Copy)]
struct Credit {
    at: f64,
    per_bear: f64,
    staked: f64,
    /// Of that, what still waits in fees since the last collection.
    waiting: f64,
}

async fn credit(http: &reqwest::Client, block: Option<u64>) -> Option<Credit> {
    let sel = |sig: &str| crate::launchpads::unhex(&selector(sig));
    let calls = [
        (crate::positions::MULTICALL3.to_string(), sel("getCurrentBlockTimestamp()")),
        (STAKING.to_string(), sel("getStats()")),
        (STAKING.to_string(), sel("accRewardPerNFT()")),
    ];
    let out = crate::positions::mc_at(http, CHAIN, &calls, block).await;
    // Read as f64: the per Bear counter is scaled by 1e18 twice and does not fit in 128 bits.
    let num = |i: usize, w: usize| out.get(i)?.as_ref()?.get(w * 32..w * 32 + 32).map(|b| b.iter().fold(0.0, |a, x| a * 256.0 + f64::from(*x)));
    let (at, staked, pending, acc) = (num(0, 0)?, num(1, 0)?, num(1, 2)?, num(2, 0)?);
    (at > 0.0 && staked > 0.0).then(|| Credit { at, per_bear: acc / 1e36 + pending / 1e18 / staked, staked, waiting: pending / 1e18 / staked })
}

/// BTBB one staked Bear earned a day between two reads, after the 1% fee a claim pays.
fn per_day(then: Credit, now: Credit) -> Option<f64> {
    let days = (now.at - then.at) / 86_400.0;
    (days > 0.5).then(|| ((now.per_bear - then.per_bear) / days * 0.99).max(0.0))
}

/// Now, a day ago and a week ago, read again at most every five minutes.
async fn credits(http: &reqwest::Client) -> Option<[Credit; 3]> {
    static LAST: tokio::sync::Mutex<Option<(std::time::Instant, [Credit; 3])>> = tokio::sync::Mutex::const_new(None);
    let mut last = LAST.lock().await;
    if let Some((t, c)) = *last && t.elapsed().as_secs() < 300 {
        return Some(c);
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] });
    let v = crate::rpcpool::post(http, CHAIN, &body, std::time::Duration::from_secs(7)).await.ok()?;
    let head = u64::from_str_radix(v["result"].as_str()?.trim_start_matches("0x"), 16).ok()?;
    // 7,200 blocks of 12 seconds make a day; the blocks' own times correct for missed ones.
    let (now, day, week) = futures::join!(credit(http, None), credit(http, Some(head.checked_sub(7_200)?)), credit(http, Some(head.checked_sub(50_400)?)));
    let c = [now?, day?, week?];
    *last = Some((std::time::Instant::now(), c));
    Some(c)
}

/// What staking pays against what a Bear costs, both at today's prices. None when the chain or a price did not answer.
async fn bear_earnings(http: &reqwest::Client, bear_wei: u128, count: u64) -> Option<Value> {
    const WETH: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";
    let (c, btb) = futures::join!(credits(http), btb_price(http));
    let ([now, day, week], btb) = (c?, btb.filter(|p| *p > 0.0)?);
    let eth_usd = crate::prices::usd_of(&[(CHAIN, WETH.into())]).into_values().next().filter(|p| *p > 0.0)?;
    let cost = bear_wei as f64 / 1e18 * eth_usd;
    if cost <= 0.0 {
        return None;
    }
    let (d1, d7) = (per_day(day, now)?, per_day(week, now)?);
    let apr = |btbb: f64| (btbb * btb * 365.0 / cost * 1000.0).round() / 10.0;
    let small = |x: f64| (x * 1e6).round() / 1e6;
    // Whoever joins shares the same fees with one more: what it would pay after `count` new Bears are staked.
    let joined = d7 * now.staked / (now.staked + count as f64);
    Some(json!({
        "bearCostEth": eth(bear_wei), "bearCostUsd": (cost * 100.0).round() / 100.0, "btbUsd": btb, "ethUsd": (eth_usd * 100.0).round() / 100.0,
        "last24h": { "btbbPerBear": d1.round(), "usdPerBear": small(d1 * btb), "aprPct": apr(d1) },
        "last7dPerDay": { "btbbPerBear": d7.round(), "usdPerBear": small(d7 * btb), "aprPct": apr(d7) },
        "waitingPerStakedBear": { "btbb": (now.waiting * 0.99).round(), "usd": small(now.waiting * 0.99 * btb), "basis": "built up for each Bear staked all along since fees were last collected; a Bear staked today does not share in it" },
        "ifYouStake": { "bears": count, "usdPerDay": small(joined * btb * count as f64), "aprPct": apr(joined), "basis": "the last 7 days' pace, shared with your Bears too" },
        "basis": "What the staking contract credited to one staked Bear between two blocks, less the 1% claim fee, at today's BTB price, against today's mint price without the network fee. Rewards follow BTBB trading and change every day.",
    }))
}

/// The wallet's Bear position: NFTs held and staked, rewards waiting (after the 1% BTBB fee), the pool's estimate.
pub async fn bear_status(http: &reqwest::Client, wallet: &str, count: u64) -> Value {
    let count = count.clamp(1, MAX_IDS as u64);
    let wa = [T::Addr(wallet.into())];
    let stats_q = format!("0x{}", selector("getStats()"));
    let (held, staked, pending, price, left, cost, btbb, stats) = futures::join!(
        u(http, BEAR, "balanceOf(address)", wa.to_vec()),
        u(http, STAKING, "stakedCountOf(address)", wa.to_vec()),
        u(http, STAKING, "pendingRewardsNet(address)", wa.to_vec()),
        u(http, BEAR, "pricePerNFT()", vec![]),
        u(http, BEAR, "remainingSupply()", vec![]),
        u(http, BEAR, "getPrice(uint256)", vec![T::U(count as u128)]),
        u(http, BTBB, "balanceOf(address)", wa.to_vec()),
        call(http, CHAIN, STAKING, &stats_q),
    );
    let stats = stats.unwrap_or_default();
    let earnings = bear_earnings(http, price, count).await;
    // The contract's "last 24h" counter (word 3) restarts only when fees are collected, and that collection can hold many
    // days of fees: a rough guide, never a promise. The total paid so far (word 1) is exact.
    let staked_total = word(&stats, 0).max(1) as f64;
    let per_nft_year = word(&stats, 3) as f64 / 1e18 * 365.0 / staked_total;
    json!({
        "wallet": wallet, "bearsInWallet": held, "bearsStaked": staked, "claimableBtbb": units(pending, 18), "btbbInWallet": units(btbb, 18),
        "pool": { "totalStaked": word(&stats, 0), "btbbPaidTotal": units(word(&stats, 1), 18), "btbbPerBearPerYear": earnings.as_ref().and_then(|e| e["last7dPerDay"]["btbbPerBear"].as_f64()).map_or(per_nft_year, |d| d * 365.0).round(), "btbbPerBearPerYearBasis": if earnings.is_some() { "the last 7 days' pace, times 365" } else { "a rough guide only: the contract's recent rewards counter times 365, split over the Bears staked now. The counter can hold more than a day of fees, or be days old" }, "btbbLast24h": earnings.as_ref().and_then(|e| e["last24h"]["btbbPerBear"].as_f64()).map_or_else(|| units(word(&stats, 3), 18), |d| format!("{}", (d / 0.99 * word(&stats, 0) as f64).round())) },
        "earnings": earnings,
        "mint": { "priceEth": eth(price), "remaining": left, "count": count, "costEth": eth(if cost == 0 { price * count as u128 } else { cost }) },
        "how": "Every BTBB transfer pays 1%, and all of it goes to staked Bears. Claims pay BTBB less its 1% fee; redeem BTBB 1:1 for BTB. Staked Bears share one pool: unstaking returns the Bears staked last, which may not be the ones you put in.",
    })
}

async fn finish(http: &reqwest::Client, wallet: &str, title: &str, steps: Vec<(String, String, u128, String)>, extra: Value) -> Value {
    // Every step dry run in order, each on the state the one before leaves.
    let plan: Vec<crate::sim::Step> = steps.iter().map(|(to, data, value, _)| crate::sim::Step { to, data, value: *value }).collect();
    let sim = crate::sim::summary(&crate::sim::steps(http, CHAIN, wallet, &plan).await);
    let txs: Vec<Value> = steps.iter().enumerate().map(|(i, (to, data, value, label))| { let mut t = tx(CHAIN, wallet, to, data, *value, label); t["step"] = json!(i + 1); t }).collect();
    let mut r = json!({ "chainId": CHAIN, "simulation": sim, "transactions": txs });
    if let (Some(m), Some(e)) = (r.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            m.insert(k.clone(), v.clone());
        }
    }
    let sims: Vec<Option<Value>> = (0..steps.len()).map(|i| (i + 1 == steps.len()).then(|| r["simulation"].clone())).collect();
    with_sign_link(r, title, wallet, &sims, None)
}

async fn approve_if(http: &reqwest::Client, token: &str, wallet: &str, spender: &str, amount: u128, label: &str) -> Option<(String, String, u128, String)> {
    let have = u(http, token, "allowance(address,address)", vec![T::Addr(wallet.into()), T::Addr(spender.into())]).await;
    (have < amount).then(|| (token.to_string(), q("approve(address,uint256)", &[T::Addr(spender.into()), T::U(amount)]), 0, label.to_string()))
}

pub async fn build(http: &reqwest::Client, wallet: &str, action: &str, count: Option<u64>, amount: Option<String>) -> Result<Value, String> {
    let w = || T::Addr(wallet.into());
    match action {
        "bear_status" => Ok(bear_status(http, wallet, count.unwrap_or(1)).await),
        "bear_mint" => {
            let asked = count.unwrap_or(1).max(1);
            let n = asked.min(MAX_IDS as u64) as u128;
            let (total, max_sup, price_n, price_one) = futures::join!(
                u(http, BEAR, "totalSupply()", vec![]),
                u(http, BEAR, "MAX_SUPPLY()", vec![]),
                u(http, BEAR, "getPrice(uint256)", vec![T::U(n)]),
                u(http, BEAR, "pricePerNFT()", vec![])
            );
            if max_sup > 0 && total >= max_sup {
                return Err("All BTB Bears have been minted (0 remaining).".into());
            }
            let price = if price_n == 0 { price_one * n } else { price_n };
            if price == 0 {
                return Err("BTB Bear minting is currently closed (0 remaining or price unavailable).".into());
            }
            let bears = |k: u128| format!("Mint {k} BTB Bear{}", if k > 1 { "s" } else { "" });
            let parts = mint_parts(n);
            let prices = futures::future::join_all(parts.iter().map(|k| u(http, BEAR, "getPrice(uint256)", vec![T::U(*k)]))).await;
            let steps: Vec<_> = parts.iter().zip(prices).map(|(k, p)| {
                let p = if p == 0 { price_one * k } else { p };
                (BEAR.to_string(), q("buyNFT(uint256)", &[T::U(*k)]), p, format!("{} for {} ETH", bears(*k), eth(p)))
            }).collect();
            let price: u128 = steps.iter().map(|x| x.2).sum();
            let label = format!("{} for {} ETH", bears(n), eth(price));
            Ok(finish(http, wallet, &label, steps, json!({ "action": "bear_mint", "oneByOne": parts.len() > 1, "bears": n as u64, "costEth": eth(price), "xp": "1,000 XP per Bear on btb.finance", "next": "Stake them with action bear_stake to earn BTBB.", "capped": (asked > MAX_IDS as u64).then(|| format!("You asked for {asked}; one link mints at most {MAX_IDS}, so this builds {MAX_IDS}.")) })).await)
        }
        "bear_stake" => {
            let held = u(http, BEAR, "balanceOf(address)", vec![w()]).await as usize;
            if held == 0 {
                return Err("This wallet holds no BTB Bears on Ethereum. Mint with action bear_mint.".into());
            }
            let n = count.map(|c| c as usize).unwrap_or(held).min(held).min(MAX_IDS);
            let ids = futures::future::join_all((0..n).map(|i| u(http, BEAR, "tokenOfOwnerByIndex(address,uint256)", vec![w(), T::U(i as u128)]))).await;
            let approved = u(http, BEAR, "isApprovedForAll(address,address)", vec![w(), T::Addr(STAKING.into())]).await == 1;
            let mut steps = Vec::new();
            if !approved {
                steps.push((BEAR.to_string(), q("setApprovalForAll(address,bool)", &[T::Addr(STAKING.into()), T::Bool(true)]), 0, "Let Bear staking hold your Bears (once)".to_string()));
            }
            let label = format!("Stake {n} BTB Bear{}", if n > 1 { "s" } else { "" });
            steps.push((STAKING.into(), q("stake(uint256[])", &[T::Arr(ids.iter().map(|i| T::U(*i)).collect())]), 0, label.clone()));
            Ok(finish(http, wallet, &label, steps, json!({ "action": "bear_stake", "tokenIds": ids.iter().map(|i| i.to_string()).collect::<Vec<_>>() })).await)
        }
        "bear_unstake" => {
            let staked = u(http, STAKING, "stakedCountOf(address)", vec![w()]).await as u64;
            if staked == 0 {
                return Err("This wallet has no Bears staked.".into());
            }
            let n = count.unwrap_or(staked).min(staked);
            let label = format!("Unstake {n} Bear{} and claim rewards", if n > 1 { "s" } else { "" });
            Ok(finish(http, wallet, &label, vec![(STAKING.into(), q("unstake(uint256)", &[T::U(n as u128)]), 0, label.clone())], json!({ "action": "bear_unstake", "note": "You get back that many Bears from the staking pool (not necessarily the same ids), plus your rewards." })).await)
        }
        "bear_claim" => {
            let pending = u(http, STAKING, "pendingRewardsNet(address)", vec![w()]).await;
            if pending == 0 {
                return Err("No Bear rewards to claim right now.".into());
            }
            let label = format!("Claim {} BTBB from Bear staking", units(pending, 18));
            Ok(finish(http, wallet, &label, vec![(STAKING.into(), q("claim()", &[]), 0, label.clone())], json!({ "action": "bear_claim", "claimableBtbb": units(pending, 18), "next": "Redeem BTBB for BTB 1:1 with action btbb_unwrap, or hold it." })).await)
        }
        "btbb_wrap" | "btbb_unwrap" | "wrap" | "unwrap" => {
            let amt = parse(&amount.ok_or("amount is required (whole BTB, e.g. \"100\")")?, 18)?;
            let (token_in, contract, sig, label) = match action {
                "btbb_wrap" => (BTB, BTBB, "mint(uint256)", format!("Turn {} BTB into BTBB", units(amt, 18))),
                "btbb_unwrap" => (BTBB, BTBB, "redeem(uint256)", format!("Redeem {} BTBB for BTB", units(amt, 18))),
                "wrap" => (BTB, WRAPPER, "mint(uint256)", format!("Wrap {} BTB into {} BTB-POOL for trading in BTB pools", units(amt, 18), units(amt.saturating_mul(1_000_000), 18))),
                _ => (WRAPPER, WRAPPER, "burn(uint256)", format!("Unwrap {} BTB-POOL back to {} BTB", units(amt, 18), units(amt / 1_000_000, 18))),
            };
            let bal = u(http, token_in, "balanceOf(address)", vec![w()]).await;
            if bal < amt {
                let name = match token_in { BTB => "BTB", BTBB => "BTBB", _ => "BTB pool tokens" };
                return Err(format!("Not enough {name}: this needs {} and the wallet holds {} on Ethereum.", units(amt, 18), units(bal, 18)));
            }
            let mut steps = Vec::new();
            if token_in != contract {
                if let Some(a) = approve_if(http, token_in, wallet, contract, amt, &format!("Approve exactly {} BTB", units(amt, 18))).await {
                    steps.push(a);
                }
            }
            steps.push((contract.into(), q(sig, &[T::U(amt)]), 0, label.clone()));
            Ok(finish(http, wallet, &label, steps, json!({ "action": action, "amount": units(amt, 18) })).await)
        }
        "flip_up" | "flip_down" => {
            let up = action == "flip_up";
            let (din, dout) = (6, 6); // FLIP has 6 decimals, like USDC.
            let (sym_in, sym_out) = if up { ("USDC", "FLIP") } else { ("FLIP", "USDC") };
            let amt = parse(&amount.ok_or("amount is required (USDC for flip_up, FLIP for flip_down)")?, din as u32)?;
            let bal = u(http, if up { USDC } else { FLIP }, "balanceOf(address)", vec![w()]).await;
            let short = (bal < amt).then(|| format!("The wallet holds {} {sym_in} on Ethereum, less than {}: this cannot be signed until it holds enough.", units(bal, din), units(amt, din)));
            // The contract's own quote: what comes out and the tax kept.
            let quote = call(http, CHAIN, FLIP, &q(if up { "calculateFlipUp(uint256)" } else { "calculateFlipDown(uint256)" }, &[T::U(amt)])).await.unwrap_or_default();
            let (out, tax) = (word(&quote, 0), word(&quote, 1));
            let gross = out + tax;
            let fee_pct = if gross > 0 { (tax as f64 / gross as f64 * 10000.0).round() / 100.0 } else { 0.0 };
            let label = format!("Flip {}: {} {sym_in} into {} {sym_out} ({fee_pct}% fee)", if up { "up" } else { "down" }, units(amt, din), units(out, dout));
            let mut steps = Vec::new();
            if up {
                if let Some(a) = approve_if(http, USDC, wallet, FLIP, amt, &format!("Approve exactly {} USDC", units(amt, 6))).await {
                    steps.push(a);
                }
            }
            steps.push((FLIP.into(), q(if up { "flipUp(uint256)" } else { "flipDown(uint256)" }, &[T::U(amt)]), 0, label.clone()));
            Ok(finish(http, wallet, &label, steps, json!({
                "action": action,
                "pay": format!("{} {sym_in}", units(amt, din)),
                "receive": format!("{} {sym_out}", units(out, dout)),
                "fee": format!("{} {sym_out} ({fee_pct}%)", units(tax, dout)),
                "warning": short,
                "note": format!("FLIP is backed 1:1 by USDC, and each flip keeps a {fee_pct}% fee. Flipping up and straight back down loses about {:.0}% in total, so flip only when FLIP trades far enough from $1 to cover it.", 100.0 - (100.0 - fee_pct).powi(2) / 100.0),
            })).await)
        }
        _ => Err("action must be bear_status, bear_mint, bear_stake, bear_unstake, bear_claim, btbb_wrap, btbb_unwrap, wrap, unwrap, flip_up or flip_down".into()),
    }
}

/// BTB's USD price: what 1,000,000 BTB sells for in USDC on Ethereum at the best route right now, kept 10 minutes.
/// No price feed lists BTB, and its pool token, BTBB and the pool token are 1:1 with it.
pub async fn btb_price(http: &reqwest::Client) -> Option<f64> {
    btb_price_within(http, std::time::Duration::from_mins(10)).await
}

/// The same, read again when the kept one is older than this (a Market Call needs the price of now).
pub async fn btb_price_within(http: &reqwest::Client, age: std::time::Duration) -> Option<f64> {
    static C: std::sync::LazyLock<std::sync::Mutex<Option<(std::time::Instant, f64)>>> = std::sync::LazyLock::new(Default::default);
    if let Some((at, p)) = *C.lock().unwrap() && at.elapsed() < age {
        return Some(p);
    }
    let amount = format!("1000000{}", "0".repeat(18));
    let q = crate::swap::kyber_quote(http, CHAIN, BTB, USDC, &amount, 6, 18, None).await.ok()?;
    let p = q.amount_out.parse::<f64>().ok()? / 1e6 / 1e6;
    (p > 0.0).then(|| {
        *C.lock().unwrap() = Some((std::time::Instant::now(), p));
        p
    })
}

/// How many of a BTB-family token make one BTB: BTBB redeems 1:1; the pool token mints 1,000,000 per BTB
/// (MINT_RATIO on its contract).
pub fn units_per_btb(addr: &str) -> f64 {
    if addr.eq_ignore_ascii_case(WRAPPER) { 1_000_000.0 } else { 1.0 }
}

/// BTB and the tokens priced from it (BTBB, the pool token).
pub fn is_btb_family(addr: &str) -> bool {
    [BTB, BTBB, WRAPPER].iter().any(|a| a.eq_ignore_ascii_case(addr))
}

const TREASURY: &str = "0x1Ee9d27A62427a4a1c88518E34d04AAdD52a2C7a";

/// btb_rewards: this week's Friday pot, when it pays, past weeks, and (with a wallet) its points, live share and
/// anything waiting to be claimed.
pub async fn rewards(http: &reqwest::Client, wallet: Option<&str>) -> Value {
    let t = [T::Addr(TREASURY.into())];
    // Every number but the balances comes from Postgres (src/rewards.rs). A server without the rewards, as in local use,
    // still answers with the pot, and with no weeks and no wallet.
    let live = crate::rewards::live();
    let (btb, pool, owed, epochs, status, price, held) = futures::join!(
        u(http, BTB, "balanceOf(address)", t.to_vec()),
        u(http, WRAPPER, "balanceOf(address)", t.to_vec()),
        async { if live { crate::rewards::owed_raw().await } else { 0 } },
        async { if live { crate::rewards::past_weeks(4).await } else { vec![] } },
        async {
            match wallet {
                Some(w) if live => Some(crate::rewards::wallet_status(w).await),
                _ => None,
            }
        },
        btb_price(http),
        async { match wallet { Some(w) if live => crate::rewards::held(http, w).await, _ => None } },
    );
    // The pool-token tax the treasury holds becomes BTB at 1,000,000:1 on Friday.
    let pot_raw = (btb + pool / 1_000_000).saturating_sub(owed);
    let pot = pot_raw as f64 / 1e18;
    let now = chrono::Utc::now().timestamp_millis();
    let week = 604_800_000i64;
    let ends = ((now - 86_400_000) / week + 1) * week + 86_400_000;
    let hours = (ends - now) as f64 / 3_600_000.0;
    let mut out = json!({
        "potBtb": units(pot_raw, 18), "potUsd": price.map(|p| crate::pools::num((pot * p * 100.0).round() / 100.0)),
        "paysAt": chrono::DateTime::from_timestamp_millis(ends).map(|d| d.to_rfc3339()), "hoursLeft": crate::pools::num((hours * 10.0).round() / 10.0),
        "how": "Every trade in the BTB pools pays a 1% fee in the pool token to the BTB treasury. Each Friday 00:00 UTC the week's fees are turned into BTB and shared pro rata to the XP (points) each wallet earned that week. No new BTB is minted; the pot is whatever the fees were.",
        "earnXp": "Earn XP: check in daily on btb.finance/mine (needs an LP position worth $1; streaks pay more, holding BTB pays a bonus), and 100 XP for each swap, bridge or other transaction BTB builds, from the site, the API or MCP alike (up to 20 a day). From 2027-01-01, a wallet whose portfolio is looked up (site, API or MCP) also gets 10 XP, once a day. Inviting a friend pays 10% of the XP they earn.",
        "payout": "Sent automatically, many wallets per transaction when Ethereum gas is low. Nothing to claim. From the week that starts 2027-01-01, a wallet is paid once its balance reaches 1,000 BTB; smaller shares are kept and added up week by week. A wallet that does nothing for a whole week (no check-in and no XP of its own) loses the balance that waits, and it goes back into the pot.",
        "pastWeeks": epochs.iter().map(|e| json!({
            "weekEnded": e["endsAt"].as_f64().and_then(|t| chrono::DateTime::from_timestamp_millis(t as i64)).map(|d| d.format("%Y-%m-%d").to_string()),
            "potBtb": e["btbPotRaw"].as_str().map(|r| units(r.parse().unwrap_or(0), 18)),
            "wallets": e["requesterCount"], "totalXp": e["totalPoints"], "state": e["state"],
        })).collect::<Vec<_>>(),
    });
    if let (Some(w), Some(s)) = (wallet, status) {
        let mine = s["myPoints"].as_f64().unwrap_or(0.0);
        let total = s["requestedPointsTotal"].as_f64().unwrap_or(0.0);
        let share = if total > 0.0 { mine / total } else { 0.0 };
        out["wallet"] = json!({
            "address": w, "xpThisWeek": mine, "allXpThisWeek": total, "earners": s["requesterCount"],
            "sharePct": crate::pools::num((share * 10000.0).round() / 100.0),
            "estimatedBtb": crate::pools::num((pot * share).round()),
            "estimatedUsd": price.map(|p| crate::pools::num((pot * share * p * 100.0).round() / 100.0)),
            "toClaimBtb": s["claimable"].as_array().filter(|l| !l.is_empty()).map(|l| units(l.iter().filter_map(|c| c["amountRaw"].as_str()?.parse::<u128>().ok()).sum(), 18)),
            "holding": { "btb": held, "xpPerDay": held.map(|b| crate::rewards::hold_bonus_xp(Some(b), Some(b))), "xpThisWeek": s["holdXpThisWeek"], "countsUpToBtb": crate::rewards::HOLD_COUNTS_TO, "note": "BTB held on Ethereum raises the share on each day the wallet checks in, from its second day in a row." },
            "claimable": s["claimable"], "lastWeek": s["lastEpoch"],
            "note": "The estimate moves until Friday: more fees grow the pot, more XP from others shrinks the share.",
        });
        for k in ["checkedInToday", "streak", "longestStreak", "checkIns", "lifetimeXp", "referralXp", "inviteCode", "nextCheckInXp", "recentXp", "payouts", "balance", "mining"] {
            out["wallet"][k] = s[k].clone();
        }
        out["wallet"]["inviteLink"] = json!(s["inviteCode"].as_str().map(|c| format!("https://btb.finance/mine?ref={c}")));
    }
    out
}

#[cfg(test)]
mod bear_tests {
    use super::*;

    /// `cargo test bear_credit_live -- --ignored --nocapture`: the three reads the APR rests on, from the chain.
    #[tokio::test]
    #[ignore = "reads Ethereum"]
    async fn bear_credit_live() {
        let http = reqwest::Client::builder().user_agent("btb-api/0.1").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let c = credits(&http).await.map(|c| c.map(|x| (x.at, x.per_bear, x.staked)));
        println!("credits {c:?}\nbtb {:?} {:?}", btb_price(&http).await, crate::swap::kyber_quote(&http, CHAIN, BTB, USDC, "1000000000000000000000000", 6, 18, None).await.map(|q| q.amount_out));
        assert!(c.is_some());
    }

    #[test]
    fn a_big_mint_is_split() {
        assert_eq!([super::mint_parts(1), super::mint_parts(100), super::mint_parts(101), super::mint_parts(200)], [vec![1], vec![100], vec![100, 1], vec![100, 100]]);
    }

    #[test]
    fn a_day_is_measured_not_assumed() {
        let c = |at: f64, per_bear: f64| Credit { at, per_bear, staked: 6.0, waiting: 0.0 };
        // 200 BTBB over two days is 100 a day, 99 after the claim fee.
        assert!((per_day(c(0.0, 1000.0), c(172_800.0, 1200.0)).unwrap() - 99.0).abs() < 1e-9);
        assert_eq!(per_day(c(0.0, 1000.0), c(60.0, 1200.0)), None);
        assert_eq!(per_day(c(0.0, 1200.0), c(86_400.0, 1000.0)), Some(0.0));
    }
}
