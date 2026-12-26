//! Putting a position under auto management and taking it out again (moved from src/lib/autoRebalance.ts and
//! convex/autoRebalanceActions.ts).
//!
//! `build_auto_manage` builds the owner's steps, dry run in order, and never signs: create or upgrade their BTB smart
//! wallet, move the position in, stake it again, take it out, pay for BTB. `register` then starts the job. It believes
//! nothing the page says: the wallet, the agent, the DEX and who holds the position are read from the chain, and the
//! owner is proven by their session or by their own transaction that moved the position in.

use crate::autolp::{self, plan, Proof, Start};
use crate::launchpads::{calldata, encode, is_addr, keccak, unhex, T};
use crate::positions::mc;
use crate::tools::{bad, opt_str, Ctx, ToolError};
use alloy_primitives::{hex, U256};
use futures::future::join_all;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const FACTORY: &str = "0xc922eb8dcf5d61ceefaece86265f5f0d6dc0ec77";
/// Wallet version 4: the agent may send loose tokens back, only ever to the owner.
const WALLET_V4: &str = "0x46e8403b51c7e2fab5e35aa2f942abac678bf889";
pub const LATEST_VERSION: u64 = 4;
pub const GIGA_FARM: &str = "0x60380925a8b1007f70f60a6a42bffe391374b09a";
/// Tokens one withdrawAll takes.
const MAX_WITHDRAW: usize = 20;
/// Agent actions a wallet allows in a day (UTC). A staked move is three of them.
pub const DAILY_ACTIONS: u64 = 150;
const YEAR_S: i64 = 365 * 86_400;
pub const ACTIONS: [&str; 7] = ["start", "take_out", "send_leftovers", "upgrade", "allow_reward_sales", "raise_limit", "top_up"];

// ---- reading ----

fn word(b: &Option<Vec<u8>>, i: usize) -> Option<U256> {
    b.as_ref()?.get(i * 32..(i + 1) * 32).map(U256::from_be_slice)
}
fn num(b: &Option<Vec<u8>>, i: usize) -> Option<u64> {
    word(b, i).map(|w| w.try_into().unwrap_or(u64::MAX))
}
fn yes(b: &Option<Vec<u8>>) -> bool {
    word(b, 0).is_some_and(|w| !w.is_zero())
}
/// An address, or None for zero and for no answer.
fn who(b: &Option<Vec<u8>>, i: usize) -> Option<String> {
    b.as_ref()?.get(i * 32 + 12..(i + 1) * 32).map(|a| format!("0x{}", hex::encode(a))).filter(|a| a != plan::ZERO)
}
fn ad(x: &str) -> T {
    T::Addr(x.to_lowercase())
}
fn ask(to: &str, sig: &str, a: &[T]) -> (String, Vec<u8>) {
    (to.to_lowercase(), unhex(&calldata(sig, a)))
}
fn silent(chain: i64) -> ToolError {
    ToolError(format!("Could not read {} right now. Try again in a moment.", plan::chain(chain).map_or("the chain", |c| c.name)))
}

/// The owner's BTB smart wallet on a chain, as it is now.
#[derive(Clone, Debug, Default)]
pub struct Auto {
    pub wallet: String,
    pub made: bool,
    /// The wallet's release, or, before it is made, the one the factory would make.
    pub version: u64,
    pub paused: bool,
    agent_until: i64,
    /// Adapters it allows.
    on: Vec<String>,
    pub used: u64,
    pub max: u64,
}

impl Auto {
    fn allows(&self, adapter: &str) -> bool {
        self.on.iter().any(|a| a == adapter)
    }
    /// Whether the owner has to update it (Giga's farm adapter came with an update).
    pub fn old(&self) -> bool {
        self.made && self.version < LATEST_VERSION
    }
}

const ADAPTERS: [&str; 6] = [plan::AERODROME_ADAPTER, plan::UNISWAP_ADAPTER, plan::ALGEBRA_ADAPTER, plan::SWAP_ADAPTER, plan::FARM_ADAPTER, plan::AERO_GAUGE_ADAPTER];

pub async fn auto_wallet(http: &reqwest::Client, chain: i64, owner: &str) -> Result<Auto, ToolError> {
    let r = mc(http, chain, &[ask(FACTORY, "accountOf(address)", &[ad(owner)]), ask(FACTORY, "predictAccount(address)", &[ad(owner)]), ask(FACTORY, "latest()", &[])]).await;
    if r[0].is_none() {
        return Err(silent(chain));
    }
    let Some(wallet) = who(&r[0], 0) else {
        let wallet = who(&r[1], 0).ok_or_else(|| silent(chain))?;
        // The release a new wallet starts on; when the factory does not say, the latest.
        let version = match who(&r[2], 0) {
            Some(l) => num(&mc(http, chain, &[ask(&l, "VERSION()", &[])]).await[0], 0).unwrap_or(1),
            None => LATEST_VERSION,
        };
        return Ok(Auto { wallet, version, ..Default::default() });
    };
    let w = wallet.as_str();
    let mut calls = vec![ask(w, "VERSION()", &[]), ask(w, "paused()", &[]), ask(w, "agentExpiry(address)", &[ad(plan::AGENT)]), ask(w, "actionsToday()", &[]), ask(w, "actionDay()", &[]), ask(w, "maxActionsPerDay()", &[])];
    calls.extend(ADAPTERS.iter().map(|a| ask(w, "adapterCodeHash(address)", &[ad(a)])));
    let r = mc(http, chain, &calls).await;
    // The first release has no VERSION(); every one answers for its agent, so no answer there is a node's fault.
    let Some(until) = num(&r[2], 0) else { return Err(silent(chain)) };
    let today = chrono::Utc::now().timestamp() as u64 / 86_400;
    Ok(Auto {
        version: num(&r[0], 0).unwrap_or(1), paused: yes(&r[1]), agent_until: until.min(i64::MAX as u64) as i64,
        on: ADAPTERS.iter().zip(&r[6..]).filter(|(_, h)| yes(h)).map(|(a, _)| a.to_string()).collect(),
        used: if num(&r[4], 0) == Some(today) { num(&r[3], 0).unwrap_or(0) } else { 0 }, max: num(&r[5], 0).unwrap_or(0),
        made: true, wallet,
    })
}

/// Where a position is now.
#[derive(Clone, Debug, PartialEq)]
enum Held {
    Owner,
    Wallet,
    /// Staked by the owner, or by their BTB smart wallet, in this gauge or farm.
    Staked { by_owner: bool, gauge: String },
}

async fn held(http: &reqwest::Client, chain: i64, pm: &str, id: U256, owner: &str, wallet: &str) -> Result<Held, ToolError> {
    let r = mc(http, chain, &[ask(pm, "ownerOf(uint256)", &[plan::num(id)]), ask(FACTORY, "latest()", &[])]).await;
    let Some(h) = who(&r[0], 0) else {
        return Err(if r[1].is_none() { silent(chain) } else { ToolError(format!("There is no position #{id} there any more.")) });
    };
    if h == owner {
        return Ok(Held::Owner);
    }
    if h == wallet {
        return Ok(Held::Wallet);
    }
    if plan::is_farm(chain, pm) && h == GIGA_FARM {
        let r = mc(http, chain, &[ask(&h, "userPositionInfos(uint256)", &[plan::num(id)])]).await;
        match who(&r[0], 5) {
            Some(u) if u == owner || u == wallet => return Ok(Held::Staked { by_owner: u == owner, gauge: h }),
            _ => {}
        }
    } else {
        let has = |w: &str| ask(&h, "stakedContains(address,uint256)", &[ad(w), plan::num(id)]);
        let r = mc(http, chain, &[has(owner), has(wallet), ask(plan::REGISTRY, "isTarget(address)", &[ad(&h)])]).await;
        if yes(&r[0]) || yes(&r[1]) {
            if !yes(&r[2]) {
                return Err(ToolError("This position is staked in a gauge the BTB smart wallet does not support. Unstake it first.".into()));
            }
            return Ok(Held::Staked { by_owner: yes(&r[0]), gauge: h });
        }
    }
    Err(ToolError(format!("Position #{id} does not belong to this wallet.")))
}

