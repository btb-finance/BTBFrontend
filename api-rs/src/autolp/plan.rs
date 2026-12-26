//! Addresses, prices and calldata of auto management: what the BTB agent may ask a V6 wallet to do. The same values as
//! convex/autoRebalanceConfig.ts, which the browser still uses to set wallets up; the test below compares the encoding.

use crate::launchpads::{calldata, encode, keccak, unhex, T};
use alloy_primitives::U256;

pub use crate::btbbal::BTB_USD;
pub const CHECK_BTB: i64 = 1;
pub const INTERVALS: [i64; 6] = [5, 15, 30, 60, 240, 1440];
/// Fees are put back once they are worth this many times the price of doing it.
const COMPOUND_MIN_MULTIPLE: f64 = 5.0;
pub const COMPOUND_COOLDOWN_MS: i64 = 6 * 3_600_000;
pub const REWARD_CLAIM_EVERY_MS: i64 = 6 * 3_600_000;
/// The average price a wallet asks for before it moves a position covers this many seconds.
pub const TWAP_WINDOW: u128 = 600;
pub const MIN_OBSERVATIONS: u128 = 50;
/// Ticks this close to the end of the scale (887272) mean a pool's price was pushed off the map, not traded there.
pub const EDGE_TICK: i64 = 880_000;

pub const AGENT: &str = "0x29396951d460921ab7e24df167468d3410013916";
pub const REGISTRY: &str = "0xf14d03c30ae072e1e7c531ce8e8a2ed6a7417eb5";
/// BTBAgentBatch, the code the agent's address runs (EIP-7702).
pub const AGENT_BATCH: &str = "0xc1962efec30e3bd876dc3bb81f1bd42fcd746cec";
pub const AERODROME_ADAPTER: &str = "0x9275baf6e1ea3033ad132956e4347d4d25e96bb6";
pub const UNISWAP_ADAPTER: &str = "0x3801b52d9011901a7faef1fdb34c9e2ebdeca715";
pub const ALGEBRA_ADAPTER: &str = "0x5116f68d95b6d8584a47cdaa66a5ec2441b9e458";
pub const SWAP_ADAPTER: &str = "0x5a72e43960f4da336a6459391cdeed680d4084c8";
pub const FARM_ADAPTER: &str = "0x0993a62835e7c1534c2f3525828ec9f3e60781ab";
pub const AERO_GAUGE_ADAPTER: &str = "0x8e5a57b34b6fc7ebed179930d2202912f8b39399";
pub const KYBER_ROUTER: &str = "0x6131b5fae19ea4f9d964eac0408e4408b66337b5";
pub const AERO_PM: &str = "0x4857db576ee0e45f10525ec59527bfd10beec60b";
pub const GIGA_PM: &str = "0xa79f5775b0b49e51202c48ddf03f380faa96f641";
pub const ALANDALE_REWARDER: &str = "0x8a76f49e091f21c896122b4879541930322b799d";
pub const LUTE: &str = "0xd1e861cc5eee7ea88649206b74504d78ccd7aeea";
pub const GIGA: &str = "0x5baaec1b70864f01dbdb747358ff59f2e2ccf7d5";
pub const ZERO: &str = "0x0000000000000000000000000000000000000000";

pub struct Chain {
    pub id: i64,
    pub name: &'static str,
    /// The chain's own endpoints: they take transactions and know a new one first.
    pub send: &'static [&'static str],
    pub weth: &'static str,
    pub stables: &'static [&'static str],
    pub kyber: &'static str,
    pub slippage_bps: u32,
    pub action_usd: f64,
    /// What gauges pay here (Aero's own gauges and Giga's farm apart).
    pub reward: (&'static str, &'static str),
}

pub const CHAINS: [Chain; 2] = [
    Chain {
        id: 8453, name: "Base", send: &["https://mainnet.base.org", "https://base-rpc.publicnode.com"],
        weth: "0x4200000000000000000000000000000000000006",
        stables: &["0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "0xd9aaec86b65d86f6a7b5b1b0c42ffa531710b6ca"],
        kyber: "base", slippage_bps: 100, action_usd: 0.1, reward: ("0x940181a94a35a4569e4529a3cdfb74e38fd98631", "AERO"),
    },
    Chain {
        id: 4663, name: "Robinhood Chain", send: &["https://rpc.mainnet.chain.robinhood.com/", "https://robinhood.api.pocket.network"],
        weth: "0x0bd7d308f8e1639fab988df18a8011f41eacad73",
        stables: &["0x5fc5360d0400a0fd4f2af552add042d716f1d168"],
        kyber: "robinhood", slippage_bps: 300, action_usd: 0.5, reward: ("0x57c0e45cb534413d1c20a4240955d6bb250bb4f1", "UP"),
    },
];

pub fn chain(id: i64) -> Option<&'static Chain> {
    CHAINS.iter().find(|c| c.id == id)
}

