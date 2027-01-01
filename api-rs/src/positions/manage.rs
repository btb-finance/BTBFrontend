//! One LP position, read straight from the chain, and every action on it as unsigned steps: collect, remove, close,
//! stake, unstake, claim, take out of a BTB smart wallet. `position_details` and `build_manage_position`.
//!
//! The holder is always asked on chain (ownerOf), never taken from an NFT index: an index that lags says a position is
//! in the wallet after it was staked, and every step built on that fails.

use super::*;
use crate::autolp::plan;
use crate::launchpads::encode;
use alloy_primitives::U256;

const FACTORY: &str = "0xc922eb8dcf5d61ceefaece86265f5f0d6dc0ec77";
const MAX_U128: u128 = u128::MAX;
pub const ACTIONS: [&str; 7] = ["collect", "remove", "close", "stake", "unstake", "claim", "withdraw"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Venue {
    Aero,
    /// Gauges listed by a voter (UP; the old Aerodrome ones, which pay nothing any more but still hold positions).
    Gauge,
    Farm,
}

/// Where a DEX's positions can be staked, and what that pays.
fn venue(protocol: &str) -> Option<(Venue, &'static str)> {
    Some(match protocol {
        "aero-cl" => (Venue::Aero, "AERO"),
        "up-v3" => (Venue::Gauge, "UP"),
        "aerodrome-cl" => (Venue::Gauge, "AERO"),
        "giga-v3" => (Venue::Farm, "GIGA"),
        _ => return None,
    })
}

#[derive(Clone)]
struct Found {
    p: Pos,
    /// The BTB smart wallet that holds or staked it, when it is not the person's own wallet.
    smart: Option<String>,
    /// The gauge or farm it is staked in.
    staked_in: Option<String>,
    /// Where it could be staked now.
    target: Option<String>,
    venue: Option<(Venue, &'static str)>,
    /// Staked rewards that would be cut when it leaves now: (percent, minutes left).
    penalty: Option<(f64, i64)>,
    /// The smart wallet still has to switch on the staking adapter.
    enable: bool,
}

impl Found {
    fn holder<'a>(&'a self, wallet: &'a str) -> &'a str {
        self.smart.as_deref().unwrap_or(wallet)
    }

    /// What can be done with it now, most useful first.
    fn actions(&self) -> Vec<&'static str> {
        let live = self.p.liquidity > 0;
        let mut out = Vec::new();
        if self.staked_in.is_some() {
            out.extend(["claim", "unstake"]);
        } else {
            if self.p.fees0 + self.p.fees1 >= 1.0 {
                out.push("collect");
            }
            if live && self.target.is_some() {
                out.push("stake");
            }
        }
        if live {
            out.push("remove");
        }
        out.push("close");
        if self.smart.is_some() {
            out.push("withdraw");
        }
        out
    }
}

/// An address in word `i`, or None for zero or a missing answer.
fn addr_of(b: &Option<Vec<u8>>, i: usize) -> Option<String> {
    b.as_ref().filter(|b| b.len() >= (i + 1) * 32).map(|b| addr(b, i)).filter(|a| a != ZERO)
}
fn yes(b: &Option<Vec<u8>>) -> bool {
    b.as_ref().is_some_and(|b| b.len() >= 32 && b[..32].iter().any(|x| *x != 0))
}

/// Finds the position by its id: which manager, who holds it, and whether that is this wallet, its BTB smart wallet, or
/// a gauge or farm one of the two staked it in.
async fn locate(http: &reqwest::Client, chain: i64, wallet: &str, id: u128, npm: Option<&str>) -> Result<Found, ToolError> {
    // With the manager known, the position is read while its holder is looked up.
    let known = npm.and_then(|n| DEXES.iter().find(|d| d.chain == chain && d.npm.eq_ignore_ascii_case(n)));
    let early = async {
        match known {
            Some(d) => Some(read_one(http, d, id).await),
            None => None,
        }
    };
    let (who, early) = futures::join!(holder(http, chain, wallet, id, npm), early);
    let (d, owner, staked_in) = match who? {
        Held::V4(p) => return Ok(Found { p: *p, smart: None, staked_in: None, target: None, venue: None, penalty: None, enable: false }),
        Held::V3(d, owner, staked_in) => (d, owner, staked_in),
    };
    let mut p = match early {
        Some(p) => p,
        None => read_one(http, d, id).await,
    }
    .ok_or_else(|| ToolError("Could not read this position right now. Try again in a moment.".into()))?;
    p.owner = owner.clone();
    let mut f = Found { smart: (owner != wallet).then(|| owner.clone()), staked_in, target: None, venue: venue(d.protocol), penalty: None, enable: false, p: p.clone() };
    if let Some((kind, reward)) = f.venue {
        let pool = p.pool.clone().unwrap();
        if let Some(g) = f.staked_in.clone() {
            let earned = match kind {
                Venue::Farm => call_data("pendingReward(uint256)", &[uw(id)]),
                Venue::Aero => unhex(&calldata("earned(address,uint256[])", &[T::Addr(owner.clone()), T::Arr(vec![T::U(id)])])),
                Venue::Gauge => call_data("earned(address,uint256)", &[aw(&owner), uw(id)]),
            };
            let r = mc(http, chain, &[(g.clone(), earned), (g.clone(), unhex(&selector("gaugeFactory()"))), (g.clone(), call_data("depositBlock(uint256)", &[uw(id)])), (g.clone(), call_data("depositTimestamp(uint256)", &[uw(id)]))]).await;
            let e = r[0].as_ref().map(|b| f64_at(b) / 1e18).unwrap_or(0.0);
            p.staked = Some(json!({ "in": if kind == Venue::Farm { "farm" } else { "gauge" }, "contract": g, "reward": reward, "earned": round_sig(e) }));
            if let Some(gf) = addr_of(&r[1], 0) {
                f.penalty = penalty(http, chain, kind, &g, &gf, &pool, &r[2], &r[3]).await;
            }
        } else if d.protocol != "aerodrome-cl" {
            f.target = stake_target(http, chain, kind, &pool).await;
        }
        if let (Some(w), Some(_)) = (&f.smart, f.staked_in.as_ref().or(f.target.as_ref())) {
            let ad = plan::stake_adapter(chain, &p.npm);
            let r = mc(http, chain, &[(w.clone(), call_data("adapterCodeHash(address)", &[aw(ad)]))]).await;
            f.enable = r[0].is_some() && !yes(&r[0]);
        }
    }
    f.p = p;
    Ok(f)
}

/// One position of a manager with its pool's live state, or None when any part did not answer.
async fn read_one(http: &reqwest::Client, d: &Dex, id: u128) -> Option<Pos> {
    let mut ps = read_positions(http, d, ZERO, &[id]).await;
    enrich(http, d.chain, &mut ps).await;
    ps.pop().filter(|p| p.pool.is_some() && p.sqrt_price > 0.0)
}

enum Held {
    V4(Box<Pos>),
    /// The DEX, whose it is (the wallet or its BTB smart wallet), and the gauge or farm it is staked in.
    V3(&'static Dex, String, Option<String>),
}

async fn holder(http: &reqwest::Client, chain: i64, wallet: &str, id: u128, npm: Option<&str>) -> Result<Held, ToolError> {
    let dexes: Vec<&'static Dex> = DEXES.iter().filter(|d| d.chain == chain && npm.is_none_or(|n| d.npm.eq_ignore_ascii_case(n))).collect();
    let v4 = V4S.iter().find(|v| v.chain == chain && npm.is_none_or(|n| v.posm.eq_ignore_ascii_case(n)));
    if dexes.is_empty() && v4.is_none() {
        return Err(bad("positionManager is not one BTB can manage on this chain"));
    }
    let mut calls: Vec<(String, Vec<u8>)> = dexes.iter().map(|d| d.npm).chain(v4.iter().map(|v| v.posm)).map(|n| (n.to_string(), call_data("ownerOf(uint256)", &[uw(id)]))).collect();
    calls.push((FACTORY.into(), call_data("predictAccount(address)", &[aw(wallet)])));
    let r = mc(http, chain, &calls).await;
    if r.iter().all(Option::is_none) {
        return Err(ToolError(format!("Could not read {} right now. Try again in a moment.", chain_name(chain))));
    }
    let smart = addr_of(&r[calls.len() - 1], 0).filter(|_| plan::chain(chain).is_some());
    if v4.is_some() && addr_of(&r[dexes.len()], 0).is_some_and(|o| o == wallet) {
        let p = v4_positions(http, v4.unwrap(), wallet, Some(vec![id])).await.ok().and_then(|v| v.into_iter().next()).ok_or_else(|| ToolError("Could not read this position right now. Try again in a moment.".into()))?;
        return Ok(Held::V4(Box::new(p)));
    }

    // Who is behind each holder: one more read, only for the managers where this id exists.
    let held: Vec<(&'static Dex, String)> = dexes.iter().zip(&r).filter_map(|(d, o)| addr_of(o, 0).map(|o| (*d, o))).collect();
    let mine = |o: &str| o == wallet || smart.as_deref() == Some(o);
    let mut hit: Option<(&'static Dex, String, Option<String>)> = held.iter().find(|(_, o)| mine(o)).map(|(d, o)| (*d, o.clone(), None));
    if hit.is_none() {
        let who: Vec<String> = std::iter::once(wallet.to_string()).chain(smart.clone()).collect();
        let mut q = Vec::new();
        for (_, o) in &held {
            for w in &who {
                q.push((o.clone(), call_data("stakedContains(address,uint256)", &[aw(w), uw(id)])));
            }
            q.push((o.clone(), call_data("userPositionInfos(uint256)", &[uw(id)])));
            q.push((o.clone(), unhex(&selector("owner()"))));
        }
        let a = mc(http, chain, &q).await;
        let n = who.len() + 2;
        for (i, (d, o)) in held.iter().enumerate() {
            let row = &a[i * n..(i + 1) * n];
            let staker = (0..who.len()).find(|k| yes(&row[*k])).map(|k| who[k].clone());
            // A MasterChef farm names the staker in its seventh field.
            let farmer = addr_of(&row[n - 2], 6).filter(|u| o.eq_ignore_ascii_case(GIGA_CHEF) && who.contains(u));
            if let Some(w) = staker.or(farmer) {
                hit = Some((*d, w, Some(o.clone())));
                break;
            }
            // A BTB smart wallet from before the present factory.
            if plan::chain(chain).is_some() && addr_of(&row[n - 1], 0).is_some_and(|x| x == wallet) {
                hit = Some((*d, o.clone(), None));
                break;
            }
        }
    }
    let Some((d, owner, staked_in)) = hit else {
        return Err(ToolError(if held.is_empty() { format!("There is no position #{id} on {} any more: it was closed.", chain_name(chain)) } else { format!("Position #{id} does not belong to this wallet, its BTB smart wallet or a stake of theirs.") }));
    };
    Ok(Held::V3(d, owner, staked_in))
}

fn f64_at(b: &[u8]) -> f64 {
    f(b, 0)
}

/// The gauge or farm of a pool that takes new stakes now.
async fn stake_target(http: &reqwest::Client, chain: i64, kind: Venue, pool: &str) -> Option<String> {
    match kind {
        Venue::Aero => {
            let g = addr_of(&mc(http, chain, &[(pool.into(), unhex(&selector("gauge()")))]).await[0], 0)?;
            yes(&mc(http, chain, &[(crate::aero::manage::LEAF_VOTER.into(), call_data("isActivated(address)", &[aw(&g)]))]).await[0]).then_some(g)
        }
        Venue::Gauge => {
            let voter = UP_VOTER;
            let g = addr_of(&mc(http, chain, &[(voter.into(), call_data("gauges(address)", &[aw(pool)]))]).await[0], 0)?;
            yes(&mc(http, chain, &[(voter.into(), call_data("isAlive(address)", &[aw(&g)]))]).await[0]).then_some(g)
        }
        Venue::Farm => yes(&mc(http, chain, &[(GIGA_CHEF.into(), call_data("v3PoolAddressPid(address)", &[aw(pool)]))]).await[0]).then(|| GIGA_CHEF.to_lowercase()),
    }
}

/// Whether a new position in this pool can be staked now. The old Aerodrome gauges pay nothing any more.
pub(crate) async fn can_stake(http: &reqwest::Client, chain: i64, protocol: &str, pool: &str) -> bool {
    match venue(protocol) {
        Some((kind, _)) if protocol != "aerodrome-cl" => stake_target(http, chain, kind, pool).await.is_some(),
        _ => false,
    }
}

/// Gauges cut rewards taken out too soon after staking: how much, and for how long still.
#[allow(clippy::too_many_arguments)]
async fn penalty(http: &reqwest::Client, chain: i64, kind: Venue, gauge: &str, factory: &str, pool: &str, block: &Option<Vec<u8>>, stamp: &Option<Vec<u8>>) -> Option<(f64, i64)> {
    let (rate, left_secs) = if kind == Venue::Aero {
        let r = mc(http, chain, &[(factory.into(), call_data("effectivePenaltyConfig(address)", &[aw(gauge)])), (MULTICALL3.into(), unhex(&selector("getBlockNumber()"))), (MULTICALL3.into(), unhex(&selector("getCurrentBlockTimestamp()")))]).await;
        let (cfg, now) = (r[0].as_ref().filter(|b| b.len() >= 64)?, r[1].as_ref()?);
        let left = (u(block.as_ref()?, 0) + u(cfg, 0)).saturating_sub(u(now, 0));
        (u(cfg, 1), left as i64 * if chain == 8453 { 2 } else { 1 })
    } else {
        let r = mc(http, chain, &[(factory.into(), unhex(&selector("penaltyRate()"))), (factory.into(), call_data("minStakeTimes(address)", &[aw(pool)])), (MULTICALL3.into(), unhex(&selector("getCurrentBlockTimestamp()")))]).await;
        let left = (u(stamp.as_ref()?, 0) + u(r[1].as_ref()?, 0)).saturating_sub(u(r[2].as_ref()?, 0));
        (u(r[0].as_ref()?, 0), left as i64)
    };
    (rate > 0 && left_secs > 0).then(|| ((rate as f64 / 100.0).min(100.0), (left_secs + 59) / 60))
}

/// The smallest amounts a removal of `liq` may return: what it is worth with the price `bps` to either side. In a narrow
/// range a small move swaps much of one token for the other, so a flat percentage of today's amounts would refuse it.
fn minimums(p: &Pos, liq: u128, bps: u32) -> (u128, u128) {
    let at = |k: f64| amounts(&Pos { liquidity: liq, sqrt_price: p.sqrt_price * k.sqrt(), ..p.clone() });
    let s = bps as f64 / 10_000.0;
    let ((a0, a1), (b0, b1)) = (at(1.0 - s), at(1.0 + s));
    // A hair below, for the rounding between this and the chain's own arithmetic.
    let floor = |x: f64, y: f64| (x.min(y) * 0.9999).floor().max(0.0) as u128;
    (floor(a0, b0), floor(a1, b1))
}

pub(crate) fn pct_of(liq: u128, pct: f64) -> u128 {
    if pct >= 100.0 {
        return liq;
    }
    let k = (pct * 100.0).round() as u128;
    liq / 10_000 * k + (liq % 10_000) * k / 10_000
}

struct S {
    to: String,
    data: String,
    label: String,
}
fn s(to: &str, data: String, label: impl Into<String>) -> S {
    S { to: to.to_lowercase(), data, label: label.into() }
}
fn ad(x: &str) -> T {
    T::Addr(x.to_lowercase())
}

/// Every step of one action, in order. Everything ends in the person's own wallet, except a position that only part was
/// taken out of: that goes back where it was.
fn steps(f: &Found, wallet: &str, action: &str, pct: f64, bps: u32, deadline: u128) -> Result<Vec<S>, String> {
    let p = &f.p;
    let id = p.id;
    let npm = p.npm.as_str();
    let uid = U256::from(id);
    let mut out: Vec<S> = Vec::new();
    let stake_ad = plan::stake_adapter(p.chain, npm);
    let run = |w: &str, adapter: &str, params: Vec<u8>, label: &str| s(w, plan::run(adapter, params), label);
    let reward = f.venue.map_or("rewards", |v| v.1);
    let reward_token = plan::reward_for(p.chain, npm).map(|r| r.0.to_string());
    let enable = |out: &mut Vec<S>, w: &str| {
        if f.enable {
            out.push(s(w, calldata("setAdapter(address,bool,bytes)", &[ad(stake_ad), T::Bool(true), T::Bytes(vec![])]), "Allow staking in your BTB smart wallet"));
        }
    };
    let sweep = |w: &str| s(w, plan::sweep(&reward_token.iter().cloned().chain([p.token0.clone(), p.token1.clone()]).collect::<Vec<_>>()), "Send everything to your wallet");
    let stake = |out: &mut Vec<S>, g: &str| match &f.smart {
        Some(w) => out.push(run(w, stake_ad, plan::gauge(plan::STAKE, g, uid), "Stake the position")),
        None if f.venue.is_some_and(|v| v.0 == Venue::Farm) => out.push(s(npm, calldata("safeTransferFrom(address,address,uint256)", &[ad(wallet), ad(g), T::U(id)]), "Stake the position in the farm")),
        None => {
            out.push(s(npm, calldata("approve(address,uint256)", &[ad(g), T::U(id)]), "Allow the gauge to take this position"));
            out.push(s(g, calldata("deposit(uint256)", &[T::U(id)]), "Stake the position"));
        }
    };
    let unstake = |out: &mut Vec<S>, g: &str| match (&f.smart, f.venue.map(|v| v.0)) {
        (Some(w), _) => {
            enable(out, w);
            out.push(run(w, stake_ad, plan::gauge(plan::UNSTAKE, g, uid), "Unstake the position"));
        }
        (None, Some(Venue::Farm)) => out.push(s(g, calldata("withdraw(uint256,address)", &[T::U(id), ad(wallet)]), format!("Unstake and claim {reward}"))),
        (None, _) => out.push(s(g, calldata("withdraw(uint256)", &[T::U(id)]), format!("Unstake and claim {reward}"))),
    };

    // Uniswap V4: one call for each, straight from the wallet.
    if p.protocol == "uniswap-v4" {
        let act = |kinds: &[u8], first: Vec<T>| {
            let take = encode(&[ad(&p.token0), ad(&p.token1), ad(wallet)]);
            let unlock = encode(&[T::Bytes(kinds.to_vec()), T::Arr(vec![T::Bytes(encode(&first)), T::Bytes(take)])]);
            calldata("modifyLiquidities(bytes,uint256)", &[T::Bytes(unlock), T::U(deadline)])
        };
        const DECREASE: u8 = 0x01;
        const BURN: u8 = 0x03;
        const TAKE_PAIR: u8 = 0x11;
        let part = |liq: u128| {
            let (m0, m1) = if liq == 0 { (0, 0) } else { minimums(p, liq, bps) };
            act(&[DECREASE, TAKE_PAIR], vec![T::U(id), T::U(liq), T::U(m0), T::U(m1), T::Bytes(vec![])])
        };
        return Ok(vec![match action {
            "collect" => s(npm, part(0), "Collect fees to your wallet"),
            "remove" => s(npm, part(pct_of(p.liquidity, pct)), format!("Take out {pct}% and collect fees")),
            "close" => {
                let (m0, m1) = minimums(p, p.liquidity, bps);
                s(npm, act(&[BURN, TAKE_PAIR], vec![T::U(id), T::U(m0), T::U(m1), T::Bytes(vec![])]), "Take everything out and close the position")
            }
            _ => return Err("Uniswap V4 positions cannot be staked.".into()),
        }]);
    }

    let collect = || s(npm, calldata("collect((uint256,address,uint128,uint128))", &[T::Tup(vec![T::U(id), ad(wallet), T::U(MAX_U128), T::U(MAX_U128)])]), "Collect to your wallet");
    match action {
        "claim" => {
            let g = f.staked_in.as_deref().ok_or("This position is not staked.")?;
            match (&f.smart, f.venue.map(|v| v.0)) {
                (Some(w), _) => {
                    enable(&mut out, w);
                    out.push(run(w, stake_ad, plan::gauge(plan::CLAIM, g, uid), &format!("Claim {reward}")));
                    out.push(sweep(w));
                }
                (None, Some(Venue::Aero)) => out.push(s(g, calldata("claimEmissions(address,address,uint256[])", &[ad(wallet), ad(wallet), T::Arr(vec![T::U(id)])]), format!("Claim {reward}"))),
                (None, Some(Venue::Farm)) => out.push(s(g, calldata("harvest(uint256,address)", &[T::U(id), ad(wallet)]), format!("Claim {reward}"))),
                (None, _) => out.push(s(g, calldata("getReward(uint256)", &[T::U(id)]), format!("Claim {reward}"))),
            }
        }
        "unstake" => {
            unstake(&mut out, f.staked_in.as_deref().ok_or("This position is not staked.")?);
            if let Some(w) = &f.smart {
                out.push(sweep(w));
            }
        }
        "stake" => {
            if f.staked_in.is_some() {
                return Err("This position is already staked.".into());
            }
            let g = f.target.as_deref().ok_or("This pool has no gauge or farm that takes stakes now.")?;
            if let Some(w) = &f.smart {
                enable(&mut out, w);
            }
            stake(&mut out, g);
        }
        "collect" => {
            if f.staked_in.is_some() {
                return Err("While staked, the pool's fees go to the gauge. Claim the rewards instead.".into());
            }
            match &f.smart {
                Some(w) => {
                    let adapter = plan::adapter_for(p.chain, npm).ok_or("This DEX cannot be managed from the BTB smart wallet.")?;
                    out.push(run(w, adapter, plan::collect(npm, uid), "Collect fees"));
                    out.push(sweep(w));
                }
                None => out.push(collect()),
            }
        }
        "remove" | "close" | "withdraw" => {
            if let Some(g) = &f.staked_in {
                unstake(&mut out, g);
            }
            if let Some(w) = &f.smart {
                if f.staked_in.is_some() {
                    out.push(sweep(w));
                }
                out.push(s(w, calldata("withdrawNft(address,uint256)", &[ad(npm), T::U(id)]), "Take the position out of your BTB smart wallet"));
            } else if action == "withdraw" {
                return Err("This position is already in your own wallet.".into());
            }
            if action == "withdraw" {
                return Ok(out);
            }
            let all = action == "close" || pct >= 100.0;
            let take = if all { p.liquidity } else { pct_of(p.liquidity, pct) };
            if take == 0 && !all {
                return Err("There is no liquidity left in this position.".into());
            }
            if take > 0 {
                let (m0, m1) = minimums(p, take, bps);
                out.push(s(npm, calldata("decreaseLiquidity((uint256,uint128,uint256,uint256,uint256))", &[T::Tup(vec![T::U(id), T::U(take), T::U(m0), T::U(m1), T::U(deadline)])]), if all { "Take out all liquidity".into() } else { format!("Take out {pct}% of the liquidity") }));
            }
            out.push(collect());
            if all {
                out.push(s(npm, calldata("burn(uint256)", &[T::U(id)]), "Close the empty position"));
            } else {
                if let Some(w) = &f.smart {
                    out.push(s(npm, calldata("safeTransferFrom(address,address,uint256)", &[ad(wallet), ad(w), T::U(id)]), "Put the rest back under auto management"));
                }
                // Only where a new stake is taken: a gauge that pays nothing any more is not gone back to.
                if let Some(g) = f.staked_in.as_ref().filter(|_| p.protocol != "aerodrome-cl") {
                    stake(&mut out, g);
                }
            }
        }
        _ => return Err(format!("action must be one of {}", ACTIONS.join(", "))),
    }
    Ok(out)
}

/// Which of the pair is the chain's wrapped coin, by the position manager's own word: it can pay that side out as the coin.
async fn coin_side(http: &reqwest::Client, p: &Pos) -> Option<usize> {
    if p.protocol == "uniswap-v4" {
        return None;
    }
    let r = mc(http, p.chain, &[(p.npm.clone(), unhex(&selector("WETH9()")))]).await;
    let w = r.first()?.as_ref().filter(|b| b.len() >= 32)?[12..32].iter().map(|b| format!("{b:02x}")).collect::<String>();
    [&p.token0, &p.token1].iter().position(|t| t.trim_start_matches("0x").eq_ignore_ascii_case(&w))
}

/// The steps with the wrapped side paid out as the chain's own coin: the position manager collects to itself, unwraps,
/// and sends both on. None where the tokens do not come from the position manager straight to the wallet. All of it only
/// ever goes in one call: tokens left in the position manager between two transactions are anybody's to take.
fn as_coin(list: Vec<S>, p: &Pos, wallet: &str, side: usize, sym: &str) -> Option<Vec<S>> {
    let own = |x: &S, sig: &str| x.to.eq_ignore_ascii_case(&p.npm) && x.data.trim_start_matches("0x").starts_with(selector(sig).trim_start_matches("0x"));
    let mut list = list;
    let at = list.iter().position(|x| own(x, "collect((uint256,address,uint128,uint128))"))?;
    list[at].data = calldata("collect((uint256,address,uint128,uint128))", &[T::Tup(vec![T::U(p.id), ad("0x0000000000000000000000000000000000000000"), T::U(MAX_U128), T::U(MAX_U128)])]);
    let end = if list.get(at + 1).is_some_and(|x| own(x, "burn(uint256)")) { at + 2 } else { at + 1 };
    let other = if side == 0 { &p.token1 } else { &p.token0 };
    list.insert(end, s(&p.npm, calldata("sweepToken(address,uint256,address)", &[ad(other), T::U(0), ad(wallet)]), "Send the other token"));
    list.insert(end, s(&p.npm, calldata("unwrapWETH9(uint256,address)", &[T::U(0), ad(wallet)]), "Unwrap"));
    let mut out = bundle(list, &p.npm);
    let one = out.iter().position(|x| own(x, "multicall(bytes[])"))?;
    if out.iter().any(|x| own(x, "unwrapWETH9(uint256,address)") || own(x, "sweepToken(address,uint256,address)")) {
        return None;
    }
    out[one].label = format!("{}, paid out in {sym}", out[one].label);
    Some(out)
}

/// Taking out, collecting and closing in the position's own contract go in one call, so the person approves once.
fn bundle(list: Vec<S>, npm: &str) -> Vec<S> {
    let kinds = ["decreaseLiquidity((uint256,uint128,uint256,uint256,uint256))", "collect((uint256,address,uint128,uint128))", "burn(uint256)", "unwrapWETH9(uint256,address)", "sweepToken(address,uint256,address)"].map(|x| selector(x).trim_start_matches("0x").to_string());
    let fits = |x: &S| x.to.eq_ignore_ascii_case(npm) && kinds.iter().any(|k| x.data.trim_start_matches("0x").starts_with(k.as_str()));
    let (Some(a), Some(b)) = (list.iter().position(&fits), list.iter().rposition(&fits)) else { return list };
    if a == b || !list[a..=b].iter().all(&fits) {
        return list;
    }
    let is = |x: &S, k: usize| x.data.trim_start_matches("0x").starts_with(kinds[k].as_str());
    let closes = list[a..=b].iter().any(|x| is(x, 2));
    let label = if closes { "Take everything out, collect fees and close".to_string() } else if is(&list[a], 1) { "Collect fees".to_string() } else { format!("{} and collect fees", list[a].label) };
    let calls = list[a..=b].iter().map(|x| T::Bytes(crate::launchpads::unhex(&x.data))).collect();
    let one = s(npm, calldata("multicall(bytes[])", &[T::Arr(calls)]), label);
    let mut out = Vec::new();
    for (i, x) in list.into_iter().enumerate() {
        if i == a {
            out.push(S { to: one.to.clone(), data: one.data.clone(), label: one.label.clone() });
        } else if i < a || i > b {
            out.push(x);
        }
    }
    out
}

/// What to know before staking: an out of range position earns nothing there, and leaving soon can cost the rewards.
async fn stake_warnings(http: &reqwest::Client, f: &Found, reward: &str) -> Vec<String> {
    let p = &f.p;
    let mut out = Vec::new();
    if let Some(w) = idle(p) {
        out.push(format!("This position is out of range: staked, it earns no {reward} until {w}."));
    }
    let (Some(g), Some((kind, _)), Some(pool)) = (&f.target, f.venue, &p.pool) else { return out };
    let r = mc(http, p.chain, &[(g.clone(), unhex(&selector("gaugeFactory()"))), (MULTICALL3.into(), unhex(&selector("getBlockNumber()"))), (MULTICALL3.into(), unhex(&selector("getCurrentBlockTimestamp()")))]).await;
    if let Some(gf) = addr_of(&r[0], 0) && let Some((cut, min)) = penalty(http, p.chain, kind, g, &gf, pool, &r[1], &r[2]).await {
        out.push(format!("Leaving or claiming within {} of staking cuts up to {cut}% of the {reward} earned.", span(min)));
    }
    out
}

fn span(min: i64) -> String {
    if min > 90 { format!("{} hours", (min + 30) / 60) } else { format!("{min} minutes") }
}

/// What has to happen before an out of range position earns again; None while it is in range.
fn idle(p: &Pos) -> Option<String> {
    let to = |t: i64| (1.0001f64.powi((t - p.tick) as i32) - 1.0) * 100.0;
    if p.tick < p.tick_lower {
        Some(format!("the price rises {:.1}%", to(p.tick_lower)))
    } else if p.tick >= p.tick_upper {
        Some(format!("the price falls {:.1}%", -to(p.tick_upper)))
    } else {
        None
    }
}

/// A position's place and range, for the steps a bundle builds around it.
pub(crate) struct Place {
    pub pool: String,
    pub npm: String,
    pub tokens: [String; 2],
    pub ticks: [i32; 2],
    pub sqrt_price: f64,
    pub v4: bool,
    pub staked: bool,
}

pub(crate) async fn place(http: &reqwest::Client, chain: i64, wallet: &str, id: u128, npm: Option<&str>) -> Result<Place, ToolError> {
    let f = locate(http, chain, &wallet.to_lowercase(), id, npm).await?;
    Ok(Place {
        pool: f.p.pool.clone().unwrap_or_default(), npm: f.p.npm.clone(), tokens: [f.p.token0.clone(), f.p.token1.clone()], ticks: [f.p.tick_lower as i32, f.p.tick_upper as i32],
        sqrt_price: f.p.sqrt_price, v4: f.p.protocol == "uniswap-v4", staked: f.staked_in.is_some(),
    })
}

/// More liquidity for a position in the wallet, from up to `have` of each token (base units): exact approvals, then one
/// increaseLiquidity in the position's own range.
pub(crate) async fn build_increase(http: &reqwest::Client, chain: i64, wallet: &str, id: u128, npm: Option<&str>, have: [u128; 2], bps: u32) -> Result<Value, ToolError> {
    let p = place(http, chain, wallet, id, npm).await?;
    if p.v4 {
        return Err(ToolError("Adding to an existing Uniswap V4 position is not built here yet: close it and open a new one (recipe rebalance).".into()));
    }
    if p.staked {
        return Err(ToolError("Unstake the position before adding to it.".into()));
    }
    let (want, least) = crate::builders::fit_deposit(p.sqrt_price, p.ticks, have, bps);
    if want == [0, 0] {
        return Err(ToolError("There is nothing this range can take.".into()));
    }
    let meta = token_meta(http, chain, &p.tokens).await;
    let mut calls: Vec<S> = Vec::new();
    let mut deposit = Map::new();
    for i in 0..2 {
        let (sym, dec) = meta.get(&p.tokens[i]).cloned().unwrap_or(("?".into(), 18));
        let amount = crate::builders::units(want[i], dec);
        if want[i] > 0 && crate::builders::allowance(http, chain, &p.tokens[i], wallet, &p.npm).await? < want[i] {
            calls.push(s(&p.tokens[i], crate::builders::approve_data(&p.npm, want[i]), format!("Approve exactly {amount} {sym} for the position manager")));
        }
        deposit.insert(sym, json!({ "address": p.tokens[i], "amount": amount }));
    }
    let deadline = chrono::Utc::now().timestamp() as u128 + 1200;
    let sig = "increaseLiquidity((uint256,uint256,uint256,uint256,uint256,uint256))";
    calls.push(s(&p.npm, calldata(sig, &[T::Tup(vec![T::U(id), T::U(want[0]), T::U(want[1]), T::U(least[0]), T::U(least[1]), T::U(deadline)])]), format!("Add to position #{id}")));
    let txs: Vec<Value> = calls.iter().map(|x| json!({ "label": x.label, "chainId": chain, "from": wallet, "to": x.to, "data": x.data, "value": "0x0" })).collect();
    Ok(json!({ "chainId": chain, "wallet": wallet, "tokenId": id.to_string(), "deposit": deposit, "slippageBps": bps, "transactions": txs, "warnings": [] }))
}

/// What was just read, so the button pressed after looking at a position does not read it all again.
type Seen = HashMap<(i64, String, u128, String), (Instant, Found)>;
static SEEN: std::sync::LazyLock<Mutex<Seen>> = std::sync::LazyLock::new(Default::default);
const SEEN_FOR: Duration = Duration::from_secs(45);

fn remember(chain: i64, wallet: &str, id: u128, npm: &Option<String>, f: &Found) {
    let mut m = SEEN.lock().unwrap();
    if m.len() > 2000 {
        m.retain(|_, (at, _)| at.elapsed() < SEEN_FOR);
    }
    m.insert((chain, wallet.into(), id, npm.clone().unwrap_or_default()), (Instant::now(), f.clone()));
}

fn arg_position(a: &Map<String, Value>) -> Result<(i64, String, u128, Option<String>), ToolError> {
    let c = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = crate::lite::token_chain_id(&c).filter(|id| CHAINS.contains(id)).ok_or_else(|| bad(WHICH))?;
    let wallet = opt_str(a, "wallet")?.unwrap_or_default().trim().to_lowercase();
    if !crate::launchpads::is_addr(&wallet) {
        return Err(bad("wallet must be a 0x address"));
    }
    let id = match a.get("tokenId") {
        Some(Value::String(x)) => x.trim().parse().ok(),
        Some(v) => v.as_u64().map(u128::from),
        None => None,
    }
    .ok_or_else(|| bad("tokenId is required: the position's number, from wallet_positions"))?;
    let npm = opt_str(a, "positionManager")?.map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty());
    if npm.as_ref().is_some_and(|n| !crate::launchpads::is_addr(n)) {
        return Err(bad("positionManager must be a 0x address"));
    }
    Ok((chain, wallet, id, npm))
}

/// The wallet and position address of a request about Solana.
fn on_solana(a: &Map<String, Value>) -> Result<Option<(String, String)>, ToolError> {
    if !opt_str(a, "chain")?.is_some_and(|c| c.trim().eq_ignore_ascii_case("solana")) {
        return Ok(None);
    }
    let one = |k: &str| Ok::<_, ToolError>(opt_str(a, k)?.unwrap_or_default().trim().to_string());
    let (wallet, id) = (one("wallet")?, one("tokenId")?);
    if !crate::solana::is_address(&wallet) || !crate::solana::is_address(&id) {
        return Err(bad("on Solana, wallet and tokenId must be Solana addresses (tokenId from wallet_positions)"));
    }
    Ok(Some((wallet, id)))
}

/// The position contract when it is a Metric pool: its positions are held by the pool itself.
async fn metric_pool<'a>(http: &reqwest::Client, chain: i64, npm: Option<&'a str>) -> Option<&'a str> {
    let npm = npm.filter(|n| !DEXES.iter().any(|d| d.chain == chain && d.npm.eq_ignore_ascii_case(n)) && !V4S.iter().any(|v| v.chain == chain && v.posm.eq_ignore_ascii_case(n)))?;
    crate::metric::is_pool(http, chain, npm).await.then_some(npm)
}

/// One position with its numbers and what can be done with it.
pub async fn details(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if let Some((wallet, id)) = on_solana(a)? {
        return crate::soldex::details(ctx.http, &wallet, &id).await.map_err(ToolError);
    }
    let (chain, wallet, id, npm) = arg_position(a)?;
    if let Some(pool) = metric_pool(ctx.http, chain, npm.as_deref()).await {
        return crate::metric::details(ctx.http, chain, &wallet, pool, id).await;
    }
    let (f, jobs) = futures::join!(locate(ctx.http, chain, &wallet, id, npm.as_deref()), async { crate::autolp::jobs_of(&wallet).await.unwrap_or_default() });
    let f = f?;
    remember(chain, &wallet, id, &npm, &f);
    let (mut read, side) = futures::join!(rows(ctx.http, &wallet, std::slice::from_ref(&f.p), &jobs, None), coin_side(ctx.http, &f.p));
    let mut row = read.rows.pop().ok_or_else(|| ToolError("Could not read this position.".into()))?;
    row["chainId"] = json!(chain);
    row["pool"] = json!(f.p.pool);
    row["heldBy"] = json!(if f.smart.is_some() { "BTB smart wallet" } else { "wallet" });
    row["stakeable"] = f.target.as_ref().map_or(Value::Null, |g| json!({ "contract": g, "reward": f.venue.map(|v| v.1) }));
    if let Some((pct, min)) = f.penalty {
        row["staked"]["earlyExit"] = json!({ "rewardCutPct": pct, "minutesLeft": min });
    }
    row["payout"] = side.map_or(Value::Null, |i| json!({ "native": crate::swap::native_symbol(chain), "wrappedToken": if i == 0 { &f.p.token0 } else { &f.p.token1 } }));
    let mut acts = f.actions();
    // Adding money is a bundle: a staked position has to come out and go back in.
    if f.p.liquidity > 0 && f.smart.is_none() && !V4S.iter().any(|v| v.chain == chain && v.posm.eq_ignore_ascii_case(&f.p.npm)) {
        acts.insert(0, "add_to_position");
        row["addToPosition"] = json!({ "action": "build.bundle", "args": { "chain": chain, "wallet": wallet, "recipe": "increase", "tokenId": id.to_string(), "positionManager": f.p.npm, "token": "the token to add (any)", "amount": "how much of it" }, "note": if f.staked_in.is_some() { "Unstakes, adds and stakes again from one link." } else { "Swaps into what the range takes and adds it, from one link." } });
    }
    row["actions"] = json!(acts);
    row["note"] = json!("Read live from the chain. Build an action with build_manage_position; add_to_position is the bundle in addToPosition.");
    Ok(row)
}

pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if let Some((wallet, id)) = on_solana(a)? {
        let action = opt_str(a, "action")?.ok_or_else(|| bad("action is required"))?;
        let pct = a.get("percent").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).unwrap_or(100.0);
        if action == "remove" && !(pct >= 0.01 && pct <= 100.0) {
            return Err(bad("percent must be above 0 and at most 100"));
        }
        return crate::soldex::manage(ctx.http, a, &wallet, &id, &action, pct).await.map_err(ToolError);
    }
    let (chain, wallet, id, npm) = arg_position(a)?;
    let action = opt_str(a, "action")?.ok_or_else(|| bad("action is required"))?;
    if !ACTIONS.contains(&action.as_str()) {
        return Err(bad(&format!("action must be one of {}", ACTIONS.join(", "))));
    }
    let pct = a.get("percent").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).unwrap_or(100.0);
    if action == "remove" && !(pct > 0.0 && pct <= 100.0) {
        return Err(bad("percent must be above 0 and at most 100"));
    }
    if let Some(pool) = metric_pool(ctx.http, chain, npm.as_deref()).await {
        let coin = opt_str(a, "receiveAs")?.is_some_and(|x| x.trim().eq_ignore_ascii_case("native"));
        return crate::metric::manage(ctx.http, chain, &wallet, pool, id, &action, pct, coin).await;
    }
    let bps = a.get("slippageBps").and_then(|v| v.as_u64()).map_or(if chain == 4663 { 300 } else { 100 }, |b| b.clamp(1, 3000) as u32);
    let key = (chain, wallet.clone(), id, npm.clone().unwrap_or_default());
    // On top of a bundle's earlier steps nothing remembered holds, and what is read there must not be remembered.
    let dream = crate::rpcpool::is_after();
    let mut seen = SEEN.lock().unwrap().remove(&key).filter(|_| !dream).filter(|(at, _)| at.elapsed() < SEEN_FOR).map(|(_, f)| f);
    // Off when a position contract does not take the combined call: the steps then go one by one.
    let mut join = true;
    // The wrapped side as the chain's own coin, when asked for. Off again when the position contract does not take it.
    let coin = match opt_str(a, "receiveAs")?.unwrap_or_default().trim().to_lowercase().as_str() {
        "" | "wrapped" => false,
        "native" => true,
        _ => return Err(bad("receiveAs must be native or wrapped")),
    };
    let sym = crate::swap::native_symbol(chain);
    let mut pays: Option<usize> = None;
    let mut asked = false;
    let mut unwrap = coin;
    let (f, list, sims, meta, unwrapped) = loop {
        let from_memory = seen.is_some();
        let f = match seen.take() {
            Some(f) => f,
            None => locate(ctx.http, chain, &wallet, id, npm.as_deref()).await?,
        };
        let deadline = chrono::Utc::now().timestamp() as u128 + 1200;
        let list = match steps(&f, &wallet, &action, pct, bps, deadline) {
            Ok(l) => l,
            Err(_) if from_memory => continue,
            Err(e) => return Err(ToolError(e)),
        };
        let apart = list.len();
        if coin && !asked {
            pays = coin_side(ctx.http, &f.p).await;
            asked = true;
        }
        let as_native = pays.filter(|_| unwrap && join).and_then(|i| as_coin(steps(&f, &wallet, &action, pct, bps, deadline).ok()?, &f.p, &wallet, i, sym));
        let unwrapped = as_native.is_some();
        let list = match as_native { Some(l) => l, None if join => bundle(list, &f.p.npm), None => list };
        let joined = list.len() < apart;
        let plan: Vec<crate::sim::Step> = list.iter().map(|x| crate::sim::Step { to: &x.to, data: &x.data, value: 0 }).collect();
        let toks = [f.p.token0.clone(), f.p.token1.clone()];
        let (sims, meta) = futures::join!(crate::sim::steps(ctx.http, chain, &wallet, &plan), token_meta(ctx.http, chain, &toks));
        // The position changed since it was looked at: read it again rather than say no.
        if from_memory && sims.iter().any(|x| x["status"] != "passed") {
            continue;
        }
        if unwrapped && sims.iter().any(|x| x["status"] != "passed") {
            unwrap = false;
            seen = Some(f);
            continue;
        }
        if joined && sims.iter().any(|x| x["status"] != "passed") {
            join = false;
            seen = Some(f);
            continue;
        }
        if !dream && sims.iter().all(|x| x["status"] == "passed") {
            remember(chain, &wallet, id, &npm, &f);
        }
        break (f, list, sims, meta, unwrapped);
    };
    let toks = [f.p.token0.clone(), f.p.token1.clone()];
    let of = |t: &String| meta.get(t).cloned().unwrap_or(("?".into(), 18));
    let (m0, m1) = (of(&toks[0]), of(&toks[1]));
    let pair = format!("{}-{}", m0.0, m1.0);
    let share = match action.as_str() { "remove" => pct / 100.0, "close" => 1.0, _ => 0.0 };
    let (r0, r1) = amounts(&f.p);
    let fees = if f.staked_in.is_none() && share + (action == "collect") as u8 as f64 > 0.0 { 1.0 } else { 0.0 };
    let human = |x: f64, d: u32| round_sig(x / 10f64.powi(d as i32));
    let name = |i: usize, m: &(String, u32)| if unwrapped && pays == Some(i) { sym.to_string() } else { m.0.clone() };
    let receive = json!({ name(0, &m0): human(r0 * share + f.p.fees0 * fees, m0.1), name(1, &m1): human(r1 * share + f.p.fees1 * fees, m1.1) });
    let reward = f.venue.map_or("rewards", |v| v.1);
    let title = match action.as_str() {
        "collect" => format!("Collect fees from {pair}"),
        "remove" if pct < 100.0 => format!("Take {pct}% out of {pair}"),
        "remove" | "close" => format!("Close {pair}"),
        "stake" => format!("Stake {pair} for {reward}"),
        "unstake" => format!("Unstake {pair}"),
        "claim" => format!("Claim {reward} from {pair}"),
        _ => format!("Take {pair} out of auto management"),
    };
    let mut warnings: Vec<String> = Vec::new();
    if let (Some((cut, min)), true) = (f.penalty, f.staked_in.is_some()) {
        warnings.push(format!("Staked recently: leaving or claiming in the next {} cuts up to {cut}% of the {reward} earned.", span(min)));
    }
    if action == "stake" {
        warnings.extend(stake_warnings(ctx.http, &f, reward).await);
    }
    if f.smart.is_some() && matches!(action.as_str(), "close" | "withdraw") {
        warnings.push("Auto management ends for this position.".into());
    }
    if action == "remove" && pct < 100.0 && f.staked_in.is_some() && f.p.protocol == "aerodrome-cl" {
        warnings.push("The old Aerodrome gauge pays nothing any more, so the rest stays unstaked in your wallet.".into());
    }
    if let (Some(i), false, true) = (pays, unwrapped, share > 0.0 || action == "collect") {
        warnings.push(format!("This one arrives as {}, not {sym}: it cannot be unwrapped on the way out here.", if i == 0 { &m0.0 } else { &m1.0 }));
    }
    let txs: Vec<Value> = list
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let mut t = json!({ "step": i + 1, "label": x.label, "chainId": chain, "from": wallet, "to": x.to, "data": x.data, "value": "0x0" });
            if let Some(g) = sims.get(i).and_then(|v| v["gasUsed"].as_u64()) {
                t["gas"] = json!(format!("0x{:x}", g * 13 / 10 + 21_000));
            }
            t
        })
        .collect();
    let mut r = json!({
        "chainId": chain, "wallet": wallet, "action": action, "pair": pair, "dex": f.p.dex, "tokenId": id.to_string(), "positionManager": f.p.npm, "reward": f.venue.map(|v| v.1),
        "heldBy": f.holder(&wallet), "stakedIn": f.staked_in, "slippageBps": bps, "warnings": warnings,
        "simulation": crate::sim::summary(&sims), "transactions": txs, "expiresInSeconds": 1200, "noXp": true,
        "notes": ["Every step was dry run in order, each on the state the step before leaves.", "Nothing was signed or sent. Not financial advice."],
    });
    if share > 0.0 || action == "collect" {
        r["receive"] = receive;
        r["receiveAs"] = json!(if unwrapped { "native" } else { "wrapped" });
    }
    let per: Vec<Option<Value>> = sims.iter().map(|x| Some(x.clone())).collect();
    Ok(crate::signlink::with_sign_link(r, &title, &wallet, &per, None))
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    let base = json!({
        "chain": { "type": "string", "description": "ethereum, base, bnb, robinhood, arc, unichain or solana." },
        "wallet": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "The owner's own wallet, also when a BTB smart wallet or a gauge holds the position." },
        "tokenId": { "type": "string", "description": "The position's number, on Solana its address or its NFT (tokenId from wallet_positions)." },
        "positionManager": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "The contract the position lives in (positionManager from wallet_positions). Optional: without it every DEX on the chain is asked." }
    });
    let mut b = base.clone();
    b["action"] = json!({ "type": "string", "enum": ACTIONS, "description": "collect: fees to the wallet. remove: take percent out (what is left goes back to its gauge or auto management). close: take everything out and close it. stake, unstake, claim: its gauge or farm (Aero, UP, Giga). withdraw: take it out of the BTB smart wallet, which ends auto management." });
    b["percent"] = json!({ "type": "number", "exclusiveMinimum": 0, "maximum": 100, "description": "For remove: how much of the liquidity. Default 100." });
    b["receiveAs"] = json!({ "type": "string", "enum": ["native", "wrapped"], "description": "For collect, remove and close: native pays the wrapped side out as the chain's own coin (ETH instead of WETH), unwrapped in the same transaction. Default: the wrapped token. The result's receiveAs says which it became." });
    b["slippageBps"] = json!({ "type": "integer", "minimum": 1, "maximum": 3000, "description": "How far the price may move before the removal is refused, in bps. Default 100 (300 on Robinhood Chain)." });
    for k in ["fromBin", "toBin"] {
        b[k] = json!({ "type": "integer", "description": "Solana, Meteora only: the price bins this transaction works on, for a position too long for one. The steps of the sign link set it." });
    }
    vec![
        json!({ "name": "position_details", "title": "One LP position, live",
            "description": "One concentrated liquidity position read live from the chain, much faster than wallet_positions: pair, amounts, USD value, range, fees to collect, who holds it (the wallet, its BTB smart wallet, a gauge or a farm), rewards earned, whether it can be staked, and the actions that can be built for it now. Read-only, public data.",
            "inputSchema": { "type": "object", "properties": base, "required": ["chain", "wallet", "tokenId"] }, "annotations": read.clone() }),
        json!({ "name": "build_manage_position", "title": "Manage an LP position (unsigned)",
            "description": "Collect fees from, take liquidity out of, close, stake, unstake or claim the rewards of one LP position, as one list of steps with one sign link. Works wherever the position is: in the wallet, staked in an Aero or UP gauge or Giga's farm, or in the wallet's BTB smart wallet; unstaking and putting the rest back are included. Uniswap V3 and V4, PancakeSwap, SushiSwap, Aero, Aerodrome, UP, Ramses, Giga and Alandale; on Solana, Orca, Raydium, Meteora DLMM and Meteora DAMM v2 positions (collect, remove, close). Every step is dry run; nothing is signed or sent.",
            "inputSchema": { "type": "object", "properties": b, "required": ["chain", "wallet", "tokenId", "action"] }, "annotations": write.clone() }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(protocol: &'static str, smart: bool, staked: bool) -> Found {
        let p = Pos {
            chain: 8453, owner: "0x1".into(), dex: "x", protocol, npm: "0x4857db576ee0e45f10525ec59527bfd10beec60b".into(), id: 7, token0: ZERO.into(), token1: ZERO.into(), fee_or_spacing: 100,
            tick_lower: -100, tick_upper: 100, liquidity: 1_000_000_000_000_000_000, fgi0: vec![], fgi1: vec![], owed0: 0.0, owed1: 0.0, layout: Layout::Slip, pool: None,
            sqrt_price: 2f64.powi(96), tick: 0, fee_ppm: None, fees0: 5.0, fees1: 0.0, staked: None,
        };
        Found { p, smart: smart.then(|| "0x00000000000000000000000000000000000000aa".into()), staked_in: staked.then(|| "0x00000000000000000000000000000000000000bb".into()), target: (!staked).then(|| "0x00000000000000000000000000000000000000bb".into()), venue: venue(protocol), penalty: None, enable: false }
    }
    const W: &str = "0x00000000000000000000000000000000000000cc";
    fn sel(sig: &str) -> String {
        format!("0x{}", selector(sig).trim_start_matches("0x"))
    }

    #[test]
    fn every_place_ends_in_the_wallet() {
        let n = |f: &Found, a: &str, pct: f64| steps(f, W, a, pct, 100, 9).unwrap().len();
        // In the wallet: take out, collect, close. Staked in the smart wallet: unstake, sweep, take the NFT out first.
        assert_eq!(n(&found("aero-cl", false, false), "close", 100.0), 3);
        assert_eq!(n(&found("aero-cl", false, true), "close", 100.0), 4);
        assert_eq!(n(&found("aero-cl", true, true), "close", 100.0), 6);
        // Part of it: the rest goes back to the smart wallet and its gauge.
        assert_eq!(n(&found("aero-cl", true, true), "remove", 50.0), 7);
        assert_eq!(n(&found("uniswap-v4", false, false), "remove", 50.0), 1);
        // The old Aerodrome gauges pay nothing: not staked again.
        assert!(!steps(&found("aerodrome-cl", false, true), W, "remove", 50.0, 100, 9).unwrap().iter().any(|x| x.data.starts_with(&sel("deposit(uint256)"))));
        assert!(steps(&found("aero-cl", false, false), W, "withdraw", 100.0, 100, 9).is_err());
        assert!(steps(&found("aero-cl", false, true), W, "stake", 100.0, 100, 9).is_err());
    }

    #[test]
    fn one_approval_to_leave() {
        let n = |f: &Found, a: &str, pct: f64| bundle(steps(f, W, a, pct, 100, 9).unwrap(), &f.p.npm);
        let c = n(&found("aero-cl", false, false), "close", 100.0);
        assert!(c.len() == 1 && c[0].data.starts_with(&sel("multicall(bytes[])")) && c[0].label.contains("close"));
        assert!(c[0].data.contains(sel("burn(uint256)").trim_start_matches("0x")));
        assert_eq!(n(&found("aero-cl", false, false), "remove", 50.0).len(), 1);
        // Staked in the smart wallet: only the last three join.
        assert_eq!(n(&found("aero-cl", true, true), "close", 100.0).len(), 4);
        assert_eq!(n(&found("aero-cl", false, false), "collect", 0.0).len(), 1);
        assert_eq!(n(&found("uniswap-v4", false, false), "close", 100.0).len(), 1);
    }

    #[test]
    fn eth_comes_out_in_the_same_call() {
        let go = |f: &Found, a: &str, pct: f64| as_coin(steps(f, W, a, pct, 100, 9).unwrap(), &f.p, W, 0, "ETH");
        let has = |x: &S, sig: &str| x.data.contains(sel(sig).trim_start_matches("0x"));
        for (a, pct) in [("collect", 0.0), ("remove", 50.0), ("close", 100.0)] {
            let l = go(&found("aero-cl", false, false), a, pct).unwrap();
            assert!(l.len() == 1 && l[0].data.starts_with(&sel("multicall(bytes[])")) && has(&l[0], "unwrapWETH9(uint256,address)") && has(&l[0], "sweepToken(address,uint256,address)"), "{a}");
            assert_eq!(has(&l[0], "burn(uint256)"), a == "close");
        }
        let l = go(&found("aero-cl", true, true), "close", 100.0).unwrap();
        assert!(l.len() == 4 && l[3].label.ends_with("paid out in ETH"));
        // Collected through the smart wallet's adapter, or by Uniswap V4: stays wrapped.
        assert!(go(&found("aero-cl", true, false), "collect", 0.0).is_none() && go(&found("uniswap-v4", false, false), "close", 100.0).is_none());
    }

    #[test]
    fn aero_claims_its_own_way() {
        let first = |p| steps(&found(p, false, true), W, "claim", 0.0, 100, 9).unwrap().remove(0).data;
        assert!(first("aero-cl").starts_with(&sel("claimEmissions(address,address,uint256[])")));
        assert!(first("up-v3").starts_with(&sel("getReward(uint256)")));
        assert!(first("giga-v3").starts_with(&sel("harvest(uint256,address)")));
    }

    #[test]
    fn minimums_follow_the_range() {
        let f = found("aero-cl", false, false);
        let (a0, a1) = amounts(&f.p);
        let (m0, m1) = minimums(&f.p, f.p.liquidity, 50);
        // A range of 1% each way: half a percent of price takes about half of one side.
        assert!((m0 as f64) < a0 * 0.6 && (m0 as f64) > a0 * 0.4 && (m1 as f64) < a1 * 0.6);
        assert_eq!(pct_of(1000, 25.0), 250);
        assert_eq!(pct_of(u128::MAX, 100.0), u128::MAX);
        assert_eq!(pct_of(10_001, 33.33), 3333);
    }

    #[test]
    fn out_of_range_says_what_must_happen() {
        let mut p = found("aero-cl", false, false).p;
        assert_eq!(idle(&p), None);
        p.tick = -300;
        assert_eq!(idle(&p).unwrap(), "the price rises 2.0%");
        p.tick = 100;
        assert!(idle(&p).unwrap().starts_with("the price falls"));
        assert_eq!((span(20), span(120)), ("20 minutes".into(), "2 hours".into()));
    }

    #[test]
    fn actions_follow_the_place() {
        assert_eq!(found("aero-cl", false, false).actions(), ["collect", "stake", "remove", "close"]);
        assert_eq!(found("aero-cl", true, true).actions(), ["claim", "unstake", "remove", "close", "withdraw"]);
    }
}