/// Whether a gauge's own voter ended it: it pays nothing then. Only a voter that says so counts.
async fn gauge_dead(http: &reqwest::Client, chain: i64, gauge: &str) -> bool {
    let Some(v) = who(&mc(http, chain, &[ask(gauge, "voter()", &[])]).await[0], 0) else { return false };
    word(&mc(http, chain, &[ask(&v, "isAlive(address)", &[ad(gauge)])]).await[0], 0).is_some_and(|w| w.is_zero())
}

// ---- the steps ----

struct S {
    to: String,
    data: String,
    value: u128,
    label: String,
}
fn s(to: &str, data: String, label: &str) -> S {
    S { to: to.to_lowercase(), data, value: 0, label: label.into() }
}

/// The rules the wallet gets for a DEX: 10 minutes average price, 10 minutes between two moves.
fn lp_config(chain: i64) -> Vec<u8> {
    let (slip, dev) = if chain == 4663 { (300, 500) } else { (100, 300) };
    encode(&[T::U(slip), T::U(600), T::U(600), T::U(dev)])
}
/// The rules for selling staking rewards.
fn swap_config(chain: i64) -> Vec<u8> {
    encode(&[T::Tup(vec![T::U(if chain == 4663 { 300 } else { 100 }), T::U(600), T::U(10), T::Arr(vec![])])])
}
const SETUP: [&str; 5] = [plan::AERODROME_ADAPTER, plan::UNISWAP_ADAPTER, plan::SWAP_ADAPTER, plan::FARM_ADAPTER, plan::AERO_GAUGE_ADAPTER];

fn create(chain: i64, now: i64) -> S {
    let configs = [lp_config(chain), lp_config(chain), swap_config(chain), vec![], vec![]];
    let setup = T::Tup(vec![ad(plan::AGENT), T::U((now + YEAR_S) as u128), T::U(DAILY_ACTIONS as u128), T::Arr(SETUP.iter().map(|a| ad(a)).collect()), T::Arr(configs.into_iter().map(T::Bytes).collect())]);
    s(FACTORY, calldata("createAccount((address,uint64,uint16,address[],bytes[]))", &[setup]), "Create your BTB smart wallet")
}
fn allow(w: &str, adapter: &str, config: Vec<u8>, label: &str) -> S {
    s(w, calldata("setAdapter(address,bool,bytes)", &[ad(adapter), T::Bool(true), T::Bytes(config)]), label)
}
/// To the latest release. Only the owner can, and only while it is paused; it stays paused when it was.
fn upgrade(w: &str, paused: bool, farm: bool) -> Vec<S> {
    let pause = |on: bool, label: &str| s(w, calldata("setPaused(bool)", &[T::Bool(on)]), label);
    let mut out = Vec::new();
    if !paused {
        out.push(pause(true, "Pause for the update"));
    }
    out.push(s(w, calldata("upgradeToAndCall(address,bytes)", &[ad(WALLET_V4), T::Bytes(vec![])]), "Update your BTB smart wallet"));
    if !paused {
        out.push(pause(false, "Resume"));
    }
    if farm {
        out.push(allow(w, plan::FARM_ADAPTER, vec![], "Allow farm staking"));
    }
    out
}
fn update_steps(a: &Auto) -> Vec<S> {
    let farm = !a.allows(plan::FARM_ADAPTER);
    if a.version < LATEST_VERSION {
        upgrade(&a.wallet, a.paused, farm)
    } else if farm {
        vec![allow(&a.wallet, plan::FARM_ADAPTER, vec![], "Allow farm staking")]
    } else {
        vec![]
    }
}
fn sale_steps(a: &Auto, chain: i64) -> Vec<S> {
    if a.allows(plan::SWAP_ADAPTER) { vec![] } else { vec![allow(&a.wallet, plan::SWAP_ADAPTER, swap_config(chain), "Allow selling rewards")] }
}

/// Everything that puts position `id` under auto management, in order. `restake`: the gauge it goes back into.
#[allow(clippy::too_many_arguments)]
fn start_steps(a: &Auto, chain: i64, owner: &str, pm: &str, id: U256, held: &Held, restake: bool, now: i64) -> Result<Vec<S>, String> {
    let adapter = plan::adapter_for(chain, pm).ok_or("Auto management does not support this DEX yet.")?;
    let w = a.wallet.as_str();
    let mut out = Vec::new();
    if a.made {
        out.extend(update_steps(a));
        if a.agent_until < now + 30 * 86_400 {
            out.push(s(w, calldata("setAgent(address,uint64)", &[ad(plan::AGENT), T::U((now + YEAR_S) as u128)]), "Allow the BTB agent"));
        }
    } else {
        out.push(create(chain, now));
        // Made on an older release while the factory waits for the new one.
        if a.version < LATEST_VERSION {
            out.extend(upgrade(w, false, false));
        }
    }
    if if a.made { !a.allows(adapter) } else { !SETUP.contains(&adapter) } {
        out.push(allow(w, adapter, lp_config(chain), "Turn on this DEX"));
    }
    if a.made {
        out.extend(sale_steps(a, chain));
    }
    let gauge = match held {
        Held::Staked { gauge, by_owner: true } => {
            let data = if gauge == GIGA_FARM { calldata("withdraw(uint256,address)", &[plan::num(id), ad(owner)]) } else { calldata("withdraw(uint256)", &[plan::num(id)]) };
            out.push(s(gauge, data, "Unstake"));
            Some(gauge).filter(|_| restake)
        }
        _ => None,
    };
    if matches!(held, Held::Owner | Held::Staked { by_owner: true, .. }) {
        out.push(s(pm, calldata("safeTransferFrom(address,address,uint256)", &[ad(owner), ad(w), plan::num(id)]), "Move the position into your BTB smart wallet"));
    }
    if let Some(g) = gauge {
        let stake = plan::stake_adapter(chain, pm);
        // A wallet from before Aero's gauges.
        if a.made && stake == plan::AERO_GAUGE_ADAPTER && !a.allows(stake) {
            out.push(allow(w, stake, vec![], "Allow Aero staking"));
        }
        out.push(s(w, plan::run(stake, plan::gauge(plan::STAKE, g, id)), "Stake it again"));
    }
    Ok(out)
}

/// The position out of the BTB smart wallet. The spare tokens follow (`leftovers`).
fn out_steps(a: &Auto, chain: i64, pm: &str, id: U256, held: &Held) -> Vec<S> {
    let w = a.wallet.as_str();
    let mut out = Vec::new();
    if let Held::Staked { gauge, by_owner: false } = held {
        out.push(s(w, plan::run(plan::stake_adapter(chain, pm), plan::gauge(plan::UNSTAKE, gauge, id)), "Unstake"));
    }
    if matches!(held, Held::Wallet | Held::Staked { by_owner: false, .. }) {
        out.push(s(w, calldata("withdrawNft(address,uint256)", &[ad(pm), plan::num(id)]), "Send the position to your wallet"));
    }
    out
}

/// ERC-20s a wallet holds by the chain's explorer, without the ones it calls scams. Empty when it does not answer.
async fn indexed(http: &reqwest::Client, chain: i64, wallet: &str) -> Vec<String> {
    let host = if chain == 4663 { "robinhoodchain" } else { "base" };
    let Some(v) = crate::positions::blockscout_get(http, &format!("https://{host}.blockscout.com/api/v2/addresses/{wallet}/token-balances")).await else { return vec![] };
    v.as_array().into_iter().flatten().filter(|t| t["token"]["type"] == "ERC-20" && t["token"]["reputation"] != "scam").filter_map(|t| t["token"]["address_hash"].as_str()).filter(|t| is_addr(t)).map(str::to_lowercase).collect()
}