/// What one rebalance or compound costs, in whole BTB.
pub fn action_btb(chain_id: i64) -> i64 {
    chain(chain_id).map_or(0, |c| (c.action_usd / BTB_USD).round() as i64)
}
pub fn compound_min_usd(chain_id: i64) -> f64 {
    #[cfg(test)]
    if let Some(min) = std::env::var("AUTOLP_MIN_USD").ok().and_then(|v| v.parse().ok()) {
        return min;
    }
    chain(chain_id).map_or(f64::MAX, |c| c.action_usd * COMPOUND_MIN_MULTIPLE)
}

/// The adapter that speaks a position manager's format, or None when auto management does not support it.
pub fn adapter_for(chain_id: i64, pm: &str) -> Option<&'static str> {
    Some(match (chain_id, pm.to_lowercase().as_str()) {
        (8453, "0x827922686190790b37229fd06084350e74485b72" | "0xa990c6a764b73bf43cee5bb40339c3322fb9d55f" | "0xe1f8cd9ac4e4a65f54f38a5cdafca44f6dd68b53" | AERO_PM) => AERODROME_ADAPTER,
        (8453, "0x03a520b32c04bf3beef7beb72e919cf822ed34f1") => UNISWAP_ADAPTER,
        (4663, "0x07f44c47743a2f36414a82b9f558ecfcf0eedcef" | AERO_PM) => AERODROME_ADAPTER,
        (4663, "0x73991a25c818bf1f1128deaab1492d45638de0d3" | GIGA_PM) => UNISWAP_ADAPTER,
        (4663, "0xe62a5f67516dbdba2aa28b1512c8ff44e42cb5c3") => ALGEBRA_ADAPTER,
        _ => return None,
    })
}

pub fn is_farm(chain_id: i64, pm: &str) -> bool {
    chain_id == 4663 && pm.eq_ignore_ascii_case(GIGA_PM)
}
/// The adapter that stakes and unstakes a position: Aero's gauges, Giga's farm, or an Aerodrome style gauge.
pub fn stake_adapter(chain_id: i64, pm: &str) -> &'static str {
    if pm.eq_ignore_ascii_case(AERO_PM) { AERO_GAUGE_ADAPTER } else if is_farm(chain_id, pm) { FARM_ADAPTER } else { AERODROME_ADAPTER }
}
/// What a staked position earns: (token, symbol).
pub fn reward_for(chain_id: i64, pm: &str) -> Option<(&'static str, &'static str)> {
    if pm.eq_ignore_ascii_case(AERO_PM) {
        return (chain_id == 8453).then_some(("0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee", "AERO"));
    }
    if is_farm(chain_id, pm) {
        return Some((GIGA, "GIGA"));
    }
    chain(chain_id).map(|c| c.reward)
}

// ---- calldata ----

pub fn num(x: U256) -> T {
    T::B32(x.to_be_bytes::<32>())
}
fn a(x: &str) -> T {
    T::Addr(x.to_lowercase())
}
fn action(kind: u128, args: &[T]) -> Vec<u8> {
    encode(&[T::U(kind), T::Bytes(encode(args))])
}

pub const STAKE: u128 = 4;
pub const UNSTAKE: u128 = 5;
pub const CLAIM: u128 = 6;

pub fn rebalance(pm: &str, id: U256, deadline: i64) -> Vec<u8> {
    action(1, &[a(pm), num(id), T::U(deadline as u128)])
}
pub fn compound(pm: &str, id: U256, amount0: U256, amount1: U256, deadline: i64) -> Vec<u8> {
    action(2, &[a(pm), num(id), num(amount0), num(amount1), T::U(deadline as u128)])
}
pub fn collect(pm: &str, id: U256) -> Vec<u8> {
    action(3, &[a(pm), num(id)])
}
pub fn gauge(kind: u128, gauge: &str, id: U256) -> Vec<u8> {
    action(kind, &[a(gauge), num(id)])
}
pub fn claim_reward(rewarder: &str, total: U256, deadline: U256, signature: &[u8]) -> Vec<u8> {
    action(6, &[a(rewarder), num(total), num(deadline), T::Bytes(signature.to_vec())])
}
/// The swap adapter's own format: KyberSwap's router and the call it built.
pub fn swap(token_in: &str, token_out: &str, amount: U256, data: &[u8]) -> Vec<u8> {
    encode(&[a(KYBER_ROUTER), a(token_in), a(token_out), num(amount), T::Bytes(data.to_vec())])
}

pub fn run(adapter: &str, params: Vec<u8>) -> String {
    calldata("run(address,bytes)", &[a(adapter), T::Bytes(params)])
}
pub fn sweep(tokens: &[String]) -> String {
    let mut list: Vec<String> = Vec::new();
    for t in tokens.iter().map(|t| t.to_lowercase()).filter(|t| !t.is_empty()) {
        if !list.contains(&t) {
            list.push(t);
        }
    }
    calldata("sweepToOwner(address[])", &[T::Arr(list.iter().map(|t| a(t)).collect())])
}