/// Every spare token and coin of the BTB smart wallet, to its owner. The known ones always go; any other only when a
/// market prices it, so spam stays behind. `gauge`: where the position was staked a step before.
async fn leftovers(http: &reqwest::Client, chain: i64, a: &Auto, owner: &str, place: Option<(&str, U256)>, gauge: Option<&str>) -> Vec<S> {
    let c = plan::chain(chain).expect("a chain auto management runs on");
    let mut known: Vec<String> = vec![c.weth.into()];
    let add = |list: &mut Vec<String>, t: String| if !list.contains(&t) { list.push(t) };
    for t in c.stables.iter().copied().chain([c.reward.0]).chain((chain == 4663).then_some(plan::GIGA)) {
        add(&mut known, t.to_string());
    }
    let mut reward: Option<(String, U256)> = None;
    if let Some((pm, id)) = place {
        let r = mc(http, chain, &[ask(pm, "positions(uint256)", &[plan::num(id)])]).await;
        for i in [2, 3] {
            if let Some(t) = who(&r[0], i) {
                add(&mut known, t);
            }
        }
        if let Some(g) = gauge {
            let farm = g == GIGA_FARM;
            let due = if farm { ask(g, "pendingReward(uint256)", &[plan::num(id)]) } else { ask(g, "earned(address,uint256)", &[ad(&a.wallet), plan::num(id)]) };
            let r = mc(http, chain, &[ask(g, "rewardToken()", &[]), due]).await;
            // Aero's newer gauges do not say what they pay.
            let token = if farm { None } else { who(&r[0], 0) }.or(plan::reward_for(chain, pm).map(|t| t.0.to_string()));
            for t in token.iter().cloned() {
                add(&mut known, t);
            }
            reward = token.map(|t| (t, word(&r[1], 0).unwrap_or_default()));
        }
    }
    if place.is_none() && let Some(t) = plan::reward_for(chain, plan::AERO_PM) {
        add(&mut known, t.0.into());
    }
    let mut unknown = Vec::new();
    for t in indexed(http, chain, &a.wallet).await {
        if !known.contains(&t) {
            add(&mut unknown, t);
        }
    }
    if !unknown.is_empty() {
        let prices = crate::portfolio::prices(http, &unknown.iter().map(|t| (chain, t.clone())).collect::<Vec<_>>()).await;
        unknown.retain(|t| prices.get(&(chain, t.clone())).is_some_and(|p| *p > 0.0));
    }
    let all: Vec<String> = known.into_iter().chain(unknown).collect();
    if a.version >= 3 {
        return sweep_all(&a.wallet, &all);
    }
    // Releases 1 and 2 send one token at a time, and one that cannot be moved would stop the rest: each is tried alone.
    let mut calls: Vec<_> = all.iter().map(|t| ask(t, "balanceOf(address)", &[ad(&a.wallet)])).collect();
    calls.push(ask("0xca11bde05977b3631167028862be2a173976ca11", "getEthBalance(address)", &[ad(&a.wallet)]));
    let r = mc(http, chain, &calls).await;
    let mut out: Vec<S> = join_all(all.iter().zip(&r).map(|(t, b)| {
        let due = reward.as_ref().filter(|x| x.0 == *t).map(|x| x.1);
        let sum = word(b, 0).unwrap_or_default() + due.unwrap_or_default();
        async move {
            let x = s(&a.wallet, calldata("withdraw(address,uint256)", &[ad(t), plan::num(sum)]), "Send spare tokens to your wallet");
            if sum.is_zero() {
                return None;
            }
            // Rewards an earlier step pays are not there yet, so trying it now says nothing.
            let fine = due.is_some() || crate::sim::steps(http, chain, owner, &[crate::sim::Step { to: &x.to, data: &x.data, value: 0 }]).await.iter().all(|v| v["status"] == "passed");
            fine.then_some(x)
        }
    }))
    .await
    .into_iter()
    .flatten()
    .collect();
    if let Some(eth) = word(&r[all.len()], 0).filter(|e| !e.is_zero()) {
        out.push(s(&a.wallet, calldata("withdrawNative(uint256)", &[plan::num(eth)]), "Send spare ETH to your wallet"));
    }
    out
}

/// From release 3: the wallet reads each balance itself when it runs, so rewards an earlier step pays are in it, and its
/// coin goes along.
fn sweep_all(w: &str, tokens: &[String]) -> Vec<S> {
    let one = |t: &[String]| s(w, calldata("withdrawAll(address[])", &[T::Arr(t.iter().map(|x| ad(x)).collect())]), "Send spare tokens to your wallet");
    if tokens.is_empty() { vec![one(&[])] } else { tokens.chunks(MAX_WITHDRAW).map(one).collect() }
}

// ---- the tool ----

fn arg_chain(a: &Map<String, Value>) -> Result<i64, ToolError> {
    let c = match a.get("chain") {
        Some(Value::Number(n)) => n.to_string(),
        _ => opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?,
    };
    crate::lite::token_chain_id(&c).ok_or_else(|| bad(format!("Unknown chain \"{c}\".")))
}

fn arg_id(v: Option<&Value>) -> Option<U256> {
    match v? {
        Value::String(x) if !x.trim().is_empty() && x.trim().bytes().all(|b| b.is_ascii_digit()) => x.trim().parse().ok(),
        v => v.as_u64().map(U256::from),
    }
    // The database and the position reads count up to 128 bits; no position manager is near that.
    .filter(|x| *x <= U256::from(u128::MAX))
}

/// `build_auto_manage`.
pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    build_for(a, ctx.http).await
}

async fn build_for(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let action = opt_str(a, "action")?.ok_or_else(|| bad("action is required"))?;
    if !ACTIONS.contains(&action.as_str()) {
        return Err(bad(format!("action must be one of {}", ACTIONS.join(", "))));
    }
    let chain = arg_chain(a)?;
    let owner = opt_str(a, "wallet")?.unwrap_or_default().trim().to_lowercase();
    if !is_addr(&owner) {
        return Err(bad("wallet must be a 0x address"));
    }
    if action == "top_up" {
        return top_up(a, http, chain, &owner).await;
    }
    let c = plan::chain(chain).ok_or_else(|| ToolError("Auto management runs on Base and Robinhood Chain.".into()))?;
    let auto = auto_wallet(http, chain, &owner).await?;
    let now = chrono::Utc::now().timestamp();
    let made = || if auto.made { Ok(()) } else { Err(ToolError(format!("This wallet has no BTB smart wallet on {} yet.", c.name))) };
    let mut extra = json!({});
    let mut warnings: Vec<String> = Vec::new();
    let (title, list) = match action.as_str() {
        "start" | "take_out" => {
            let id = arg_id(a.get("tokenId")).ok_or_else(|| bad("tokenId is required: the position's number, from wallet_positions"))?;
            let pm = opt_str(a, "positionManager")?.unwrap_or_default().trim().to_lowercase();
            if plan::adapter_for(chain, &pm).is_none() {
                return Err(ToolError("Auto management works with Aero, Aerodrome and Uniswap V3 positions on Base, and Aero, UP, Giga, Alandale and Uniswap V3 positions on Robinhood Chain. Send positionManager from wallet_positions.".into()));
            }
            let nid = [id.to::<u128>()];
            let (h, p) = futures::join!(held(http, chain, &pm, id, &owner, &auto.wallet), crate::positions::read_exact(http, chain, &pm, &nid));
            let h = h?;
            let p = p.ok().and_then(|mut v| v.pop());
            let pair = p.as_ref().map_or("this position".to_string(), |p| format!("{}-{}", p.sym0, p.sym1));
            extra = json!({ "tokenId": id.to_string(), "positionManager": pm, "pair": pair });
            let staked = if let Held::Staked { gauge, .. } = &h { Some(gauge.clone()) } else { None };
            if action == "start" {
                let p = p.ok_or_else(|| silent(chain))?;
                if p.liquidity == 0 {
                    return Err(ToolError("This position is empty.".into()));
                }
                let restake = match &staked { Some(g) => !gauge_dead(http, chain, g).await, None => false };
                if staked.is_some() && !restake && h != (Held::Staked { by_owner: false, gauge: staked.clone().unwrap_or_default() }) {
                    warnings.push("Its gauge pays nothing any more, so it is not staked again.".into());
                }
                extra["gauge"] = json!(staked.filter(|_| restake));
                extra["cost"] = cost(chain);
                (format!("Start auto rebalance for {pair}"), start_steps(&auto, chain, &owner, &pm, id, &h, restake, now).map_err(ToolError)?)
            } else {
                made()?;
                if matches!(h, Held::Staked { by_owner: true, .. }) {
                    return Err(ToolError("This position is not in your BTB smart wallet: you staked it yourself.".into()));
                }
                let mut l = out_steps(&auto, chain, &pm, id, &h);
                l.extend(leftovers(http, chain, &auto, &owner, Some((&pm, id)), staked.as_deref()).await);
                warnings.push("Auto rebalance ends for this position.".into());
                (format!("Take {pair} out of auto rebalance"), l)
            }
        }
        "send_leftovers" => {
            made()?;
            ("Send spare tokens to your wallet".to_string(), leftovers(http, chain, &auto, &owner, None, None).await)
        }
        "upgrade" => {
            made()?;
            (format!("Update your BTB smart wallet on {}", c.name), update_steps(&auto))
        }
        "allow_reward_sales" => {
            made()?;
            ("Allow selling rewards".to_string(), sale_steps(&auto, chain))
        }
        _ => {
            made()?;
            let l = if auto.max >= DAILY_ACTIONS { vec![] } else { vec![s(&auto.wallet, calldata("setMaxActionsPerDay(uint16)", &[T::U(DAILY_ACTIONS as u128)]), "Raise the daily limit")] };
            (format!("Allow {DAILY_ACTIONS} agent actions a day"), l)
        }
    };
    extra["smartWallet"] = json!(auto.wallet);
    extra["createsWallet"] = json!(action == "start" && !auto.made);
    finish(http, chain, &owner, &action, &title, list, warnings, extra).await
}

/// Dry runs the steps in order and puts the sign link on them. Without a step to sign: `ready`.
#[allow(clippy::too_many_arguments)]
async fn finish(http: &reqwest::Client, chain: i64, owner: &str, action: &str, title: &str, list: Vec<S>, warnings: Vec<String>, extra: Value) -> Result<Value, ToolError> {
    let mut r = json!({ "chainId": chain, "wallet": owner, "action": action, "warnings": warnings });
    for (k, v) in extra.as_object().into_iter().flatten() {
        r[k.as_str()] = v.clone();
    }
    if list.is_empty() {
        r["ready"] = json!(true);
        r["transactions"] = json!([]);
        r["note"] = json!("Nothing to sign: this is set up already.");
        return Ok(r);
    }
    let steps: Vec<crate::sim::Step> = list.iter().map(|x| crate::sim::Step { to: &x.to, data: &x.data, value: x.value }).collect();
    let sims = crate::sim::steps(http, chain, owner, &steps).await;
    r["transactions"] = list.iter().zip(&sims).enumerate().map(|(i, (x, sim))| {
        let mut t = json!({ "step": i + 1, "label": x.label, "chainId": chain, "from": owner, "to": x.to, "data": x.data, "value": format!("0x{:x}", x.value) });
        if let Some(g) = sim["gasUsed"].as_u64() {
            t["gas"] = json!(format!("0x{:x}", g * 13 / 10 + 21_000));
        }
        t
    }).collect();
    r["simulation"] = crate::sim::summary(&sims);
    r["expiresInSeconds"] = json!(1200);
    r["noXp"] = json!(true);
    r["notes"] = json!(["Every step was dry run in order, each on the state the step before leaves.", "Nothing was signed or sent. Not financial advice."]);
    let per: Vec<Option<Value>> = sims.into_iter().map(Some).collect();
    Ok(crate::signlink::with_sign_link(r, title, owner, &per, None))
}

/// What looking after a position costs on a chain, in the words and numbers every page shows.
pub fn cost(chain: i64) -> Value {
    json!({
        "checkBtb": plan::CHECK_BTB, "moveBtb": plan::action_btb(chain), "moveUsd": plan::chain(chain).map(|c| c.action_usd), "compoundMinUsd": plan::chain(chain).map(|_| plan::compound_min_usd(chain)),
        "every": plan::INTERVALS.iter().map(|m| json!({ "minutes": m, "label": crate::autotools::interval_label(*m as u64), "btbPerDay": 1440 / m * plan::CHECK_BTB })).collect::<Vec<_>>(),
    })
}

/// A payment for BTB: one transfer from the owner's own wallet to the BTB Safe, credited by its hash (POST
/// /api/v1/btb-balance/topup).
async fn top_up(a: &Map<String, Value>, http: &reqwest::Client, chain: i64, owner: &str) -> Result<Value, ToolError> {
    let token = opt_str(a, "token")?.unwrap_or_else(|| "ETH".into());
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let p = crate::btbbal::payment(chain, &token, &amount).map_err(ToolError)?;
    // The credit goes to the wallet that sends the transaction. A contract wallet's is sent by somebody else, so its
    // money would arrive and count for nobody.
    let code = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getCode", "params": [owner, "latest"] }), Duration::from_secs(10)).await.map_err(|_| ToolError("Could not check this wallet right now. Try again in a moment.".into()))?;
    let code = code["result"].as_str().ok_or_else(|| ToolError("Could not check this wallet right now. Try again in a moment.".into()))?.to_lowercase();
    if code.len() > 2 && !code.starts_with("0xef0100") {
        return Err(ToolError("A Safe or other contract wallet cannot top up: the payment has to come straight from a normal wallet.".into()));
    }
    let x = S { to: p.to, data: p.data, value: p.value, label: format!("Pay {} {} for BTB", p.amount, p.symbol) };
    let title = x.label.clone();
    finish(http, chain, owner, "top_up", &title, vec![x], vec![], json!({ "pay": { "symbol": p.symbol, "amount": p.amount, "usd": (p.usd * 100.0).round() / 100.0 }, "creditsBtb": p.btb })).await
}

// ---- starting the job ----

/// One question to one node, so an answer that lags behind is not mixed with a newer one.
async fn at_node(http: &reqwest::Client, url: &str, calls: &[(String, Vec<u8>)]) -> Result<Vec<Option<Vec<u8>>>, String> {
    let body: Vec<Value> = calls.iter().enumerate().map(|(i, (to, d))| json!({ "jsonrpc": "2.0", "id": i, "method": "eth_call", "params": [{ "to": to, "data": format!("0x{}", hex::encode(d)) }, "latest"] })).collect();
    join_all(body.iter().map(|b| async move {
        let v: Value = http.post(url).json(b).timeout(Duration::from_secs(8)).send().await.map_err(|_| SILENT)?.json().await.map_err(|_| SILENT)?;
        match v["result"].as_str() {
            Some(r) => Ok(Some(unhex(r)).filter(|b| b.len() >= 32)),
            // Only a contract that refused is an answer.
            None if v["error"]["message"].as_str().is_some_and(|m| m.to_lowercase().contains("revert")) => Ok(None),
            None => Err(SILENT.to_string()),
        }
    }))
    .await
    .into_iter()
    .collect()
}
const SILENT: &str = "Could not read the chain yet. Trying again.";