pub enum Step {
    Run(&'static str, Vec<u8>),
    /// Stake the wallet's newest position of that manager: its id is filled in on chain.
    StakeNewest(&'static str, Vec<u8>, String),
    Call(String),
}

/// Several wallet calls in one agent transaction, all or nothing (BTBAgentBatch, which the agent's address runs).
pub fn batch(wallet: &str, steps: &[Step]) -> String {
    let calls = steps.iter().map(|s| {
        let (data, newest) = match s {
            Step::Call(d) => (unhex(d), None),
            Step::Run(ad, p) => (unhex(&run(ad, p.clone())), None),
            Step::StakeNewest(ad, p, pm) => (unhex(&run(ad, p.clone())), Some(pm)),
        };
        // The id is the last word of the stake's params, which end the call.
        let at = if newest.is_some() { data.len() as u128 - 32 } else { 0 };
        T::Tup(vec![a(wallet), T::Bytes(data), a(newest.map_or(ZERO, |p| p)), a(if newest.is_some() { wallet } else { ZERO }), T::U(at)])
    });
    calldata("execute((address,bytes,address,address,uint256)[])", &[T::Arr(calls.collect())])
}

// ---- answers ----

const ERRORS: [&str; 14] = [
    "NotAllowed(address)", "NotOperator()", "Paused()", "DailyLimitReached()", "CodeChanged(address)", "NotHeld(uint256)", "InvalidInput()",
    "CooldownActive()", "PriceUnstable()", "PositionInRange()", "CheckFailed()", "GaugeNotAlive(address)", "StakeTooRecent(uint256)", "OracleUnavailable()",
];

/// The name of the wallet's or adapter's error in revert data.
pub fn error_name(data: &[u8]) -> Option<&'static str> {
    let head = data.get(..4)?;
    ERRORS.iter().find(|e| &keccak(e.as_bytes())[..4] == head).map(|e| e.split('(').next().unwrap_or(e))
}

/// Refusals that only mean "not now".
pub fn wait_reason(name: &str) -> Option<&'static str> {
    Some(match name {
        "PositionInRange" => "Out of range, waiting for the price to settle outside the range.",
        "PriceUnstable" => "Out of range, waiting while the price moves fast.",
        "CooldownActive" => "Out of range, waiting for the cooldown since the last rebalance.",
        "StakeTooRecent" => "Out of range, waiting for the minimum stake time before it can be unstaked.",
        "OracleUnavailable" => "Out of range, waiting for enough price history.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::hex;

    /// The hashes come from convex/autoRebalanceConfig.ts with the same inputs (viem), 2026-12-22.
    #[test]
    fn calldata_matches_the_site() {
        let h = |d: String| format!("0x{}", hex::encode(keccak(&unhex(&d))));
        let (pm, w, g) = (AERO_PM, "0x1111111111111111111111111111111111111111", "0x2222222222222222222222222222222222222222");
        let (t0, t1) = (CHAINS[0].weth, CHAINS[0].stables[0]);
        let (id, at) = (U256::from(9_234_419u64), 1_800_000_000);
        let lp = adapter_for(8453, pm).unwrap();
        assert_eq!(h(run(lp, rebalance(pm, id, at))), "0xdebbabdfb2b6a8fe1cf284593b0bec0035320038027ca1c5814a6b772196b03a");
        assert_eq!(h(run(lp, compound(pm, U256::from(7u64), (U256::from(1u64) << 130) + U256::from(5u64), U256::ZERO, at))), "0xffd9de449892126b9aa3a585162843a1baec95d7c25d5646ab9effac7dcaef94");
        assert_eq!(h(run(UNISWAP_ADAPTER, collect(pm, U256::from(7u64)))), "0x32d6aedfb8760ddf786ae1c2e4272f38a3b5ed853008844415eec597c9365e92");
        assert_eq!(h(run(ALGEBRA_ADAPTER, claim_reward(ALANDALE_REWARDER, U256::from(5u64), U256::from(9u64), &[0xab; 65]))), "0xb2fcec11e18d8b042db289580239e3231eadab0b8c7e044cdbece16d2068cff2");
        assert_eq!(h(run(SWAP_ADAPTER, swap(t0, t1, U256::from(123u64), &unhex("0xdeadbeef01")))), "0x36265074f4948297164b8215481ac4f08401288e98e4f9acbf0f40bd3a36e106");
        let st = stake_adapter(8453, pm);
        let steps = [
            Step::Run(st, gauge(UNSTAKE, g, id)), Step::Call(sweep(&[t0.into(), t1.into(), t0.into()])),
            Step::Run(lp, rebalance(pm, id, at)), Step::StakeNewest(st, gauge(STAKE, g, U256::ZERO), pm.into()),
        ];
        assert_eq!(h(batch(w, &steps)), "0xeae69fa03ad0f3f4e0fc4768f5cc301fb043a7ffe59b91a6a8cf50d1feec3ee6");
    }

    #[test]
    fn names_errors_and_prices() {
        assert_eq!(error_name(&keccak(b"PositionInRange()")[..4]), Some("PositionInRange"));
        assert_eq!(error_name(&[1, 2, 3, 4]), None);
        assert_eq!((action_btb(8453), action_btb(4663)), (3333, 16667));
    }
}