fn nodes(chain: i64) -> Vec<&'static str> {
    #[cfg(test)]
    if let Some(u) = crate::rpcpool::test_fork(chain) {
        return vec![u];
    }
    let mut l: Vec<&'static str> = plan::chain(chain).map(|c| c.send.to_vec()).unwrap_or_default();
    for u in crate::rpcpool::nodes(chain).into_iter().take(3) {
        if !l.contains(&u) {
            l.push(u);
        }
    }
    l
}

/// The auto wallet that holds the position and the gauge it is staked in, by one node.
async fn seen_by(http: &reqwest::Client, url: &str, chain: i64, owner: &str, pm: &str, id: U256, adapter: &str) -> Result<(String, Option<String>), String> {
    let r = at_node(http, url, &[ask(FACTORY, "accountOf(address)", &[ad(owner)]), ask(pm, "ownerOf(uint256)", &[plan::num(id)])]).await?;
    let wallet = who(&r[0], 0).ok_or("Your BTB smart wallet is not created on this chain yet.")?;
    let holder = who(&r[1], 0).ok_or("The position is not in your BTB smart wallet yet.")?;
    let w = wallet.as_str();
    let farm = plan::is_farm(chain, pm);
    let stake = if farm { ask(&holder, "userPositionInfos(uint256)", &[plan::num(id)]) } else { ask(&holder, "stakedContains(address,uint256)", &[ad(w), plan::num(id)]) };
    let r = at_node(http, url, &[ask(w, "agentExpiry(address)", &[ad(plan::AGENT)]), ask(w, "adapterCodeHash(address)", &[ad(adapter)]), stake, ask(plan::REGISTRY, "isTarget(address)", &[ad(&holder)])]).await?;
    if num(&r[0], 0).unwrap_or(0) < chrono::Utc::now().timestamp() as u64 + 86_400 {
        return Err("The BTB agent is not allowed in your BTB smart wallet yet.".into());
    }
    if !yes(&r[1]) {
        return Err("This DEX is not turned on in your BTB smart wallet yet.".into());
    }
    if holder == wallet {
        return Ok((wallet, None));
    }
    let staked = if farm { holder == GIGA_FARM && who(&r[2], 5).as_deref() == Some(w) } else { yes(&r[2]) && yes(&r[3]) };
    if staked { Ok((wallet, Some(holder))) } else { Err("The position is not in your BTB smart wallet yet.".into()) }
}

/// The first node that already shows all of it: a node can lag behind, never run ahead.
async fn verify(http: &reqwest::Client, chain: i64, owner: &str, pm: &str, id: U256) -> Result<(String, Option<String>), String> {
    let adapter = plan::adapter_for(chain, pm).ok_or("Auto management does not support this position.")?;
    let mut all = join_all(nodes(chain).into_iter().map(|u| seen_by(http, u, chain, owner, pm, id, adapter))).await;
    if let Some(i) = all.iter().position(Result::is_ok) {
        return all.swap_remove(i);
    }
    let why: Vec<String> = all.into_iter().filter_map(Result::err).collect();
    Err(why.iter().find(|w| *w != SILENT).or(why.first()).cloned().unwrap_or_else(|| SILENT.into()))
}

/// Whether this receipt shows the owner putting the position into their auto wallet: the last move of it in there came
/// from the owner, or it was made there by the wallet itself. Anybody can make a position straight into someone's auto
/// wallet; nobody else can make such a receipt.
fn moved_in(receipt: &Value, pm: &str, id: U256, wallet: &str, owner: &str) -> bool {
    let low = |v: &Value| v.as_str().unwrap_or("").to_lowercase();
    let person = |v: &Value| low(v).get(26..).map(|a| format!("0x{a}")).unwrap_or_default();
    let transfer = format!("0x{}", hex::encode(keccak(b"Transfer(address,address,uint256)")));
    let logs = || receipt["logs"].as_array().into_iter().flatten();
    if receipt["status"] != "0x1" {
        return false;
    }
    let last = logs().filter(|l| low(&l["address"]) == pm && low(&l["topics"][0]) == transfer && low(&l["topics"][3]) == format!("0x{id:064x}") && person(&l["topics"][2]) == wallet).last();
    match last.map(|l| person(&l["topics"][1])) {
        Some(from) if from == owner => true,
        Some(from) => from == plan::ZERO && logs().any(|l| low(&l["address"]) == wallet),
        None => false,
    }
}

/// When the owner moved it in (ms), by one of these transactions. None: none of them shows it.
async fn moved_at(http: &reqwest::Client, chain: i64, hashes: &[String], pm: &str, id: U256, wallet: &str, owner: &str) -> Result<Option<i64>, String> {
    let mut waiting = false;
    for h in hashes {
        let found = join_all(nodes(chain).into_iter().map(|u| async move {
            let ask = |method: &'static str, params: Value| async move {
                http.post(u).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).timeout(Duration::from_secs(8)).send().await.ok()?.json::<Value>().await.ok().map(|v| v["result"].clone()).filter(|v| v.is_object())
            };
            let r = ask("eth_getTransactionReceipt", json!([h])).await?;
            let b = ask("eth_getBlockByNumber", json!([r["blockNumber"], false])).await?;
            let at = i64::from_str_radix(b["timestamp"].as_str()?.trim_start_matches("0x"), 16).ok()?;
            Some((r, at * 1000))
        })).await.into_iter().flatten().next();
        match found {
            Some((r, at)) if moved_in(&r, pm, id, wallet, owner) => return Ok(Some(at)),
            Some(_) => {}
            None => waiting = true,
        }
    }
    if waiting { Err("The move is not visible yet.".into()) } else { Ok(None) }
}

/// Why a start was refused, and whether asking again in a moment can help.
pub struct Refused {
    pub why: String,
    pub retry: bool,
    pub sign_in: bool,
}
impl From<String> for Refused {
    fn from(why: String) -> Self {
        let retry = why == SILENT || why.ends_with(" yet.") || why.starts_with("could not read");
        Refused { why, retry, sign_in: false }
    }
}
impl From<&str> for Refused {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}

/// POST /api/v1/auto-manage/start {chainId, positionManager, tokenId, every, compound, wallet?, tx?}: starts the job of a
/// position that is in the owner's BTB smart wallet. `session` is the wallet that signed in; without it `wallet` and the
/// transactions that moved the position in prove the owner, and then nothing that runs already is changed.
pub async fn register(http: &reqwest::Client, session: Option<String>, v: &Value) -> Result<Value, Refused> {
    let given = v["wallet"].as_str().map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty());
    let session = session.map(|w| w.to_lowercase());
    let owner = given.or(session.clone()).ok_or("Send wallet, the owner's address.")?;
    let signed = session.as_deref() == Some(owner.as_str());
    let chain = v["chainId"].as_i64().or_else(|| v["chainId"].as_str().and_then(|x| x.parse().ok())).unwrap_or(0);
    let pm = v["positionManager"].as_str().unwrap_or("").trim().to_lowercase();
    let id = arg_id(v.get("tokenId")).ok_or("Send tokenId, the position's number.")?;
    let every = if v["every"].is_null() { 60 } else { v["every"].as_i64().or_else(|| v["every"].as_str().and_then(|x| x.parse().ok())).unwrap_or(0) };
    if !is_addr(&owner) || plan::adapter_for(chain, &pm).is_none() {
        return Err("Auto management does not support this position.".into());
    }
    if !plan::INTERVALS.contains(&every) {
        return Err("Pick one of the listed intervals.".into());
    }
    let hashes: Vec<String> = match &v["tx"] {
        Value::String(x) => vec![x.clone()],
        Value::Array(l) => l.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    }.into_iter().map(|h| h.trim().to_lowercase()).filter(|h| h.len() == 66 && h.starts_with("0x") && h[2..].bytes().all(|b| b.is_ascii_hexdigit())).take(8).collect();
    let need = || Refused { why: "Sign in with the wallet that owns the position first.".into(), retry: false, sign_in: true };
    if !signed && hashes.is_empty() {
        return Err(need());
    }
    let (wallet, gauge) = verify(http, chain, &owner, &pm, id).await?;
    let proof = if signed { Proof::Signed } else { Proof::Moved(moved_at(http, chain, &hashes, &pm, id, &wallet, &owner).await?.ok_or_else(need)?) };
    let p = crate::positions::read_exact(http, chain, &pm, &[id.to::<u128>()]).await?.pop().ok_or("could not read the position")?;
    if p.liquidity == 0 {
        return Err("This position is empty.".into());
    }
    let short = |x: &str| x.chars().take(20).collect::<String>();
    let label = format!("{} / {} on {}", short(&p.sym0), short(&p.sym1), plan::chain(chain).map_or("chain", |c| c.name));
    let start = Start { address: owner.clone(), wallet, chain, pm, token: id.to_string(), label, gauge, every, compound: v["compound"] == true };
    let job = autolp::begin(&start, proof).await.map_err(|why| { let sign_in = why.contains("Sign in"); Refused { retry: !sign_in && !why.contains("cannot be started"), sign_in, why } })?;
    Ok(json!({ "ok": true, "id": job, "position": autolp::jobs_of(&owner).await.unwrap_or_default().into_iter().find(|j| j["id"] == job) }))
}

/// POST /api/v1/auto-manage/{id}/left: the position was taken out, so its job ends now instead of at the next checks.
/// Nobody has to be signed in: only the chain is believed, and only when the position is back with its owner.
pub async fn left(http: &reqwest::Client, id: &str) -> Result<Value, Refused> {
    let Some((owner, _, chain, pm, token, _)) = autolp::place_of(id).await? else { return Ok(json!({ "ok": true, "stopped": true })) };
    let n: U256 = token.parse().map_err(|_| "bad position id")?;
    let q = [ask(&pm, "ownerOf(uint256)", &[plan::num(n)])];
    let home = join_all(nodes(chain).into_iter().map(|u| at_node(http, u, &q))).await.into_iter().flatten().any(|r| who(&r[0], 0).as_deref() == Some(owner.as_str()));
    if !home {
        return Err("The position is not back in your wallet yet.".into());
    }
    Ok(json!({ "ok": true, "stopped": autolp::taken_out(id, &token).await? }))
}

// ---- what the page shows besides the jobs ----

/// Where a job stands, in one sentence, and how it feels: good, wait, off or quiet. What the chain says now wins over the
/// last check's note, which can be a day old.
pub fn state(j: &Value, in_range: Option<bool>) -> (String, &'static str) {
    let note = |other: &str| j["note"].as_str().filter(|n| !n.is_empty()).unwrap_or(other).to_string();
    if j["active"] != true {
        return (note("Paused."), "off");
    }
    match j["status"].as_str().unwrap_or("") {
        "short" => return (note("Out of range. Top up so it can be moved."), "wait"),
        "waiting" if in_range != Some(true) => return (note("Out of range, waiting for the price to settle."), "wait"),
        _ => {}
    }
    if j["lastCheckedAt"].as_f64().unwrap_or(0.0) <= 0.0 {
        return ("Starting. The first check runs in a few seconds.".into(), "quiet");
    }
    match in_range.or_else(|| j["lastInRange"].as_bool()) {
        Some(false) => ("Out of range. The next check moves it back.".into(), "wait"),
        Some(true) => ("In range, earning.".into(), "good"),
        None => (note("Waiting for the next check."), "quiet"),
    }
}

/// Whether each job's position is in range now; None where the chain did not answer.
pub async fn in_range(http: &reqwest::Client, jobs: &[Value]) -> Vec<Option<bool>> {
    join_all(jobs.iter().map(|j| async move {
        let id: u128 = j["tokenId"].as_str()?.parse().ok()?;
        let p = crate::positions::read_exact(http, j["chainId"].as_f64()? as i64, j["positionManager"].as_str()?, &[id]).await.ok()?.pop()?;
        Some(p.liquidity > 0 && p.tick >= p.tick_lower && p.tick < p.tick_upper)
    }))
    .await
}

/// The owner's BTB smart wallets on the chains of these jobs, with what needs the owner.
pub async fn wallets(http: &reqwest::Client, owner: &str, jobs: &[Value]) -> Vec<Value> {
    join_all(plan::CHAINS.iter().filter(|c| jobs.iter().any(|j| j["chainId"].as_f64() == Some(c.id as f64))).map(|c| async move {
        let a = auto_wallet(http, c.id, owner).await.ok().filter(|a| a.made)?;
        let days = (a.agent_until - chrono::Utc::now().timestamp()) / 86_400;
        Some(json!({
            "chainId": c.id, "chain": c.name, "wallet": a.wallet, "version": a.version, "latestVersion": LATEST_VERSION, "needsUpdate": a.old(), "paused": a.paused, "agentDaysLeft": days.max(0),
            "actionsToday": a.used, "actionsPerDay": a.max, "nearLimit": a.max < DAILY_ACTIONS && a.used * 4 >= a.max * 3,
        }))
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

/// Position managers auto management knows on a chain.
pub fn managers(chain: i64) -> Vec<String> {
    crate::positions::DEXES.iter().filter(|d| d.chain == chain && plan::adapter_for(chain, d.npm).is_some()).map(|d| d.npm.to_lowercase()).collect()
}

/// Positions a wallet could put under auto management: its own, staked or not, and those that sit in its BTB smart wallet
/// without a job (a start that was not finished, or one that stopped).
pub async fn can_start(ctx: &Ctx<'_>, owner: &str, jobs: &[Value]) -> Vec<Value> {
    let one = |chain: &'static plan::Chain| async move {
        let args: Map<String, Value> = [("address", json!(owner)), ("chain", json!(chain.id.to_string()))].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let (mine, inside) = futures::join!(crate::positions::wallet_positions(&args, ctx), async {
            let a = auto_wallet(ctx.http, chain.id, owner).await.ok().filter(|a| a.made)?;
            Some(join_all(managers(chain.id).into_iter().map(|pm| { let w = a.wallet.clone(); async move {
                let n = num(&mc(ctx.http, chain.id, &[ask(&pm, "balanceOf(address)", &[ad(&w)])]).await[0], 0).unwrap_or(0).min(50);
                let ids = mc(ctx.http, chain.id, &(0..n).map(|i| ask(&pm, "tokenOfOwnerByIndex(address,uint256)", &[ad(&w), T::U(i as u128)])).collect::<Vec<_>>()).await;
                ids.iter().filter_map(|b| word(b, 0)).filter(|x| *x <= U256::from(u128::MAX)).map(|x| (pm.clone(), x)).collect::<Vec<_>>()
            } })).await.concat())
        });
        let mut out: Vec<Value> = Vec::new();
        for p in mine.ok().and_then(|v| v["positions"].as_array().cloned()).unwrap_or_default() {
            let pm = p["positionManager"].as_str().unwrap_or("").to_lowercase();
            if p["closed"] == true || p["heldBy"] != "wallet" || plan::adapter_for(chain.id, &pm).is_none() {
                continue;
            }
            out.push(json!({ "chainId": chain.id, "chain": chain.name, "tokenId": p["tokenId"], "positionManager": pm, "pair": p["pair"], "dex": p["dex"], "valueUsd": p["valueUsd"], "inRange": p["inRange"], "staked": p["staked"].is_object(), "inSmartWallet": false }));
        }
        for (pm, id) in inside.unwrap_or_default() {
            if let Ok(Some(p)) = crate::positions::read_exact(ctx.http, chain.id, &pm, &[id.to::<u128>()]).await.map(|mut v| v.pop()) && p.liquidity > 0 {
                out.push(json!({ "chainId": chain.id, "chain": chain.name, "tokenId": id.to_string(), "positionManager": pm, "pair": format!("{}-{}", p.sym0, p.sym1), "dex": crate::positions::DEXES.iter().find(|d| d.chain == chain.id && d.npm.eq_ignore_ascii_case(&pm)).map(|d| d.label), "valueUsd": null, "inRange": p.tick >= p.tick_lower && p.tick < p.tick_upper, "staked": false, "inSmartWallet": true }));
            }
        }
        out
    };
    let managed = |p: &Value| jobs.iter().any(|j| j["chainId"].as_f64() == p["chainId"].as_f64() && j["tokenId"] == p["tokenId"] && j["positionManager"].as_str().unwrap_or("").eq_ignore_ascii_case(p["positionManager"].as_str().unwrap_or("")));
    let mut all: Vec<Value> = join_all(plan::CHAINS.iter().map(one)).await.concat();
    all.retain(|p| !managed(p));
    all.sort_by(|a, b| (b["inSmartWallet"] == true, b["valueUsd"].as_f64().unwrap_or(0.0)).partial_cmp(&(a["inSmartWallet"] == true, a["valueUsd"].as_f64().unwrap_or(0.0))).unwrap_or(std::cmp::Ordering::Equal));
    all
}

pub fn definition(write: &Value) -> Value {
    json!({ "name": "build_auto_manage", "title": "Start or stop auto rebalance (unsigned)",
        "description": "Every step an owner signs for BTB auto rebalance, as one dry run and one sign link. start: create or update the owner's BTB smart wallet, move the position in and stake it again when it was staked; after it confirms, POST /api/v1/auto-manage/start with the transaction hashes starts the checks. take_out: the position and every spare token back to the owner, which ends it. send_leftovers, upgrade, allow_reward_sales, raise_limit: the smart wallet's own upkeep. top_up: pay ETH, USDC, USDG, USDT or BTB for the BTB balance that checks and moves are paid from, then POST /api/v1/btb-balance/topup with the hash. A result with ready:true has nothing to sign. Nothing is signed or sent.",
        "inputSchema": { "type": "object", "properties": {
            "action": { "type": "string", "enum": ACTIONS },
            "chain": { "type": "string", "description": "base or robinhood; for top_up also ethereum." },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The owner's own wallet." },
            "tokenId": { "type": "string", "description": "For start and take_out: the position's number (tokenId from wallet_positions)." },
            "positionManager": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "For start and take_out: positionManager from wallet_positions." },
            "token": { "type": "string", "description": "For top_up: ETH, USDC (Base, Ethereum), USDG (Robinhood Chain), USDT or BTB (Ethereum). Default ETH." },
            "amount": { "type": "string", "description": "For top_up: how much of the token, at least $1." }
        }, "required": ["action", "chain", "wallet"] }, "annotations": write.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "0x00000000000000000000000000000000000000a1";
    const W: &str = "0x00000000000000000000000000000000000000b2";
    const G: &str = "0x00000000000000000000000000000000000000c3";

    fn labels(l: &[S]) -> Vec<&str> {
        l.iter().map(|x| x.label.as_str()).collect()
    }
    fn full() -> Auto {
        Auto { wallet: W.into(), made: true, version: 4, paused: false, agent_until: 9_000_000_000, on: ADAPTERS.iter().map(|a| a.to_string()).collect(), used: 0, max: 150 }
    }

    #[test]
    fn a_start_asks_only_for_what_is_missing() {
        let id = U256::from(7u64);
        let go = |a: &Auto, chain: i64, pm: &str, h: Held| start_steps(a, chain, ME, pm, id, &h, true, 1_800_000_000).unwrap();
        assert_eq!(labels(&go(&full(), 8453, plan::AERO_PM, Held::Owner)), ["Move the position into your BTB smart wallet"]);
        assert!(go(&full(), 8453, plan::AERO_PM, Held::Wallet).is_empty());
        let staked = |by_owner| Held::Staked { by_owner, gauge: G.into() };
        assert_eq!(labels(&go(&full(), 8453, plan::AERO_PM, staked(true))), ["Unstake", "Move the position into your BTB smart wallet", "Stake it again"]);
        assert!(go(&full(), 8453, plan::AERO_PM, staked(false)).is_empty());
        // A new wallet, on an older release of the factory.
        let new = Auto { wallet: W.into(), version: 3, ..Default::default() };
        assert_eq!(labels(&go(&new, 8453, plan::AERO_PM, Held::Owner)), ["Create your BTB smart wallet", "Pause for the update", "Update your BTB smart wallet", "Resume", "Move the position into your BTB smart wallet"]);
        // Alandale's adapter is not in the setup of a new wallet.
        let new = Auto { version: 4, ..new };
        assert_eq!(labels(&go(&new, 4663, "0xe62a5f67516dbdba2aa28b1512c8ff44e42cb5c3", Held::Owner)), ["Create your BTB smart wallet", "Turn on this DEX", "Move the position into your BTB smart wallet"]);
        // An old, paused wallet with nothing on: it stays paused.
        let old = Auto { version: 1, paused: true, agent_until: 0, on: vec![], ..full() };
        assert_eq!(labels(&go(&old, 8453, plan::AERO_PM, Held::Owner)), ["Update your BTB smart wallet", "Allow farm staking", "Allow the BTB agent", "Turn on this DEX", "Allow selling rewards", "Move the position into your BTB smart wallet"]);
        assert!(start_steps(&full(), 8453, ME, G, id, &Held::Owner, false, 0).is_err());
    }

    #[test]
    fn taking_out_starts_where_the_position_is() {
        let id = U256::from(7u64);
        let go = |h: Held| out_steps(&full(), 8453, plan::AERO_PM, id, &h);
        assert_eq!(labels(&go(Held::Staked { by_owner: false, gauge: G.into() })), ["Unstake", "Send the position to your wallet"]);
        assert_eq!(labels(&go(Held::Wallet)), ["Send the position to your wallet"]);
        assert!(go(Held::Owner).is_empty());
        assert_eq!((sweep_all(W, &[]).len(), sweep_all(W, &vec![G.to_string(); 21]).len()), (1, 2));
    }

    #[test]
    fn only_the_owner_can_have_moved_it_in() {
        let pad = |x: &str| format!("0x{:0>64}", x.trim_start_matches("0x"));
        let t = format!("0x{}", hex::encode(keccak(b"Transfer(address,address,uint256)")));
        let log = |from: &str, to: &str, id: &str| json!({ "address": plan::AERO_PM, "topics": [t, pad(from), pad(to), pad(id)] });
        let ok = |logs: Vec<Value>| moved_in(&json!({ "status": "0x1", "logs": logs }), plan::AERO_PM, U256::from(7u64), W, ME);
        assert!(ok(vec![log(ME, W, "7")]));
        // Out of a gauge first, then in.
        assert!(ok(vec![log(G, ME, "7"), log(ME, W, "7")]));
        assert!(!ok(vec![log(ME, W, "8")]) && !ok(vec![log(ME, G, "7")]) && !ok(vec![]));
        // Sent or made there by a stranger; made there by the wallet's own action.
        assert!(!ok(vec![log(G, W, "7")]) && !ok(vec![log("0x0", W, "7")]));
        assert!(ok(vec![log("0x0", W, "7"), json!({ "address": W, "topics": ["0x1"] })]));
        assert!(!moved_in(&json!({ "status": "0x0", "logs": [log(ME, W, "7")] }), plan::AERO_PM, U256::from(7u64), W, ME));
    }

    #[test]
    fn says_how_a_job_stands() {
        let j = |x: Value| { let mut b = json!({ "active": true, "status": "watching", "lastCheckedAt": 5.0, "lastInRange": true }); b.as_object_mut().unwrap().extend(x.as_object().unwrap().clone()); b };
        assert_eq!(state(&j(json!({})), None).1, "good");
        assert_eq!(state(&j(json!({})), Some(false)).1, "wait");
        assert_eq!(state(&j(json!({ "status": "waiting", "note": "old" })), Some(true)).1, "good");
        assert_eq!(state(&j(json!({ "status": "short", "note": "Top up." })), Some(true)), ("Top up.".into(), "wait"));
        assert_eq!(state(&j(json!({ "active": false, "note": "Your BTB balance ran out." })), Some(true)), ("Your BTB balance ran out.".into(), "off"));
        assert!(state(&j(json!({ "lastCheckedAt": null })), None).0.starts_with("Starting"));
    }

    /// Against the live chain, read only: AUTO_ARGS='[{"action":"start",...}]' cargo test builds_for_a_real -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "reads the live chain"]
    async fn builds_for_a_real_position() {
        let http = reqwest::Client::new();
        let list: Vec<Map<String, Value>> = serde_json::from_str(&std::env::var("AUTO_ARGS").unwrap()).unwrap();
        for a in list {
            let mut r = build_for(&a, &http).await;
            // An empty position is refused; its steps are still worth comparing with the old site's.
            if r.as_ref().err().is_some_and(|e| e.0 == "This position is empty.") {
                let get = |k: &str| a[k].as_str().unwrap().to_string();
                let (chain, me, pm, id) = (arg_chain(&a).ok().unwrap(), get("wallet"), get("positionManager"), arg_id(a.get("tokenId")).unwrap());
                let auto = auto_wallet(&http, chain, &me).await.ok().unwrap();
                let at = held(&http, chain, &pm, id, &me, &auto.wallet).await.ok().unwrap();
                r = finish(&http, chain, &me, "start", "test", start_steps(&auto, chain, &me, &pm, id, &at, true, chrono::Utc::now().timestamp()).unwrap(), vec![], json!({})).await;
            }
            println!("BUILT {}", match r { Ok(v) => v, Err(e) => json!({ "error": e.0 }) });
        }
    }

    /// The checks before a job, against the live chain: AUTO_CHECK='[[8453,"owner","pm","id"]]'
    #[tokio::test]
    #[ignore = "reads the live chain"]
    async fn checks_a_real_position() {
        let http = reqwest::Client::new();
        for (chain, owner, pm, id) in serde_json::from_str::<Vec<(i64, String, String, String)>>(&std::env::var("AUTO_CHECK").unwrap()).unwrap() {
            println!("CHECKED {id}: {:?}", verify(&http, chain, &owner.to_lowercase(), &pm.to_lowercase(), id.parse().unwrap()).await);
        }
    }

    /// A whole life on a local fork of Base, with nobody's key: the steps of a real owner are sent as that owner, the job is
    /// registered by the transaction alone, and the position is taken out again. anvil -f <Base RPC> --auto-impersonate,
    /// then AUTOLP_FORK=http://127.0.0.1:... AUTOLP_TEST_DB=postgres://... (empty) AUTO_ARGS='{"action":"start",...}'
    #[tokio::test]
    #[ignore = "needs a fork and an empty Postgres"]
    async fn starts_and_ends_on_a_fork() {
        let (http, fork) = (reqwest::Client::new(), std::env::var("AUTOLP_FORK").unwrap());
        let db = sqlx::PgPool::connect(&std::env::var("AUTOLP_TEST_DB").unwrap()).await.unwrap();
        crate::btbbal::init(&Some(db.clone())).await;
        autolp::init(&Some(db.clone())).await;
        sqlx::query("INSERT INTO al_meta (key, value) VALUES ('live', 'true') ON CONFLICT (key) DO UPDATE SET value = 'true'").execute(&db).await.unwrap();
        autolp::reload_live(&db).await;
        let mut a: Map<String, Value> = serde_json::from_str(&std::env::var("AUTO_ARGS").unwrap()).unwrap();
        let get = |k: &str| a[k].as_str().unwrap().to_string();
        let (me, pm, id) = (get("wallet"), get("positionManager"), get("tokenId"));
        let rpc = |method: &str, params: Value| { let (r, method) = (http.post(&fork), method.to_string()); async move { r.json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).send().await.unwrap().json::<Value>().await.unwrap() } };
        rpc("anvil_setBalance", json!([me, "0xde0b6b3a7640000"])).await;
        let send = |r: Value| { let rpc = &rpc; async move {
            let mut sent = vec![];
            for t in r["transactions"].as_array().unwrap() {
                let v = rpc("eth_sendTransaction", json!([{ "from": t["from"], "to": t["to"], "data": t["data"], "value": t["value"], "gas": "0x7a1200" }])).await;
                let h = v["result"].as_str().unwrap_or_else(|| panic!("{}: {v}", t["label"])).to_string();
                let mut got = Value::Null;
                for _ in 0..240 {
                    got = rpc("eth_getTransactionReceipt", json!([h])).await["result"].take();
                    if !got.is_null() { break }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                assert_eq!(got["status"], "0x1", "{}", t["label"]);
                println!("SENT {}", t["label"]);
                sent.push(h);
            }
            sent
        } };
        let body = |tx: Value, owner: &str| json!({ "wallet": owner, "chainId": 8453, "positionManager": pm, "tokenId": id, "every": 60, "compound": false, "tx": tx });
        let why = |r: Result<Value, Refused>| r.err().map(|e| (e.why, e.retry, e.sign_in)).unwrap();
        let count = || async { sqlx::query_scalar::<_, i64>("SELECT count(*) FROM al_jobs").fetch_one(&db).await.unwrap() };
        // Before anything is signed there is nothing to register.
        assert!(why(register(&http, Some(me.clone()), &body(Value::Null, &me)).await).1);
        let txs = send(build_for(&a, &http).await.unwrap_or_else(|e| panic!("{}", e.0))).await;
        // The browser's word is not enough, a stranger's session neither.
        let other = "0x00000000000000000000000000000000000000a1";
        assert!(why(register(&http, None, &body(Value::Null, &me)).await).2);
        assert!(why(register(&http, Some(other.into()), &body(Value::Null, &me)).await).2);
        assert!(register(&http, Some(other.into()), &body(json!(txs), other)).await.is_err());
        assert!(why(register(&http, None, &body(json!([txs[0]]), &me)).await).2, "the first step alone moves nothing");
        assert_eq!(count().await, 0);
        let mut job = String::new();
        for _ in 0..2 {
            job = register(&http, None, &body(json!(txs), &me)).await.map_err(|e| e.why).unwrap()["id"].as_str().unwrap().into();
        }
        register(&http, Some(me.clone()), &body(Value::Null, &me)).await.map_err(|e| e.why).unwrap();
        assert_eq!(count().await, 1);
        assert!(build_for(&a, &http).await.ok().unwrap()["ready"] == true);
        assert!(why(left(&http, &job).await).1);
        // Out again.
        a.insert("action".into(), json!("take_out"));
        send(build_for(&a, &http).await.ok().unwrap()).await;
        sqlx::query("UPDATE al_jobs SET active_at = active_at - 120000").execute(&db).await.unwrap();
        assert_eq!(left(&http, &job).await.map_err(|e| e.why).unwrap()["stopped"], true);
        let wallet = auto_wallet(&http, 8453, &me).await.ok().unwrap();
        assert_eq!(held(&http, 8453, &pm, id.parse().unwrap(), &me, &wallet.wallet).await.ok().unwrap(), Held::Owner);
        // The transaction that moved it in is old news now.
        assert!(register(&http, None, &body(json!(txs), &me)).await.is_err());
    }
}
