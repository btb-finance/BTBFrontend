//! wallet_positions in Rust: every concentrated-liquidity position a wallet (and its BTB smart wallets) holds on
//! Ethereum, Base, BNB Chain, Robinhood Chain and Arc: Uniswap V3 and V4, PancakeSwap, SushiSwap, Aerodrome, Aero,
//! Giga, Ramses, UP and Alandale, including positions staked in gauges and farms. Pair, amounts, USD value, range,
//! live uncollected fees and staking rewards. Where Blockscout indexes the chain (BLOCKSCOUT_API_KEY: Ethereum,
//! Robinhood Chain, Arc; ALCHEMY_KEY for Base and BNB Chain) the wallet's position NFTs are listed first and only those are decoded, which also replaces
//! the Uniswap V4 log scan; elsewhere each DEX is asked directly. Before any of that one program in the node (oneread.rs) reads a wallet's
//! V3 style and Aero staked positions whole, and one in the V4 position manager's place (v4owners.rs) finds its V4 ids;
//! all else here is what they leave open. Reads go through the RPC pool as Multicall3 batches;
//! chains where the wallet never sent anything and holds no position are skipped; Aero and UP gauge lists are remembered so a later read only checks new pools.
//! Port of src/lib/mcp/positions.ts and the readers it calls.

use crate::launchpads::{calldata, keccak, selector, unhex, T};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use futures::{future::join_all, StreamExt};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::ops::Range;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub mod manage;
pub(crate) mod oneread;

const ZERO: &str = "0x0000000000000000000000000000000000000000";
pub(crate) const MULTICALL3: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";
/// Most position NFTs read of one wallet on one manager, open or closed; what is left out is named in notRead.
const MOST: usize = 2_000;
const CHAINS: &[i64] = &[1, 8453, 56, 4663, 5042, 130, 99901, 42161, 10, 137, 43114, 42220];
/// The same chains, for an error.
const WHICH: &str = "chain must be ethereum, base, bnb, robinhood, arc, unichain, elysium, arbitrum, optimism, polygon, avalanche or celo";

fn chain_name(id: i64) -> &'static str {
    match id {
        1 => "Ethereum",
        8453 => "Base",
        56 => "BNB Chain",
        4663 => "Robinhood Chain",
        5042 => "Arc",
        130 => "Unichain",
        99901 => "Elysium",
        42161 => "Arbitrum",
        10 => "Optimism",
        137 => "Polygon",
        43114 => "Avalanche",
        42220 => "Celo",
        _ => "?",
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Layout {
    /// Uniswap V3 and forks: fee at field 4, ticks() fee growth outside at fields 2-3.
    V3,
    /// Slipstream (Aerodrome, Aero, UP): tickSpacing at field 4, pools keyed by spacing, fee growth at 3-4.
    Slip,
    /// Ramses V3: no nonce or operator, tickSpacing third; fees from tokensOwed only.
    Compact,
    /// Algebra Integral (Alandale): no fee field, one pool per pair, globalState, fee growth at 4-5.
    Algebra,
    /// Algebra V1.9 (QuickSwap V3): as Algebra, fee growth at 2-3.
    AlgebraV1,
    /// Algebra Integral with a deployer at field 4 (QuickSwap V4); 0 is the factory's own pool of the pair.
    AlgebraPlus,
}

impl Layout {
    pub(crate) fn algebra(self) -> bool {
        matches!(self, Layout::Algebra | Layout::AlgebraV1 | Layout::AlgebraPlus)
    }
}

pub(crate) struct Dex {
    pub(crate) chain: i64,
    pub(crate) label: &'static str,
    pub(crate) protocol: &'static str,
    pub(crate) npm: &'static str,
    pub(crate) factory: &'static str,
    pub(crate) layout: Layout,
}

/// The same deployments src/protocols/lpChains.ts reads, generated from it on 2026-11-28 (full addresses, not typed).
pub(crate) const DEXES: &[Dex] = &[
    // Each manager's factory was read from it on chain 2026-12-30. Pancake V3 has nothing at its usual address on Polygon.
    Dex { chain: 42161, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0xC36442b4a4522E871399CD717aBDD847Ab11FE88", factory: "0x1F98431c8aD98523631AE4a59f267346ea31F984", layout: Layout::V3 },
    Dex { chain: 10, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0xC36442b4a4522E871399CD717aBDD847Ab11FE88", factory: "0x1F98431c8aD98523631AE4a59f267346ea31F984", layout: Layout::V3 },
    Dex { chain: 137, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0xC36442b4a4522E871399CD717aBDD847Ab11FE88", factory: "0x1F98431c8aD98523631AE4a59f267346ea31F984", layout: Layout::V3 },
    Dex { chain: 43114, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0x655C406EBFa14EE2006250925e54ec43AD184f8B", factory: "0x740b1c1de25031C31FF4fC9A62f554A55cdC1baD", layout: Layout::V3 },
    Dex { chain: 42220, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0x3d79EdAaBC0EaB6F08ED885C05Fc0B014290D95A", factory: "0xAfE208a311B21f13EF87E33A90049fC17A7acDEc", layout: Layout::V3 },
    Dex { chain: 42161, label: "Pancake V3", protocol: "pancakeswap-v3", npm: "0x46A15B0b27311cedF172AB29E4f4766fbE7F4364", factory: "0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865", layout: Layout::V3 },
    Dex { chain: 42161, label: "SushiSwap V3", protocol: "sushiswap-v3", npm: "0xF0cBce1942A68BEB3d1b73F0dd86C8DCc363eF49", factory: "0x1af415a1EbA07a4986a52B6f2e7dE7003D82231e", layout: Layout::V3 },
    Dex { chain: 137, label: "SushiSwap V3", protocol: "sushiswap-v3", npm: "0xb7402ee99F0A008e461098AC3A27F4957Df89a40", factory: "0x917933899c6a5F8E37F31E19f92CdBFF7e8FF0e2", layout: Layout::V3 },
    Dex { chain: 56, label: "SushiSwap V3", protocol: "sushiswap-v3", npm: "0xF70c086618dcf2b1A461311275e00D6B722ef914", factory: "0x126555dd55a39328F69400d6aE4F782Bd4C34ABb", layout: Layout::V3 },
    // QuickSwap: docs.quickswap.exchange, Contracts and Addresses; each manager's factory was read from it on chain 2026-12-31.
    Dex { chain: 137, label: "QuickSwap V3", protocol: "quickswap-v3", npm: "0x8eF88E4c7CfbbaC1C163f7eddd4B578792201de6", factory: "0x411b0fAcC3489691f28ad58c47006AF5E3Ab3A28", layout: Layout::AlgebraV1 },
    Dex { chain: 137, label: "QuickSwap V4", protocol: "quickswap-v4", npm: "0x7219C5d9928DB34973b5397d0b6ef00622dD3E8f", factory: "0x134c1dBE4860A9cAaf89002574fFe814772D9904", layout: Layout::AlgebraPlus },
    Dex { chain: 8453, label: "QuickSwap V4", protocol: "quickswap-v4", npm: "0x84715977598247125C3D6E2e85370d1F6fDA1eaF", factory: "0xC5396866754799B9720125B104AE01d935Ab9C7b", layout: Layout::AlgebraPlus },
    // Elysium (Kinetiq, chain 99901): Aero's position manager at its usual address, "Slipstream V3 Deposit", factory
    // read from it on chain 2026-11-28 (not in Aero's public deployment files).
    Dex { chain: 99901, label: "Aero", protocol: "aero-cl", npm: "0x4857DB576eE0e45F10525eC59527BfD10beeC60b", factory: "0xefd7a089d3057f05189b05f74ffcf30610c42891", layout: Layout::Slip },
    // Unichain: Uniswap V3, checked on chain 2026-11-28 (name and factory()).
    Dex { chain: 130, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0x943e6e07a7E8E791dAFC44083e54041D743C46E9", factory: "0x1f98400000000000000000000000000000000003", layout: Layout::V3 },
    Dex { chain: 1, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0xC36442b4a4522E871399CD717aBDD847Ab11FE88", factory: "0x1F98431c8aD98523631AE4a59f267346ea31F984", layout: Layout::V3 },
    Dex { chain: 1, label: "Pancake V3", protocol: "pancakeswap-v3", npm: "0x46A15B0b27311cedF172AB29E4f4766fbE7F4364", factory: "0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865", layout: Layout::V3 },
    Dex { chain: 1, label: "SushiSwap V3", protocol: "sushiswap-v3", npm: "0x2214A42d8e2A1d20635c2cb0664422c528B6A432", factory: "0xbACEB8eC6b9355Dfc0269C18bac9d6E2Bdc29C4F", layout: Layout::V3 },
    // Aero on Ethereum: clFactory and nftPositionManager of deployment-addresses/cl-ethereum.json in Aero's own
    // Dromos-Labs/metadex-slipstream-public; factory() read from the manager and from a pool on chain 2026-12-25.
    Dex { chain: 1, label: "Aero", protocol: "aero-cl", npm: "0x4857DB576eE0e45F10525eC59527BfD10beeC60b", factory: "0xF4Fd2E6c5B60c5b365cd1B96DD6245E6D60414c2", layout: Layout::Slip },
    Dex { chain: 56, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0x7b8A01B39D58278b5DE7e48c8449c9f4F5170613", factory: "0xdB1d10011AD0Ff90774D0C6Bb92e5C5c8b4461F7", layout: Layout::V3 },
    Dex { chain: 56, label: "Pancake V3", protocol: "pancakeswap-v3", npm: "0x46A15B0b27311cedF172AB29E4f4766fbE7F4364", factory: "0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865", layout: Layout::V3 },
    Dex { chain: 4663, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0x73991a25c818bf1f1128deaab1492d45638de0d3", factory: "0x1f7d7550b1b028f7571e69a784071f0205fd2efa", layout: Layout::V3 },
    Dex { chain: 4663, label: "Pancake V3", protocol: "pancakeswap-v3", npm: "0x46A15B0b27311cedF172AB29E4f4766fbE7F4364", factory: "0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865", layout: Layout::V3 },
    Dex { chain: 4663, label: "Giga V3", protocol: "giga-v3", npm: "0xA79F5775b0B49E51202c48DDF03F380FaA96f641", factory: "0xEce6eCd61177336ea6Fb9b17937AC439D85EE20B", layout: Layout::V3 },
    Dex { chain: 4663, label: "Ramses V3", protocol: "ramses-v3", npm: "0x2ebd7b85a4e08d5b508b04ba147976c94afe6590", factory: "0xE0c4ceb92d08CA985bB70fe0a22fEb121A9854A8", layout: Layout::Compact },
    Dex { chain: 4663, label: "UP", protocol: "up-v3", npm: "0x07F44c47743A2f36414A82b9F558ECFCf0EEdCEf", factory: "0x1ac9dB4a2608ba45D6127B1737949b51Bb54B7F3", layout: Layout::Slip },
    Dex { chain: 4663, label: "SushiSwap V3", protocol: "sushiswap-v3", npm: "0x51d0e5188afe12d502e29D982d20C190e7816107", factory: "0xE51960f1B45f1C9FB6D166E6a884F866fC70433B", layout: Layout::V3 },
    Dex { chain: 4663, label: "Alandale", protocol: "alandale-cl", npm: "0xe62a5F67516dBDBA2Aa28b1512C8Ff44E42cB5c3", factory: "0x16494A80E08Bcb9285D87b67149d7b01774D82F8", layout: Layout::Algebra },
    Dex { chain: 4663, label: "Aero", protocol: "aero-cl", npm: "0x4857DB576eE0e45F10525eC59527BfD10beeC60b", factory: "0xc63d7338c178e805c544B8f897066bD3BBcBE136", layout: Layout::Slip },
    Dex { chain: 5042, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0x39654A85A4C05127f5Fd6ED22CAeC077A0fB1377", factory: "0xf0db7b58379503491d857dB50AC9ece64c653918", layout: Layout::V3 },
    Dex { chain: 5042, label: "Aerodrome Slipstream (old)", protocol: "aerodrome-cl", npm: "0xc84bB45D43CD25D02b83B4C085eaA4e08da8f473", factory: "0xb89Df768aF2CFE637ceB352c587Fe8edAf491d03", layout: Layout::Slip },
    Dex { chain: 8453, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0x03a520b32C04BF3bEEf7BEb72E919cf822Ed34f1", factory: "0x33128a8fC17869897dcE68Ed026d694621f6FDfD", layout: Layout::V3 },
    Dex { chain: 8453, label: "Pancake V3", protocol: "pancakeswap-v3", npm: "0x46A15B0b27311cedF172AB29E4f4766fbE7F4364", factory: "0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865", layout: Layout::V3 },
    Dex { chain: 8453, label: "Aerodrome Slipstream (old)", protocol: "aerodrome-cl", npm: "0x827922686190790b37229fd06084350E74485b72", factory: "0x5e7BB104d84c7CB9B682AaC2F3d509f5F406809A", layout: Layout::Slip },
    Dex { chain: 8453, label: "Aerodrome Slipstream (old, gauge caps)", protocol: "aerodrome-cl", npm: "0xa990C6a764b73BF43cee5Bb40339c3322FB9D55F", factory: "0xaDe65c38CD4849aDBA595a4323a8C7DdfE89716a", layout: Layout::Slip },
    Dex { chain: 8453, label: "Aerodrome Slipstream (old)", protocol: "aerodrome-cl", npm: "0xe1f8cd9AC4e4A65F54f38a5CdAfCA44f6dD68b53", factory: "0xf8f2eB4940CFE7d13603DDDD87f123820Fc061Ef", layout: Layout::Slip },
    Dex { chain: 8453, label: "Aero", protocol: "aero-cl", npm: "0x4857DB576eE0e45F10525eC59527BfD10beeC60b", factory: "0x9CB220581b91b0C83223012FE69688b92aD07a76", layout: Layout::Slip },
];

struct V4 {
    chain: i64,
    posm: &'static str,
    state_view: &'static str,
    deploy_block: u64,
}
/// (PositionManager, StateView) of Uniswap V4 on a chain.
pub(crate) fn v4_of(chain: i64) -> Option<(&'static str, &'static str)> {
    V4S.iter().find(|v| v.chain == chain).map(|v| (v.posm, v.state_view))
}

const V4S: &[V4] = &[
    // Each manager and its StateView name the same PoolManager (read on chain 2026-12-30).
    V4 { chain: 42161, posm: "0xd88F38F930b7952f2DB2432Cb002E7abbF3dD869", state_view: "0x76Fd297e2D437cd7f76d50F01AfE6160f86e9990", deploy_block: 0 },
    V4 { chain: 10, posm: "0x3C3Ea4B57a46241e54610e5f022E5c45859A1017", state_view: "0xc18a3169788F4F75A170290584ECA6395C75Ecdb", deploy_block: 0 },
    V4 { chain: 137, posm: "0x1Ec2eBf4F37E7363FDfe3551602425af0B3ceef9", state_view: "0x5eA1bD7974c8A611cBAB0bDCAFcB1D9CC9b3BA5a", deploy_block: 0 },
    V4 { chain: 43114, posm: "0xB74b1F14d2754AcfcbBe1a221023a5cf50Ab8ACD", state_view: "0xc3c9e198c735a4b97e3e683f391ccbdd60b69286", deploy_block: 0 },
    // Unichain: PositionManager and StateView, both pointing at PoolManager 0x1f98...0004 (checked 2026-11-28).
    V4 { chain: 130, posm: "0x4529A01c7A0410167c5740C487A8DE60232617bf", state_view: "0x86e8631A016F9068C3f085fAF484Ee3F5fDee8f2", deploy_block: 0 },
    V4 { chain: 1, posm: "0xbD216513d74C8cf14cf4747E6AaA6420FF64ee9e", state_view: "0x7fFE42C4a5DEeA5b0feC41C94C136Cf115597227", deploy_block: 21680000 },
    V4 { chain: 56, posm: "0x7A4a5c919aE2541AeD11041A1AEeE68f1287f95b", state_view: "0xd13Dd3D6E93f276FAfc9Db9E6BB47C1180aeE0c4", deploy_block: 45970000 },
    V4 { chain: 4663, posm: "0x58daec3116aae6d93017baaea7749052e8a04fa7", state_view: "0xf3334192d15450cdd385c8b70e03f9a6bd9e673b", deploy_block: 0 },
    V4 { chain: 5042, posm: "0x6049c9a0e26405C0985f9E3685C87d0aE917f82B", state_view: "0xF3334192D15450CdD385c8B70e03f9A6bD9E673b", deploy_block: 0 },
    V4 { chain: 8453, posm: "0x7C5f5A4bBd8fD63184577525326123B519429bDc", state_view: "0xA3c0c9b65baD0b08107Aa264b0f3dB444b867A71", deploy_block: 25350000 },
];

const UP_VOTER: &str = "0x7F749fDD351C1Ceed82d76d7699CB631Eb8332a7";
const GIGA_CHEF: &str = "0x60380925A8b1007F70f60A6A42bffE391374B09a";
const KRYSTAL_CHAINS: &[i64] = &[1, 56, 8453];

// ---- byte helpers ----

fn w(b: &[u8], i: usize) -> &[u8] {
    b.get(i * 32..i * 32 + 32).unwrap_or(&[0u8; 32])
}
fn u(b: &[u8], i: usize) -> u128 {
    u128::from_be_bytes(w(b, i)[16..32].try_into().unwrap())
}
fn int(b: &[u8], i: usize) -> i64 {
    i64::from_be_bytes(w(b, i)[24..32].try_into().unwrap())
}
fn f(b: &[u8], i: usize) -> f64 {
    w(b, i).iter().fold(0f64, |a, x| a * 256.0 + *x as f64)
}
fn addr(b: &[u8], i: usize) -> String {
    format!("0x{}", w(b, i)[12..].iter().map(|x| format!("{x:02x}")).collect::<String>())
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
/// (a - b) mod 2^256 as f64: fee growth counters wrap by design.
fn sub256(a: &[u8], b: &[u8]) -> f64 {
    let mut out = [0u8; 32];
    let mut borrow = 0i16;
    for i in (0..32).rev() {
        let mut d = a[i] as i16 - b[i] as i16 - borrow;
        borrow = if d < 0 { d += 256; 1 } else { 0 };
        out[i] = d as u8;
    }
    out.iter().fold(0f64, |acc, x| acc * 256.0 + *x as f64)
}
fn sub256_bytes(a: &[u8], b: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut borrow = 0i16;
    for i in (0..32).rev() {
        let mut d = a[i] as i16 - b[i] as i16 - borrow;
        borrow = if d < 0 { d += 256; 1 } else { 0 };
        out[i] = d as u8;
    }
    out
}
/// abi word for a signed integer (two's complement, sign-extended to 256 bits).
fn sword(x: i64) -> [u8; 32] {
    let mut out = if x < 0 { [0xffu8; 32] } else { [0u8; 32] };
    out[24..].copy_from_slice(&x.to_be_bytes());
    out
}

fn call_data(sig: &str, words: &[[u8; 32]]) -> Vec<u8> {
    let mut d = unhex(&selector(sig));
    for x in words {
        d.extend_from_slice(x);
    }
    d
}
fn aw(a: &str) -> [u8; 32] {
    let mut o = [0u8; 32];
    let b = unhex(a);
    o[32 - b.len().min(20)..].copy_from_slice(&b[..b.len().min(20)]);
    o
}
fn uw(x: u128) -> [u8; 32] {
    let mut o = [0u8; 32];
    o[16..].copy_from_slice(&x.to_be_bytes());
    o
}

// ---- Multicall3 ----

/// Many reads on one chain: Multicall3 aggregate3 in batches of 300, each answer the raw return bytes (None when
/// that call failed). Goes through the RPC pool.
pub(crate) async fn mc(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)]) -> Vec<Option<Vec<u8>>> {
    #[cfg(test)]
    if let Ok(b) = USUAL_AT.try_with(|b| *b) {
        return mc_usual(http, chain, calls, b).await;
    }
    mc_at(http, chain, calls, None).await
}

// Tests that compare read the usual way inside this, at one block.
#[cfg(test)]
tokio::task_local! { pub(crate) static USUAL_AT: Option<u64>; }

/// mc for balanceOf calls: they are small, so 500 go in one request and long token lists take a few requests, not dozens.
/// A refused batch is still split.
pub(crate) async fn mc_balances(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)]) -> Vec<Option<Vec<u8>>> {
    // A node that hangs is left after 5 seconds for the next one.
    mc_sized(http, chain, calls, None, 500, Duration::from_secs(5)).await
}

/// mc as of a past block (hex number), for reading history; "latest" when None.
pub(crate) async fn mc_at(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: Option<u64>) -> Vec<Option<Vec<u8>>> {
    mc_sized(http, chain, calls, block, 300, Duration::from_secs(20)).await
}

/// XDC has no Multicall3: each call is its own request there.
const NO_MULTICALL: &[i64] = &[50];

/// One small program first (onecall.rs); what it leaves open is asked through Multicall3 as before.
async fn mc_sized(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: Option<u64>, size: usize, patience: Duration) -> Vec<Option<Vec<u8>>> {
    use crate::onecall::Said;
    // balanceOf needs little; anything else gets what a quoter needs.
    let (part, cap) = if size >= 500 { (1000, 300_000) } else { (size, 5_000_000) };
    let said = crate::onecall::many(http, chain, calls, block, part, cap, patience.min(Duration::from_secs(8))).await;
    let open: Vec<usize> = (0..calls.len()).filter(|&i| said[i] == Said::Open).collect();
    let mut out: Vec<Option<Vec<u8>>> = said.into_iter().map(|s| match s { Said::Yes(d) if !d.is_empty() => Some(d), _ => None }).collect();
    if open.len() == calls.len() {
        return mc_usual_sized(http, chain, calls, block, size, patience).await;
    }
    if !open.is_empty() {
        let rest: Vec<(String, Vec<u8>)> = open.iter().map(|&i| calls[i].clone()).collect();
        for (i, a) in open.into_iter().zip(mc_usual_sized(http, chain, &rest, block, size, patience).await) {
            out[i] = a;
        }
    }
    out
}

/// Only the usual way, to compare with.
#[cfg(test)]
pub(crate) async fn mc_usual(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: Option<u64>) -> Vec<Option<Vec<u8>>> {
    mc_usual_sized(http, chain, calls, block, 300, Duration::from_secs(20)).await
}

async fn mc_usual_sized(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: Option<u64>, size: usize, patience: Duration) -> Vec<Option<Vec<u8>>> {
    let tag = block.map(|b| format!("0x{b:x}")).unwrap_or_else(|| "latest".into());
    let tag = &tag;
    let (out, silent) = in_batches(calls.len(), if NO_MULTICALL.contains(&chain) { 1 } else { size }, |r| async move {
        let (n, r) = (r.len(), r);
        let data = calldata("aggregate3((address,bool,bytes)[])", &[T::Arr(calls[r.clone()].iter().map(|(to, d)| T::Tup(vec![T::Addr(to.clone()), T::Bool(true), T::Bytes(d.clone())])).collect())]);
        let single = NO_MULTICALL.contains(&chain);
        let body = if single { json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": calls[r.start].0, "data": format!("0x{}", hex(&calls[r.start].1)) }, tag] }) } else { json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": MULTICALL3, "data": data }, tag] }) };
        // A batch that fails would silently hide every position in it (one Base batch is 300 Aero gauges): retry it
        // twice, through the pool, which also moves to another node.
        for attempt in 0..3u64 {
            if let Ok(v) = crate::rpcpool::post(http, chain, &body, patience).await {
                match v["result"].as_str().map(unhex) {
                    // An empty answer is a contract without this function.
                    Some(b) if single => return Batch::Answers(vec![(!b.is_empty()).then_some(b)]),
                    Some(b) if b.len() >= 64 => return Batch::Answers(decode_batch(&b, n)),
                    _ if crate::missed::refused(&v["error"]) => return Batch::Refused,
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(300 * (attempt + 1))).await;
        }
        Batch::Silent
    })
    .await;
    if silent {
        crate::missed::note(chain, "on-chain reads");
    }
    out
}

enum Batch {
    Answers(Vec<Option<Vec<u8>>>),
    /// The node ran it and gave up: one call in it burned all the gas, as hostile tokens do.
    Refused,
    Silent,
}

/// Runs `n` calls in batches of `size`, a few at a time. A refused batch is split until the call that sinks it stands
/// alone, so the others are still read; that one counts as an empty answer. Also says whether any batch got no answer.
async fn in_batches<F: Future<Output = Batch>>(n: usize, size: usize, ask: impl Fn(Range<usize>) -> F) -> (Vec<Option<Vec<u8>>>, bool) {
    let cut = |r: Range<usize>, size: usize| r.clone().step_by(size).map(move |a| a..(a + size).min(r.end));
    let mut out = vec![None; n];
    let mut silent = false;
    let mut todo: Vec<Range<usize>> = cut(0..n, size).collect();
    while !todo.is_empty() {
        let done: Vec<(Range<usize>, Batch)> = futures::stream::iter(todo.drain(..).map(|r| { let f = ask(r.clone()); async move { (r, f.await) } })).buffer_unordered(12).collect().await;
        for (r, b) in done {
            match b {
                Batch::Answers(a) => a.into_iter().zip(r).for_each(|(x, i)| out[i] = x),
                Batch::Refused if r.len() > 1 => todo.extend(cut(r.clone(), r.len().div_ceil(6))),
                Batch::Refused => {}
                Batch::Silent => silent = true,
            }
        }
    }
    (out, silent)
}

/// aggregate3's (bool success, bytes data)[]: the data of each call that succeeded.
fn decode_batch(b: &[u8], n: usize) -> Vec<Option<Vec<u8>>> {
    // Every place is checked: a node once sent an answer that pointed far outside itself (2027-01-01).
    let at = |from: usize, i: usize| -> Option<usize> {
        let x = from.checked_add(i.checked_mul(32)?)?;
        usize::try_from(u(b.get(x..x.checked_add(32)?)?, 0)).ok()
    };
    let one = |base: usize, i: usize| -> Option<Vec<u8>> {
        let el = base.checked_add(at(base, i)?)?;
        if at(el, 0)? == 0 {
            return None;
        }
        let data = el.checked_add(at(el, 1)?)?;
        let n = at(data, 0).filter(|n| *n > 0)?;
        let from = data.checked_add(32)?;
        b.get(from..from.checked_add(n)?).map(<[u8]>::to_vec)
    };
    let mut out = vec![None; n];
    let Some((base, len)) = at(0, 0).and_then(|arr| Some((arr.checked_add(32)?, at(arr, 0)?))) else { return out };
    out.iter_mut().enumerate().take(len).for_each(|(i, o)| *o = one(base, i));
    out
}

#[cfg(test)]
mod decode_test {
    use super::*;

    #[test]
    fn a_broken_answer_is_no_answer() {
        let word = |x: u128| uw(x).to_vec();
        let good: Vec<u8> = [0x20, 1, 0x20, 1, 0x40, 32, 7].into_iter().flat_map(word).collect();
        assert_eq!(decode_batch(&good, 2), [Some(word(7)), None]);
        for i in 0..7 {
            for bad in [u128::MAX, 4_983_793_823_769_701, 1 << 63, 1344] {
                let mut b = good.clone();
                b[i * 32..i * 32 + 32].copy_from_slice(&uw(bad));
                assert_eq!(decode_batch(&b, 2).len(), 2);
            }
        }
        for cut in 0..good.len() {
            assert_eq!(decode_batch(&good[..cut], 1), [None]);
        }
    }
}

/// The open positions that are out of range, so earn no trading fees: how many, and what they are worth (none when the
/// price of one is not known). One that is closed with fees left is not one of them.
pub(crate) fn idle(rows: &[Value]) -> (usize, Value) {
    let out: Vec<&Value> = rows.iter().filter(|r| r["inRange"] == false && r["closed"] != true).collect();
    let usd: Option<f64> = out.iter().map(|r| r["valueUsd"].as_f64()).sum();
    (out.len(), usd.map_or(Value::Null, |x| json!((x * 100.0).round() / 100.0)))
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[test]
    fn idle_money_counts_only_open_positions_out_of_range() {
        let r = [json!({ "inRange": false, "valueUsd": 42.66 }), json!({ "inRange": true, "valueUsd": 9.0 }), json!({ "inRange": false, "valueUsd": 0.5, "closed": true }), json!({ "inRange": null, "valueUsd": 3.0 })];
        assert_eq!(idle(&r), (1, json!(42.66)));
        assert_eq!(idle(&[json!({ "inRange": false, "valueUsd": null })]), (1, Value::Null));
        assert_eq!(idle(&[]), (0, json!(0.0)));
    }

    #[tokio::test]
    async fn a_call_that_burns_the_gas_hides_only_itself() {
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let bad = [7usize, 299, 300, 650];
        let (out, silent) = in_batches(700, 300, |r| {
            asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async move { if r.clone().any(|i| bad.contains(&i)) { Batch::Refused } else { Batch::Answers(r.map(|i| Some(vec![i as u8])).collect()) } }
        })
        .await;
        assert!(!silent);
        for (i, o) in out.iter().enumerate() {
            assert_eq!(*o, (!bad.contains(&i)).then(|| vec![i as u8]), "call {i}");
        }
        assert!(asked.into_inner() < 120);
    }

    #[tokio::test]
    async fn no_answer_is_said_and_not_split() {
        let (out, silent) = in_batches(600, 300, |r| async move { if r.start == 0 { Batch::Silent } else { Batch::Answers(vec![Some(vec![1]); r.len()]) } }).await;
        assert!(silent && out[..300].iter().all(Option::is_none) && out[300..].iter().all(Option::is_some));
        assert_eq!(in_batches(0, 300, |_| async { Batch::Silent }).await, (vec![], false));
    }
}

// ---- token metadata, remembered ----

fn metas() -> &'static Mutex<HashMap<(i64, String), (String, u32)>> {
    static M: OnceLock<Mutex<HashMap<(i64, String), (String, u32)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn native_symbol(chain: i64) -> &'static str {
    match chain {
        56 => "BNB",
        5042 => "USDC",
        _ => "ETH",
    }
}

pub(crate) async fn token_meta(http: &reqwest::Client, chain: i64, tokens: &[String]) -> HashMap<String, (String, u32)> {
    let mut out = HashMap::new();
    let mut need = Vec::new();
    {
        let m = metas().lock().unwrap();
        for t in tokens.iter().collect::<HashSet<_>>() {
            if t == ZERO {
                out.insert(t.clone(), (native_symbol(chain).to_string(), 18));
            } else if let Some(x) = m.get(&(chain, t.clone())) {
                out.insert(t.clone(), x.clone());
            } else {
                need.push(t.clone());
            }
        }
    }
    if need.is_empty() {
        return out;
    }
    let calls: Vec<(String, Vec<u8>)> = need.iter().flat_map(|t| [(t.clone(), unhex("95d89b41")), (t.clone(), unhex("313ce567"))]).collect();
    let r = mc(http, chain, &calls).await;
    let mut m = metas().lock().unwrap();
    for (i, t) in need.iter().enumerate() {
        let sym = r[i * 2].as_ref().and_then(|b| crate::swap::decode_string(&format!("0x{}", hex(b)))).or_else(|| {
            // bytes32 symbols (old tokens)
            r[i * 2].as_ref().filter(|b| b.len() == 32).map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').to_string())
        });
        let dec = r[i * 2 + 1].as_ref().map(|b| u(b, 0) as u32);
        if let (Some(s), Some(d)) = (sym.clone(), dec) {
            m.insert((chain, t.clone()), (s, d));
        }
        out.insert(t.clone(), (sym.unwrap_or_else(|| "?".into()), dec.unwrap_or(18)));
    }
    out
}

// ---- positions ----

#[derive(Clone)]
struct Pos {
    chain: i64,
    owner: String,
    dex: &'static str,
    protocol: &'static str,
    npm: String,
    id: u128,
    token0: String,
    token1: String,
    fee_or_spacing: i64,
    tick_lower: i64,
    tick_upper: i64,
    liquidity: u128,
    fgi0: Vec<u8>,
    fgi1: Vec<u8>,
    owed0: f64,
    owed1: f64,
    layout: Layout,
    // filled later
    pool: Option<String>,
    sqrt_price: f64,
    tick: i64,
    fee_ppm: Option<i64>,
    fees0: f64,
    fees1: f64,
    staked: Option<Value>,
}

fn decode_position(d: &Dex, owner: &str, id: u128, b: &[u8]) -> Option<Pos> {
    // Field offsets per layout: token0, token1, feeOrSpacing, tickLower, tickUpper, liquidity, fgi0, fgi1, owed0, owed1.
    let o: [usize; 10] = match d.layout {
        Layout::V3 | Layout::Slip | Layout::AlgebraPlus => [2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        Layout::Compact => [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        Layout::Algebra | Layout::AlgebraV1 => [2, 3, usize::MAX, 4, 5, 6, 7, 8, 9, 10],
    };
    if b.len() < 32 * (o[9] + 1) {
        return None;
    }
    Some(Pos {
        chain: d.chain,
        owner: owner.to_lowercase(),
        dex: d.label,
        protocol: d.protocol,
        npm: d.npm.to_lowercase(),
        id,
        token0: addr(b, o[0]),
        token1: addr(b, o[1]),
        // A deployer is an address: only whether there is one matters, and pools of one are told apart by its last bytes.
        fee_or_spacing: match o[2] { usize::MAX => 0, i if d.layout == Layout::AlgebraPlus => (int(b, i) & i64::MAX) | (addr(b, i) != ZERO) as i64, i => int(b, i) },
        tick_lower: int(b, o[3]),
        tick_upper: int(b, o[4]),
        liquidity: u(b, o[5]),
        fgi0: w(b, o[6]).to_vec(),
        fgi1: w(b, o[7]).to_vec(),
        owed0: f(b, o[8]),
        owed1: f(b, o[9]),
        layout: d.layout,
        pool: None,
        sqrt_price: 0.0,
        tick: 0,
        fee_ppm: None,
        fees0: 0.0,
        fees1: 0.0,
        staked: None,
    })
}

/// Positions the owner holds in its wallet on one position manager (balanceOf + tokenOfOwnerByIndex).
async fn owned_ids(http: &reqwest::Client, chain: i64, npm: &str, owner: &str) -> Vec<u128> {
    let n = mc(http, chain, &[(npm.to_string(), call_data("balanceOf(address)", &[aw(owner)]))]).await;
    let held = n[0].as_ref().map(|b| u(b, 0) as usize).unwrap_or(0);
    let n = held.min(MOST);
    if n == 0 {
        return vec![];
    }
    if held > n {
        let label = DEXES.iter().find(|d| d.chain == chain && d.npm.eq_ignore_ascii_case(npm)).map_or(npm, |d| d.label);
        crate::missed::note(chain, &format!("{} of the {held} {label} positions", held - n));
    }
    // The newest are at the end.
    let calls: Vec<(String, Vec<u8>)> = (held - n..held).map(|i| (npm.to_string(), call_data("tokenOfOwnerByIndex(address,uint256)", &[aw(owner), uw(i as u128)]))).collect();
    mc(http, chain, &calls).await.into_iter().flatten().map(|b| u(&b, 0)).collect()
}

async fn read_positions(http: &reqwest::Client, d: &Dex, owner: &str, ids: &[u128]) -> Vec<Pos> {
    if ids.is_empty() {
        return vec![];
    }
    let calls: Vec<(String, Vec<u8>)> = ids.iter().map(|id| (d.npm.to_string(), call_data("positions(uint256)", &[uw(*id)]))).collect();
    let r = mc(http, d.chain, &calls).await;
    ids.iter().zip(r).filter_map(|(id, b)| decode_position(d, owner, *id, &b?)).collect()
}

/// Pool address, price, tick and fee for every position, then live uncollected fees from fee growth.
async fn enrich(http: &reqwest::Client, chain: i64, ps: &mut [Pos]) {
    // 1) pools from each position manager's factory (read from the manager itself when not known).
    let mut factories: HashMap<String, String> = DEXES.iter().filter(|d| d.chain == chain && !d.factory.is_empty()).map(|d| (d.npm.to_lowercase(), d.factory.to_lowercase())).collect();
    let missing: Vec<String> = ps.iter().map(|p| p.npm.clone()).filter(|n| !factories.contains_key(n)).collect::<HashSet<_>>().into_iter().collect();
    if !missing.is_empty() {
        let r = mc(http, chain, &missing.iter().map(|n| (n.clone(), unhex("c45a0155"))).collect::<Vec<_>>()).await;
        for (n, b) in missing.iter().zip(r) {
            if let Some(b) = b {
                factories.insert(n.clone(), addr(&b, 0));
            }
        }
    }
    let key = |p: &Pos| format!("{}:{}:{}:{}", p.npm, p.token0, p.token1, p.fee_or_spacing);
    let mut uniq: Vec<usize> = Vec::new();
    let mut seen = HashSet::new();
    for (i, p) in ps.iter().enumerate() {
        if seen.insert(key(p)) {
            uniq.push(i);
        }
    }
    let pool_calls: Vec<(String, Vec<u8>)> = uniq
        .iter()
        .map(|&i| {
            let p = &ps[i];
            let fac = factories.get(&p.npm).cloned().unwrap_or_else(|| ZERO.into());
            let data = match p.layout {
                // A pool of another deployer is not the pair's own one: asked with no tokens, so it stays not known.
                Layout::AlgebraPlus if p.fee_or_spacing != 0 => call_data("poolByPair(address,address)", &[aw(ZERO), aw(ZERO)]),
                Layout::Algebra | Layout::AlgebraV1 | Layout::AlgebraPlus => call_data("poolByPair(address,address)", &[aw(&p.token0), aw(&p.token1)]),
                Layout::Slip | Layout::Compact => call_data("getPool(address,address,int24)", &[aw(&p.token0), aw(&p.token1), sword(p.fee_or_spacing)]),
                Layout::V3 => call_data("getPool(address,address,uint24)", &[aw(&p.token0), aw(&p.token1), uw(p.fee_or_spacing as u128)]),
            };
            (fac, data)
        })
        .collect();
    let pools = mc(http, chain, &pool_calls).await;
    let mut pool_of: HashMap<String, String> = HashMap::new();
    for (&i, b) in uniq.iter().zip(pools) {
        if let Some(b) = b {
            let a = addr(&b, 0);
            if a != ZERO {
                pool_of.insert(key(&ps[i]), a);
            }
        }
    }
    // 2) price, tick and fee per pool, fee growth globals.
    let pool_list: Vec<(String, Layout)> = uniq.iter().filter_map(|&i| pool_of.get(&key(&ps[i])).map(|a| (a.clone(), ps[i].layout))).collect::<Vec<_>>();
    let mut state_calls = Vec::new();
    for (a, l) in &pool_list {
        let algebra = l.algebra();
        state_calls.push((a.clone(), unhex(if algebra { "e76c01e4" } else { "3850c7bd" }))); // globalState() / slot0()
        state_calls.push((a.clone(), unhex("ddca3f43"))); // fee()
        state_calls.push((a.clone(), unhex(if algebra { "6378ae44" } else { "f3058399" }))); // totalFeeGrowth0Token / feeGrowthGlobal0X128
        state_calls.push((a.clone(), unhex(if algebra { "ecdecf42" } else { "46141319" }))); // totalFeeGrowth1Token / feeGrowthGlobal1X128
    }
    let st = mc(http, chain, &state_calls).await;
    let mut state: HashMap<String, (f64, i64, Option<i64>, Vec<u8>, Vec<u8>)> = HashMap::new();
    for (i, (a, l)) in pool_list.iter().enumerate() {
        let Some(s) = &st[i * 4] else { continue };
        let fee = if l.algebra() { Some(u(s, 2) as i64) } else { st[i * 4 + 1].as_ref().map(|b| u(b, 0) as i64) };
        let g0 = st[i * 4 + 2].clone().unwrap_or_default();
        let g1 = st[i * 4 + 3].clone().unwrap_or_default();
        state.insert(a.clone(), (f(s, 0), int(s, 1), fee, g0, g1));
    }
    // 3) ticks for live fee growth (not Ramses: its tick struct differs; tokensOwed only there).
    let live: Vec<usize> = (0..ps.len()).filter(|&i| ps[i].liquidity > 0 && ps[i].layout != Layout::Compact && pool_of.get(&key(&ps[i])).is_some_and(|a| state.get(a).is_some_and(|s| s.3.len() >= 32 && s.4.len() >= 32))).collect();
    let tick_calls: Vec<(String, Vec<u8>)> = live
        .iter()
        .flat_map(|&i| {
            let p = &ps[i];
            let a = pool_of[&key(p)].clone();
            [(a.clone(), call_data("ticks(int24)", &[sword(p.tick_lower)])), (a, call_data("ticks(int24)", &[sword(p.tick_upper)]))]
        })
        .collect();
    let ticks = mc(http, chain, &tick_calls).await;
    for p in ps.iter_mut() {
        let k = key(p);
        if let Some(a) = pool_of.get(&k) {
            p.pool = Some(a.clone());
            if let Some(s) = state.get(a) {
                p.sqrt_price = s.0;
                p.tick = s.1;
                p.fee_ppm = s.2.or(if p.layout == Layout::V3 { Some(p.fee_or_spacing) } else { None });
            }
        }
        p.fees0 = p.owed0;
        p.fees1 = p.owed1;
    }
    for (j, &i) in live.iter().enumerate() {
        let (Some(lo), Some(hi)) = (&ticks[j * 2], &ticks[j * 2 + 1]) else { continue };
        let p = &ps[i];
        let (o0, o1) = outside(p.layout);
        let (s, p) = (&state[p.pool.as_ref().unwrap()], &mut ps[i]);
        grow(p, [&s.3, &s.4], [w(lo, o0), w(lo, o1)], [w(hi, o0), w(hi, o1)]);
    }
}

/// Where ticks() keeps the fee growth outside, for token0 and token1.
fn outside(l: Layout) -> (usize, usize) {
    match l {
        Layout::Algebra | Layout::AlgebraPlus => (4, 5),
        Layout::Slip => (3, 4),
        _ => (2, 3),
    }
}

/// Adds to what the position is owed the fees earned since it was last touched: from the pool's fee growth and the
/// growth outside its two ticks, for token0 and token1.
fn grow(p: &mut Pos, global: [&[u8]; 2], lo: [&[u8]; 2], hi: [&[u8]; 2]) {
    let inside = |global: &[u8], below: &[u8], above: &[u8]| -> [u8; 32] {
        let b = if p.tick >= p.tick_lower { below.to_vec() } else { sub256_bytes(global, below).to_vec() };
        let a = if p.tick < p.tick_upper { above.to_vec() } else { sub256_bytes(global, above).to_vec() };
        sub256_bytes(&sub256_bytes(global, &b), &a)
    };
    let in0 = inside(global[0], lo[0], hi[0]);
    let in1 = inside(global[1], lo[1], hi[1]);
    let l = p.liquidity as f64;
    let two128 = 2f64.powi(128);
    let d0 = sub256(&in0, &p.fgi0) * l / two128;
    let d1 = sub256(&in1, &p.fgi1) * l / two128;
    // A wrapped subtraction from a bad read shows up as an absurd number: keep tokensOwed then.
    if d0 < two128 && d1 < two128 {
        p.fees0 = p.owed0 + d0;
        p.fees1 = p.owed1 + d1;
    }
}

/// One position as auto management (autolp.rs) needs it: what it is, and its pool's live state.
#[derive(Clone, Debug)]
pub(crate) struct One {
    pub protocol: &'static str,
    pub algebra: bool,
    pub token0: String,
    pub token1: String,
    pub sym0: String,
    pub sym1: String,
    pub dec0: u32,
    pub dec1: u32,
    /// The pool's fee in hundredths of a bip, and its tick spacing.
    pub fee: i64,
    pub spacing: i64,
    pub tick_lower: i64,
    pub tick_upper: i64,
    pub liquidity: u128,
    pub pool: String,
    pub sqrt_price: f64,
    pub tick: i64,
    pub amount0: f64,
    pub amount1: f64,
    pub fees0: f64,
    pub fees1: f64,
}

/// Those positions of one manager, in order. An error when any part of the read is missing: auto management acts on the
/// answer, so half a position is worth less than none.
pub(crate) async fn read_exact(http: &reqwest::Client, chain: i64, npm: &str, ids: &[u128]) -> Result<Vec<One>, String> {
    let d = DEXES.iter().find(|d| d.chain == chain && d.npm.eq_ignore_ascii_case(npm)).ok_or("unknown position manager")?;
    let mut ps = read_positions(http, d, ZERO, ids).await;
    if ps.len() != ids.len() {
        return Err("could not read the position".into());
    }
    enrich(http, chain, &mut ps).await;
    let tokens: Vec<String> = ps.iter().flat_map(|p| [p.token0.clone(), p.token1.clone()]).collect();
    let meta = token_meta(http, chain, &tokens).await;
    ps.iter()
        .map(|p| {
            let pool = p.pool.clone().filter(|_| p.sqrt_price > 0.0).ok_or("could not read the pool")?;
            // token_meta answers "?" when a token did not answer; its decimals are a guess then.
            let of = |t: &String| meta.get(t).filter(|m| m.0 != "?").cloned().ok_or("could not read the tokens");
            let ((sym0, dec0), (sym1, dec1)) = (of(&p.token0)?, of(&p.token1)?);
            let (amount0, amount1) = amounts(p);
            let spacing = match p.layout {
                Layout::Slip | Layout::Compact => p.fee_or_spacing,
                Layout::Algebra => 60,
                Layout::AlgebraV1 | Layout::AlgebraPlus => 0,
                Layout::V3 => match p.fee_or_spacing { 100 => 1, 200 => 4, 50 | 500 => 10, 1000 => 20, 2000 => 40, 3000 => 60, 10_000 => 200, 20_000 => 400, _ => 0 },
            };
            Ok(One {
                protocol: p.protocol, algebra: p.layout == Layout::Algebra, token0: p.token0.clone(), token1: p.token1.clone(), sym0, sym1, dec0, dec1,
                fee: p.fee_ppm.unwrap_or(p.fee_or_spacing), spacing, tick_lower: p.tick_lower, tick_upper: p.tick_upper, liquidity: p.liquidity, pool,
                sqrt_price: p.sqrt_price, tick: p.tick, amount0, amount1, fees0: p.fees0, fees1: p.fees1,
            })
        })
        .collect()
}

// ---- staking ----

/// Remembered pool -> gauge lists (they only grow), per chain and source, refreshed with only the new indexes.
fn gauge_lists() -> &'static Mutex<HashMap<String, (Instant, Vec<String>, usize)>> {
    static G: OnceLock<Mutex<HashMap<String, (Instant, Vec<String>, usize)>>> = OnceLock::new();
    G.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Every gauge of a voter (UP) or of an Aero factory's pools, remembered; re-read at most every 10 minutes and only
/// for pools added since.
async fn gauges(http: &reqwest::Client, chain: i64, source: &str, aero: bool) -> Vec<String> {
    let k = format!("{chain}:{source}");
    let (known, have) = {
        let g = gauge_lists().lock().unwrap();
        match g.get(&k) {
            Some((at, list, n)) if at.elapsed() < Duration::from_mins(10) => return list.clone(),
            Some((_, list, n)) => (list.clone(), *n),
            None => (vec![], 0),
        }
    };
    let len_sig = if aero { "allPoolsLength()" } else { "length()" };
    let n = mc(http, chain, &[(source.to_string(), unhex(&selector(len_sig)))]).await;
    let n = n[0].as_ref().map(|b| u(b, 0) as usize).unwrap_or(have);
    let mut list = known;
    if n > have {
        let pool_calls: Vec<(String, Vec<u8>)> = (have..n).map(|i| (source.to_string(), call_data(if aero { "allPools(uint256)" } else { "pools(uint256)" }, &[uw(i as u128)]))).collect();
        let pools: Vec<String> = mc(http, chain, &pool_calls).await.into_iter().flatten().map(|b| addr(&b, 0)).collect();
        let gauge_calls: Vec<(String, Vec<u8>)> = pools.iter().map(|p| if aero { (p.clone(), unhex(&selector("gauge()"))) } else { (source.to_string(), call_data("gauges(address)", &[aw(p)])) }).collect();
        let mut seen_gauges: std::collections::HashSet<String> = list.iter().cloned().collect();
        for g in mc(http, chain, &gauge_calls).await.into_iter().flatten() {
            let a = addr(&g, 0);
            if a != ZERO && seen_gauges.insert(a.clone()) {
                list.push(a);
            }
        }
    }
    gauge_lists().lock().unwrap().insert(k, (Instant::now(), list.clone(), n.max(have)));
    list
}

/// Positions the owners have staked. Aero's gauges are walked by one program where a node runs it, the rest is read
/// for each owner as in `staked`.
async fn all_staked(http: &reqwest::Client, chain: i64, owners: &[String]) -> Vec<Pos> {
    let one = async {
        match DEXES.iter().find(|d| d.chain == chain && d.protocol == "aero-cl") {
            Some(d) => oneread::staked(http, d, owners, None).await,
            None => None,
        }
    };
    let (one, rest) = futures::join!(one, join_all(owners.iter().map(|o| staked(http, chain, o, false))));
    let aero = match one {
        Some(ps) => ps,
        None => join_all(owners.iter().map(|o| staked(http, chain, o, true))).await.concat(),
    };
    rest.into_iter().flatten().chain(aero).collect()
}

/// Positions an owner has staked: in Aero's gauges (factory pools), or else UP gauges (voter) and Giga's MasterChef farm.
async fn staked(http: &reqwest::Client, chain: i64, owner: &str, aero: bool) -> Vec<Pos> {
    let mut out = Vec::new();
    let venues: Vec<(&Dex, Option<&str>, bool, &str)> = DEXES
        .iter()
        .filter(|d| d.chain == chain && (d.protocol == "aero-cl") == aero)
        .filter_map(|d| match d.protocol {
            "up-v3" => Some((d, Some(UP_VOTER), false, "UP")),
            "aero-cl" => Some((d, None, true, "AERO")),
            "giga-v3" => Some((d, None, false, "GIGA")),
            _ => None,
        })
        .collect();
    let per_venue = join_all(venues.into_iter().map(|(d, voter, aero, reward)| async move {
        let entries: Vec<(u128, String, bool)> = if d.protocol == "giga-v3" {
            let n = mc(http, chain, &[(GIGA_CHEF.into(), call_data("balanceOf(address)", &[aw(owner)]))]).await;
            let n = n[0].as_ref().map(|b| u(b, 0) as usize).unwrap_or(0).min(100);
            let calls: Vec<(String, Vec<u8>)> = (0..n).map(|i| (GIGA_CHEF.to_string(), call_data("tokenOfOwnerByIndex(address,uint256)", &[aw(owner), uw(i as u128)]))).collect();
            mc(http, chain, &calls).await.into_iter().flatten().map(|b| (u(&b, 0), GIGA_CHEF.to_string(), false)).collect()
        } else {
            let src = if aero { d.factory } else { voter.unwrap() };
            let gs = gauges(http, chain, src, aero).await;
            let calls: Vec<(String, Vec<u8>)> = gs.iter().map(|g| (g.clone(), call_data("stakedValues(address)", &[aw(owner)]))).collect();
            let mut e = Vec::new();
            for (g, b) in gs.iter().zip(mc(http, chain, &calls).await) {
                let Some(b) = b else { continue };
                if b.len() < 64 {
                    continue;
                }
                let n = u(&b, 1) as usize;
                for i in 0..n.min(50) {
                    e.push((u(&b, 2 + i), g.clone(), aero));
                }
            }
            e
        };
        if entries.is_empty() {
            return vec![];
        }
        let earned_calls: Vec<(String, Vec<u8>)> = entries
            .iter()
            .map(|(id, c, aero)| {
                if d.protocol == "giga-v3" {
                    (c.clone(), call_data("pendingReward(uint256)", &[uw(*id)]))
                } else if *aero {
                    (c.clone(), calldata("earned(address,uint256[])", &[T::Addr(owner.into()), T::Arr(vec![T::U(*id)])]).trim_prefix("0x").to_string().pipe_unhex())
                } else {
                    (c.clone(), call_data("earned(address,uint256)", &[aw(owner), uw(*id)]))
                }
            })
            .collect();
        let ids: Vec<u128> = entries.iter().map(|e| e.0).collect();
        let (earned, mut ps) = futures::join!(mc(http, chain, &earned_calls), read_positions(http, d, owner, &ids));
        for p in ps.iter_mut() {
            if let Some(i) = entries.iter().position(|e| e.0 == p.id) {
                let e = earned[i].as_ref().map(|b| f(b, 0) / 1e18).unwrap_or(0.0);
                p.staked = Some(json!({ "in": if d.protocol == "giga-v3" { "farm" } else { "gauge" }, "contract": entries[i].1, "reward": reward, "earned": round_sig(e) }));
            }
        }
        ps
    }))
    .await;
    for ps in per_venue {
        out.extend(ps);
    }
    out
}

trait PipeUnhex {
    fn pipe_unhex(self) -> Vec<u8>;
}
impl PipeUnhex for String {
    fn pipe_unhex(self) -> Vec<u8> {
        unhex(&self)
    }
}

// ---- NFT index first ----

/// Chains Blockscout PRO (BLOCKSCOUT_API_KEY) indexes: Ethereum, Robinhood Chain, Arc. Base needs a paid plan, BNB
/// Chain has no Blockscout.
const BLOCKSCOUT_CHAINS: &[i64] = &[1, 4663, 5042];

/// One Blockscout PRO request: at most four in flight across the whole server (it refuses more than five at once with
/// 429), retried twice after a short wait on a 429 or a failure.
pub(crate) async fn blockscout_get(http: &reqwest::Client, url: &str) -> Option<Value> {
    // Out of credits (402): asking again only makes every wallet wait. Tried again after ten minutes.
    static BROKE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    use std::sync::atomic::Ordering::Relaxed;
    let now = crate::walletcheck::now_ms();
    if now - BROKE.load(Relaxed) < 600_000 {
        return None;
    }
    static GATE: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    let gate = GATE.get_or_init(|| tokio::sync::Semaphore::new(4));
    for attempt in 0..3 {
        let r = {
            let _permit = gate.acquire().await.ok()?;
            http.get(url).timeout(Duration::from_secs(8)).send().await
        };
        match r {
            Ok(r) if r.status().is_success() => return r.json().await.ok(),
            Ok(r) if r.status().as_u16() == 402 => {
                tracing::warn!("Blockscout is out of credits (402)");
                BROKE.store(now, Relaxed);
                return None;
            }
            _ => tokio::time::sleep(Duration::from_millis(400 * (attempt + 1))).await,
        }
    }
    None
}

/// The V4 positions a wallet holds, from Blockscout: the last resort, when the chain itself could not be asked. Its free
/// credits are few, and the V3 managers list a wallet's positions themselves.
async fn blockscout_v4(http: &reqwest::Client, v: &V4, owner: &str) -> Option<Vec<u128>> {
    if !BLOCKSCOUT_CHAINS.contains(&v.chain) {
        return None;
    }
    let key = crate::keys::get("BLOCKSCOUT_API_KEY")?;
    let mut ids = Vec::new();
    let mut next = String::new();
    for _ in 0..5 {
        let page = blockscout_get(http, &format!("https://api.blockscout.com/{}/api/v2/tokens/{}/instances?holder_address_hash={owner}&apikey={key}{next}", v.chain, v.posm)).await?;
        ids.extend(page["items"].as_array()?.iter().filter_map(|i| i["id"].as_str()?.parse::<u128>().ok()));
        match page["next_page_params"].as_object() {
            Some(p) if !p.is_empty() => next = p.iter().map(|(k, v)| format!("&{k}={}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect(),
            _ => return Some(ids),
        }
    }
    // More pages than we read: half a list is not the list.
    None
}

/// Base and BNB Chain through Alchemy's NFT API (ALCHEMY_KEY, a limited free key): only the position managers BTB
/// reads are asked about, so each lookup stays small. None when there is no key or it does not answer.
async fn alchemy_nfts(http: &reqwest::Client, chain: i64, owner: &str) -> Option<Vec<(String, u128)>> {
    let key = crate::keys::get("ALCHEMY_KEY")?;
    let net = match chain {
        8453 => "base-mainnet",
        56 => "bnb-mainnet",
        130 => "unichain-mainnet",
        _ => return None,
    };
    let mut contracts: Vec<&str> = DEXES.iter().filter(|d| d.chain == chain).map(|d| d.npm).collect();
    contracts.extend(V4S.iter().filter(|v| v.chain == chain).map(|v| v.posm));
    contracts.sort();
    contracts.dedup();
    let filter: String = contracts.iter().map(|c| format!("&contractAddresses[]={c}")).collect();
    let mut out = Vec::new();
    let mut page = String::new();
    for _ in 0..3 {
        let url = format!("https://{net}.g.alchemy.com/nft/v3/{}/getNFTsForOwner?owner={owner}&withMetadata=false&pageSize=100{filter}{page}", key.trim());
        let v: Value = http.get(url).timeout(Duration::from_secs(8)).send().await.ok().filter(|r| r.status().is_success())?.json().await.ok()?;
        for n in v["ownedNfts"].as_array().into_iter().flatten() {
            // withMetadata=false answers {contractAddress, tokenId}; with metadata it is {contract: {address}, tokenId}.
            let c = n["contractAddress"].as_str().or(n["contract"]["address"].as_str());
            if let (Some(c), Some(id)) = (c, n["tokenId"].as_str().and_then(|x| x.parse::<u128>().ok())) {
                out.push((c.to_lowercase(), id));
            }
        }
        match v["pageKey"].as_str() {
            Some(k) if !k.is_empty() => page = format!("&pageKey={k}"),
            _ => break,
        }
    }
    Some(out)
}

// ---- Uniswap V4 ----

async fn krystal(http: &reqwest::Client, wallet: &str) -> Option<Vec<Value>> {
    let url = format!("https://api.krystal.app/all/v1/lp/userPositions?addresses={wallet}&chainIds=1,56,8453&positionStatus=open&orderBy=lastAction&orderASC=false&limit=100&offset=0");
    let v: Value = http.get(url).header("accept", "application/json").timeout(Duration::from_secs(5)).send().await.ok()?.json().await.ok()?;
    Some(v["positions"].as_array()?.iter().filter(|p| !p["status"].as_str().unwrap_or("").to_uppercase().contains("CLOSED") && p["closedTime"].as_i64().unwrap_or(0) == 0).cloned().collect())
}

async fn rpc(http: &reqwest::Client, chain: i64, method: &str, params: Value) -> Result<Value, String> {
    let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }), Duration::from_secs(20)).await?;
    if let Some(e) = v.get("error") {
        return Err(e["message"].as_str().unwrap_or("rpc error").to_string());
    }
    Ok(v["result"].clone())
}

/// Token ids sent to the owner on a V4 position manager, from Transfer logs. A node that caps the block span
/// (Robinhood Chain: 10M) is walked in chunks, two at a time, so older positions are not missed.
async fn v4_log_ids(http: &reqwest::Client, v: &V4, owner: &str) -> Result<Vec<u128>, String> {
    let topic = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
    let to = format!("0x{}", hex(&aw(owner)));
    let head = u64::from_str_radix(rpc(http, v.chain, "eth_blockNumber", json!([])).await?.as_str().unwrap_or("0x0").trim_prefix("0x"), 16).unwrap_or(0);
    let q = |from: u64, toblk: u64| rpc(http, v.chain, "eth_getLogs", json!([{ "address": v.posm, "topics": [topic, null, to], "fromBlock": format!("0x{from:x}"), "toBlock": format!("0x{toblk:x}") }]));
    // A work list of block ranges, two in flight: a node that caps the span (Robinhood Chain: 10M, others less)
    // gets that range split by its own cap; the pool may route chunks to different nodes, so each answer decides.
    let cap_of = |e: &str| -> Option<u64> { e.split("only ").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|n| n.parse().ok()) };
    let mut todo: Vec<(u64, u64)> = vec![(v.deploy_block, head)];
    let mut logs: Vec<Value> = Vec::new();
    let mut tries = 0;
    while !todo.is_empty() {
        tries += 1;
        if tries > 60 {
            return Err("too many log ranges".into());
        }
        let batch: Vec<(u64, u64)> = todo.drain(..todo.len().min(2)).collect();
        let res = join_all(batch.iter().map(|(a, b)| q(*a, *b))).await;
        for ((a, b), r) in batch.into_iter().zip(res) {
            match r {
                Ok(x) => logs.extend(x.as_array().cloned().unwrap_or_default()),
                Err(e) => match cap_of(&e) {
                    Some(cap) if cap > 1 => {
                        let step = cap - 1;
                        let mut x = a;
                        while x <= b {
                            todo.push((x, (x + step).min(b)));
                            x += step + 1;
                        }
                    }
                    // Anything else (a rate limit the pool could not route around): one more try, then give up.
                    _ if !e.contains("retry") => {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                        match q(a, b).await {
                            Ok(x) => logs.extend(x.as_array().cloned().unwrap_or_default()),
                            Err(e2) => return Err(e2),
                        }
                    }
                    _ => return Err(e),
                },
            }
        }
    }
    let mut ids: Vec<u128> = logs.iter().filter_map(|l| l["topics"][3].as_str().map(|t| u(&unhex(t), 0))).collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// How many V4 position NFTs a wallet holds, from the position manager itself; None when it did not answer.
async fn v4_count(http: &reqwest::Client, v: &V4, owner: &str) -> Option<u128> {
    let r = mc(http, v.chain, &[(v.posm.to_string(), call_data("balanceOf(address)", &[aw(owner)]))]).await;
    r[0].as_ref().filter(|b| b.len() >= 32).map(|b| u(b, 0))
}

/// Whether a wallet that never sent anything on a chain was still given a position NFT there. True too when not known.
async fn given_positions(http: &reqwest::Client, chain: i64, wallet: &str) -> bool {
    let mut l: Vec<&str> = DEXES.iter().filter(|d| d.chain == chain).map(|d| d.npm).chain(V4S.iter().filter(|v| v.chain == chain).map(|v| v.posm)).collect();
    l.sort_unstable();
    l.dedup();
    let r = mc(http, chain, &l.iter().map(|c| (c.to_string(), call_data("balanceOf(address)", &[aw(wallet)]))).collect::<Vec<_>>()).await;
    r.iter().any(|b| b.as_ref().is_none_or(|b| b.len() < 32 || u(b, 0) > 0))
}

async fn v4_positions(http: &reqwest::Client, v: &V4, owner: &str, known: Option<Vec<u128>>) -> Result<Vec<Pos>, String> {
    let mut ids = match known {
        Some(ids) => ids,
        None => v4_log_ids(http, v, owner).await?,
    };
    ids.sort_unstable();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let ids: Vec<u128> = ids.into_iter().rev().take(MOST).collect();
    let own = mc(http, v.chain, &ids.iter().map(|id| (v.posm.to_string(), call_data("ownerOf(uint256)", &[uw(*id)]))).collect::<Vec<_>>()).await;
    let ids: Vec<u128> = ids.iter().zip(own).filter(|(_, o)| o.as_ref().is_some_and(|b| addr(b, 0).eq_ignore_ascii_case(owner))).map(|(i, _)| *i).collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let info = mc(http, v.chain, &ids.iter().flat_map(|id| [(v.posm.to_string(), call_data("getPoolAndPositionInfo(uint256)", &[uw(*id)])), (v.posm.to_string(), call_data("getPositionLiquidity(uint256)", &[uw(*id)]))]).collect::<Vec<_>>()).await;
    let mut out = Vec::new();
    let mut keyed = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let (Some(k), Some(l)) = (&info[i * 2], &info[i * 2 + 1]) else { continue };
        let packed = w(k, 5);
        if packed.iter().all(|x| *x == 0) {
            continue;
        }
        // PositionInfo: poolId (200 bits) | tickUpper (24) | tickLower (24) | hasSubscriber (8).
        let p = u128::from_be_bytes(packed[16..32].try_into().unwrap());
        let s24 = |x: u128| { let v = (x & 0xff_ffff) as i64; if v >= 0x80_0000 { v - 0x100_0000 } else { v } };
        let (tl, tu) = (s24(p >> 8), s24(p >> 32));
        let pool_id = keccak(&k[..160]);
        keyed.push((pool_id, tl, tu, *id));
        out.push(Pos {
            chain: v.chain, owner: owner.to_lowercase(), dex: "Uniswap V4", protocol: "uniswap-v4", npm: v.posm.to_lowercase(), id: *id,
            token0: addr(k, 0), token1: addr(k, 1), fee_or_spacing: u(k, 2) as i64, tick_lower: tl, tick_upper: tu, liquidity: u(l, 0),
            fgi0: vec![0; 32], fgi1: vec![0; 32], owed0: 0.0, owed1: 0.0, layout: Layout::V3, pool: Some(format!("0x{}", hex(&pool_id))),
            sqrt_price: 0.0, tick: 0, fee_ppm: Some(u(k, 2) as i64), fees0: 0.0, fees1: 0.0, staked: None,
        });
    }
    // Price and fees from the StateView: getSlot0(poolId), getFeeGrowthInside(poolId, lower, upper),
    // getPositionInfo(poolId, keccak(posm, lower, upper, salt = tokenId)).
    let calls: Vec<(String, Vec<u8>)> = keyed
        .iter()
        .flat_map(|(pid, tl, tu, id)| {
            let mut pk = unhex(v.posm);
            pk.extend_from_slice(&sword(*tl)[29..]);
            pk.extend_from_slice(&sword(*tu)[29..]);
            pk.extend_from_slice(&uw(*id));
            let key = keccak(&pk);
            [
                (v.state_view.to_string(), call_data("getSlot0(bytes32)", &[*pid])),
                (v.state_view.to_string(), call_data("getFeeGrowthInside(bytes32,int24,int24)", &[*pid, sword(*tl), sword(*tu)])),
                (v.state_view.to_string(), call_data("getPositionInfo(bytes32,bytes32)", &[*pid, key])),
            ]
        })
        .collect();
    let r = mc(http, v.chain, &calls).await;
    for (i, p) in out.iter_mut().enumerate() {
        if let Some(s) = &r[i * 3] {
            p.sqrt_price = f(s, 0);
            p.tick = int(s, 1);
        }
        if let (Some(g), Some(pi)) = (&r[i * 3 + 1], &r[i * 3 + 2]) {
            let l = u(pi, 0) as f64;
            let two128 = 2f64.powi(128);
            let d0 = sub256(w(g, 0), w(pi, 1)) * l / two128;
            let d1 = sub256(w(g, 1), w(pi, 2)) * l / two128;
            if d0 < two128 && d1 < two128 {
                p.fees0 = d0;
                p.fees1 = d1;
            }
        }
    }
    Ok(out)
}

// ---- amounts and output ----

fn amounts(p: &Pos) -> (f64, f64) {
    let l = p.liquidity as f64;
    if l == 0.0 || p.sqrt_price == 0.0 {
        return (0.0, 0.0);
    }
    let sp = p.sqrt_price / 2f64.powi(96);
    let sa = 1.0001f64.powf(p.tick_lower as f64 / 2.0);
    let sb = 1.0001f64.powf(p.tick_upper as f64 / 2.0);
    if sp <= sa {
        (l * (sb - sa) / (sa * sb), 0.0)
    } else if sp >= sb {
        (0.0, l * (sb - sa))
    } else {
        (l * (sb - sp) / (sp * sb), l * (sp - sa))
    }
}

pub(crate) fn round_sig(x: f64) -> Value {
    if x == 0.0 || !x.is_finite() {
        return json!(0);
    }
    let d = (5 - x.abs().log10().floor() as i32).clamp(0, 18);
    let m = 10f64.powi(d);
    json!((x * m).round() / m)
}

/// How far (in %) a pool's own price may be from the market before it is called out.
const OFF_MARKET_PCT: f64 = 3.0;

/// The price part of a position. `current` is the pool's own price. A pool can stop at the edge of its last range, with
/// nothing left to trade against, while the market moves on: `market` (from both tokens' USD prices) shows that, and
/// `marketInRange` says whether the position would be in range at it.
pub(crate) fn price_json(current: f64, range: Option<(f64, f64)>, market: Option<f64>, unit: String) -> Value {
    let mut v = json!({ "current": if current > 0.0 { round_sig(current) } else { Value::Null } });
    match range {
        Some((lo, hi)) => { v["rangeLow"] = round_sig(lo); v["rangeHigh"] = round_sig(hi); }
        None => v["range"] = json!("full range"),
    }
    v["unit"] = json!(unit);
    // How far the price has to move, in %, to reach each end; out of range, `toEnterPct` is the move back in.
    let distances = |v: &mut Value, from: f64| {
        let Some((lo, hi)) = range.filter(|_| from > 0.0) else { return };
        let to = |x: f64| json!(((x / from - 1.0) * 10_000.0).round() / 100.0 + 0.0);
        v["toLowPct"] = to(lo);
        v["toHighPct"] = to(hi);
        // Prices from ticks and from the pool's square root differ in the last digits.
        if from < lo * (1.0 - 1e-9) {
            v["toEnterPct"] = to(lo);
        } else if from >= hi * (1.0 - 1e-9) {
            v["toEnterPct"] = to(hi);
        }
    };
    distances(&mut v, current);
    let Some(m) = market.filter(|m| m.is_finite() && *m > 0.0 && current > 0.0) else { return v };
    v["market"] = round_sig(m);
    let off = (current / m - 1.0) * 100.0;
    if off.abs() < OFF_MARKET_PCT {
        return v;
    }
    v["offMarketPct"] = json!((off * 10.0).round() / 10.0);
    let mut note = format!("This pool's own price is {:.1}% {} the market price.", off.abs(), if off > 0.0 { "above" } else { "below" });
    if let Some((lo, hi)) = range {
        let inside = m >= lo && m < hi;
        v["marketInRange"] = json!(inside);
        if !inside {
            // The pool's price is stopped at an edge, so the move that counts is the market's.
            distances(&mut v, m);
            note.push_str(" At the market price this position is out of range: it holds one token and earns no fees until the market comes back into the range.");
        }
    }
    v["note"] = json!(note);
    v
}

/// The wallet's positions under auto management: their smart wallets are read too.
async fn managed(wallet: &str) -> Vec<Value> {
    let jobs = crate::autolp::jobs_of(wallet).await;
    if jobs.is_none() && crate::autolp::unreadable() {
        crate::missed::note(0, "positions held in a BTB smart wallet");
    }
    jobs.unwrap_or_default()
}

pub async fn wallet_positions(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    crate::missed::collect(read_wallet(a, ctx.http)).await
}

struct Rows {
    rows: Vec<Value>,
    value: f64,
    fees: f64,
    unpriced: usize,
    rewards_usd: f64,
}

/// The positions as the tools show them: tokens named, amounts and fees in whole units, priced.
async fn rows(http: &reqwest::Client, wallet: &str, all: &[Pos], jobs: &[Value], kr: Option<&[Value]>) -> Rows {
    let chains: Vec<i64> = CHAINS.iter().copied().filter(|c| all.iter().any(|p| p.chain == *c)).collect();
    let mut meta: HashMap<(i64, String), (String, u32)> = HashMap::new();
    for c in chains.iter() {
        let toks: Vec<String> = all.iter().filter(|p| p.chain == *c).flat_map(|p| [p.token0.clone(), p.token1.clone()]).collect();
        if !toks.is_empty() {
            for (t, m) in token_meta(http, *c, &toks).await {
                meta.insert((*c, t), m);
            }
        }
    }
    let wrapped = |c: i64, t: &str| -> String {
        if t != ZERO {
            return t.to_string();
        }
        match c {
            8453 => "0x4200000000000000000000000000000000000006".into(),
            56 => "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c".into(),
            1 => "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2".into(),
            130 | 10 => "0x4200000000000000000000000000000000000006".into(),
            42161 => "0x82af49447d8a07e3bd95bd0d56f35241523fbab1".into(),
            137 => "0x0d500b1d8e8ef31e21c99d1db9a6444d3adf1270".into(),
            43114 => "0xb31f66aa3c1e785363f0875a1b74e27b85fd66c7".into(),
            99901 => "0xba876237b0f021a6c6d852d6c26e107997cc5e81".into(),
            _ => t.to_string(),
        }
    };
    let keys: Vec<(i64, String)> = all.iter().flat_map(|p| [(p.chain, wrapped(p.chain, &p.token0)), (p.chain, wrapped(p.chain, &p.token1))]).collect();
    let mut prices = crate::portfolio::prices(http, &keys).await;
    // Chains DefiLlama does not price (Elysium, ...): LI.FI's list price, for what is missing.
    for c in chains.iter() {
        let missing: Vec<&(i64, String)> = keys.iter().filter(|k| k.0 == *c && !prices.contains_key(*k)).collect();
        if missing.is_empty() {
            continue;
        }
        let list = crate::tokens::token_list(http, *c).await;
        for k in missing {
            let want = if k.1 == ZERO { ZERO.to_string() } else { k.1.clone() };
            if let Some(p) = list.iter().find(|t| t.address == want).and_then(|t| t.price) {
                prices.insert((*c, k.1.clone()), p);
            }
        }
    }

    let (mut value, mut fees, mut unpriced) = (0.0, 0.0, 0usize);
    let mut rows: Vec<Value> = all
        .iter()
        .map(|p| {
            let (m0, m1) = (meta.get(&(p.chain, p.token0.clone())).cloned().unwrap_or(("?".into(), 18)), meta.get(&(p.chain, p.token1.clone())).cloned().unwrap_or(("?".into(), 18)));
            let (r0, r1) = amounts(p);
            let (a0, a1) = (r0 / 10f64.powi(m0.1 as i32), r1 / 10f64.powi(m1.1 as i32));
            let (f0, f1) = (p.fees0 / 10f64.powi(m0.1 as i32), p.fees1 / 10f64.powi(m1.1 as i32));
            let p0 = prices.get(&(p.chain, wrapped(p.chain, &p.token0))).copied();
            let p1 = prices.get(&(p.chain, wrapped(p.chain, &p.token1))).copied();
            let market = p0.zip(p1).filter(|(_, y)| *y > 0.0).map(|(x, y)| x / y);
            // One side with no market price (a token DefiLlama does not list) counts as nothing, so the position is
            // still valued at what its priced side is worth instead of showing no value at all.
            let (p0, p1) = match (p0, p1) {
                (Some(x), None) => (Some(x), Some(0.0)),
                (None, Some(y)) => (Some(0.0), Some(y)),
                other => other,
            };
            let (vu, fu) = match (p0, p1) {
                (Some(x), Some(y)) => (Some(a0 * x + a1 * y), Some(f0 * x + f1 * y)),
                _ => (None, None),
            };
            match vu {
                Some(v) => {
                    value += v;
                    fees += fu.unwrap_or(0.0);
                }
                None => unpriced += 1,
            }
            let scale = 10f64.powi(m0.1 as i32 - m1.1 as i32);
            let px = |t: i64| 1.0001f64.powf(t as f64) * scale;
            let current = (p.sqrt_price / 2f64.powi(96)).powi(2) * scale;
            let full = p.tick_lower <= -887_000 && p.tick_upper >= 887_000;
            // Without the pool's price there is no telling whether the position is in range.
            let unknown = p.sqrt_price == 0.0 && p.liquidity > 0;
            if unknown {
                crate::missed::note(p.chain, &format!("the pool price of {} #{}", p.dex, p.id));
            }
            let job = jobs.iter().find(|j| j["chainId"].as_f64().map(|x| x as i64) == Some(p.chain) && j["tokenId"].as_str() == Some(&p.id.to_string()));
            let k = kr.and_then(|rows| rows.iter().find(|r| r["chainId"].as_f64().map(|x| x as i64) == Some(p.chain) && r["tokenId"].as_str() == Some(&p.id.to_string())));
            json!({
                "chain": chain_name(p.chain), "chainId": p.chain, "pool": p.pool, "token0": p.token0, "token1": p.token1, "dex": p.dex, "pair": format!("{}-{}", m0.0, m1.0),
                "feePct": p.fee_ppm.map(|x| x as f64 / 10_000.0), "tokenId": p.id.to_string(), "positionManager": p.npm,
                "heldBy": if p.owner == wallet { "wallet" } else { "BTB smart wallet" }, "owner": p.owner,
                "inRange": if unknown { Value::Null } else { json!(p.liquidity > 0 && p.tick >= p.tick_lower && p.tick < p.tick_upper) },
                "price": price_json(current, (!full).then(|| (px(p.tick_lower), px(p.tick_upper))), market, format!("{} per {}", m1.0, m0.0)),
                "amounts": { m0.0.clone(): round_sig(a0), m1.0.clone(): round_sig(a1) },
                "uncollectedFees": { m0.0.clone(): round_sig(f0), m1.0.clone(): round_sig(f1) },
                "valueUsd": vu.map(|v| (v * 100.0).round() / 100.0), "uncollectedFeesUsd": fu.map(|v| (v * 100.0).round() / 100.0),
                "staked": p.staked, "closed": p.liquidity == 0,
                "autoManaged": job.map(|j| json!({ "active": j["active"], "status": j["status"], "checkEvery": format!("{} min", j["intervalMin"]), "rebalances": j["rebalances"], "compound": j["compound"] })),
                "krystal": k.map(|r| json!({ "pnlUsd": r["pnl"], "aprPct": r["apr"], "vsHoldUsd": r["compareWithHodl"], "depositedUsd": r["totalDepositValue"] })),
            })
        })
        .collect();
    // Gauge and farm rewards waiting (AERO, UP, GIGA), in USD: they are claimable money like fees.
    let mut rewards_usd = 0.0;
    for (row, p) in rows.iter_mut().zip(all.iter()) {
        let Some(st) = row["staked"].as_object().cloned() else { continue };
        let (Some(sym), Some(earned)) = (st.get("reward").and_then(|v| v.as_str()), st.get("earned").and_then(|v| v.as_f64())) else { continue };
        if earned <= 0.0 {
            continue;
        }
        let list = crate::tokens::token_list(http, p.chain).await;
        if let Some(px) = list.iter().find(|t| t.symbol.eq_ignore_ascii_case(sym)).and_then(|t| t.price) {
            let usd = (earned * px * 100.0).round() / 100.0;
            rewards_usd += usd;
            row["staked"]["earnedUsd"] = json!(usd);
        }
    }
    Rows { rows, value, fees, unpriced, rewards_usd }
}

async fn read_wallet(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "address")?.or(opt_str(a, "wallet")?).unwrap_or_default().trim().to_lowercase();
    if !crate::launchpads::is_addr(&wallet) {
        return Err(bad("address must be a 0x wallet address"));
    }
    let only = match opt_str(a, "chain")? {
        Some(c) => Some(crate::lite::token_chain_id(&c).filter(|id| CHAINS.contains(id)).ok_or_else(|| bad(WHICH))?),
        None => None,
    };
    let chains: Vec<i64> = CHAINS.iter().copied().filter(|c| only.is_none_or(|o| o == *c)).collect();
    let (jobs, kr, used) = futures::join!(
        managed(&wallet),
        krystal(http, &wallet),
        join_all(chains.iter().map(|c| { let w = wallet.clone(); async move { (*c, only.is_some() || match crate::tokens::used(http, *c, &w).await.0 {
            Some(true) => true,
            Some(false) => given_positions(http, *c, &w).await,
            None => {
                crate::missed::note(*c, "on-chain reads");
                true
            }
        }) } }))
    );
    let used: HashMap<i64, bool> = used.into_iter().collect();
    let smart: Vec<String> = jobs.iter().filter_map(|j| j["wallet"].as_str().map(str::to_lowercase)).filter(|w| *w != wallet).collect::<HashSet<_>>().into_iter().collect();
    let smart_chains = |w: &str, c: i64| jobs.iter().any(|j| j["chainId"].as_f64().map(|x| x as i64) == Some(c) && j["wallet"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(w)));

    let mut not_read: Vec<String> = Vec::new();
    let per_chain = join_all(chains.iter().map(|&c| {
        let wallet = wallet.clone();
        let smart = smart.clone();
        let kr = kr.clone();
        let used_here = *used.get(&c).unwrap_or(&true);
        async move {
            let mut owners: Vec<String> = Vec::new();
            if used_here {
                owners.push(wallet.clone());
            }
            owners.extend(smart.iter().filter(|w| smart_chains(w, c)).cloned());
            if owners.is_empty() {
                return (c, vec![], vec![], used_here);
            }
            let mut found: Vec<Pos> = Vec::new();
            let mut missed: Vec<String> = Vec::new();
            // V3-style managers and staking for every owner, and Uniswap V4 for the wallet, all at the same time.
            // The NFT index (which position NFTs an owner holds, in one call) is only asked when the chain did not say.
            let index: Vec<tokio::sync::OnceCell<Option<Vec<(String, u128)>>>> = owners.iter().map(|_| Default::default()).collect();
            let (index, owned_by) = (&index, &owners);
            let indexed = |i: usize| index[i].get_or_init(move || alchemy_nfts(http, c, &owned_by[i]));
            let v3_and_staked = async {
                let held = async {
                    let dexes: Vec<&Dex> = DEXES.iter().filter(|d| d.chain == c).collect();
                    let (mut out, open) = match oneread::held(http, c, &dexes, &owners, None).await {
                        Some(h) => (h.found, h.open),
                        None => (vec![], (0..owners.len()).flat_map(|o| (0..dexes.len()).map(move |d| (d, o))).collect()),
                    };
                    let reads = join_all(open.into_iter().map(|(d, o)| {
                        let (d, owner, indexed) = (dexes[d], &owners[o], &indexed);
                        async move {
                            let ids = match indexed(o).await {
                                Some(list) => list.iter().filter(|(k, _)| k.eq_ignore_ascii_case(d.npm)).map(|(_, id)| *id).collect(),
                                None => owned_ids(http, c, d.npm, owner).await,
                            };
                            read_positions(http, d, owner, &ids).await
                        }
                    }))
                    .await;
                    out.extend(reads.into_iter().flatten());
                    out
                };
                let (mut held, st) = futures::join!(held, all_staked(http, c, &owners));
                held.extend(st);
                held
            };
            // Uniswap V4: the wallet only (BTB smart wallets cannot hold V4).
            let v4 = async {
                let Some(v) = V4S.iter().find(|v| v.chain == c).filter(|_| used_here) else { return Ok(vec![]) };
                // The manager's own storage first: how many the wallet holds, and the newest of them. None held settles
                // it without any index.
                let look = crate::v4owners::newest(http, c, v.posm, &wallet, None).await;
                let held = match &look {
                    Some(l) => Some(l.held),
                    None => v4_count(http, v, &wallet).await,
                };
                if held == Some(0) {
                    return Ok(vec![]);
                }
                let deeper = async |patience: u64| match &look {
                    Some(l) => crate::v4owners::deeper(http, c, v.posm, &wallet, l, None, Duration::from_secs(patience)).await,
                    None => None,
                };
                // Where some node answers a wallet's whole transfer history at once, that is asked before a long search.
                let by_logs = matches!(c, 4663 | 130);
                let mut known: Option<Vec<u128>> = look.as_ref().filter(|l| l.whole()).map(|l| l.ids.clone());
                // The most any source found, for when none finds them all.
                let mut some: Vec<u128> = look.as_ref().map(|l| l.ids.clone()).unwrap_or_default();
                if known.is_none() && let Some(n) = held {
                    match crate::v4owners::ids(http, c, &wallet).await {
                        Some(l) if l.len() as u128 >= n => known = Some(l),
                        Some(l) => {
                            some.extend(l);
                            some.sort_unstable();
                            some.dedup();
                        }
                        None => {}
                    }
                }
                if known.is_none() {
                    // The wallet is the first owner whenever it is read here.
                    let from_index: Option<Vec<u128>> = indexed(0).await.as_ref().map(|l| l.iter().filter(|(k, _)| k.eq_ignore_ascii_case(v.posm)).map(|(_, id)| *id).collect());
                    let whole = from_index.as_ref().zip(held).is_some_and(|(l, n)| l.len() as u128 >= n);
                    known = if !whole && !by_logs { deeper(6).await } else { None }.or(from_index);
                }
                if known.is_none() && KRYSTAL_CHAINS.contains(&c) {
                    known = kr.as_ref().map(|rows| rows.iter().filter(|r| r["chainId"].as_f64().map(|x| x as i64) == Some(c) && r["tokenAddress"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(v.posm))).filter_map(|r| r["tokenId"].as_str().and_then(|s| s.parse().ok())).collect());
                }
                // BNB Chain's public nodes never finish the full log scan: without Krystal ids, skip it.
                if known.is_none() && c == 56 {
                    if some.is_empty() {
                        return Err(());
                    }
                    known = Some(std::mem::take(&mut some));
                }
                let ps = match tokio::time::timeout(Duration::from_secs(25), v4_positions(http, v, &wallet, known)).await {
                    Ok(Ok(ps)) => ps,
                    _ => {
                        let ids = match if by_logs { deeper(8).await } else { None } {
                            Some(ids) => ids,
                            None => blockscout_v4(http, v, &wallet).await.or((!some.is_empty()).then_some(some)).ok_or(())?,
                        };
                        tokio::time::timeout(Duration::from_secs(12), v4_positions(http, v, &wallet, Some(ids))).await.map_err(|_| ())?.map_err(|_| ())?
                    }
                };
                if let Some(n) = held.filter(|n| *n > ps.len() as u128) {
                    crate::missed::note(c, &format!("{} of the {n} Uniswap V4 positions", n - ps.len() as u128));
                }
                Ok(ps)
            };
            let (a, b) = futures::join!(v3_and_staked, v4);
            found.extend(a);
            match b {
                Ok(ps) => found.extend(ps),
                Err(()) => missed.push(format!("{} Uniswap V4", chain_name(c))),
            }
            // One row per NFT (a position can come back enumerated and staked).
            let mut seen = HashSet::new();
            found.retain(|p| seen.insert(format!("{}:{}", p.npm, p.id)) && (p.liquidity > 0 || p.owed0 > 0.0 || p.owed1 > 0.0 || p.staked.is_some()));
            let (mut v4, mut rest): (Vec<Pos>, Vec<Pos>) = found.into_iter().partition(|p| p.protocol == "uniswap-v4");
            // Those one program read whole have their pool already.
            let (mut done, mut open): (Vec<Pos>, Vec<Pos>) = rest.into_iter().partition(|p| p.pool.is_some());
            if !open.is_empty() {
                enrich(http, c, &mut open).await;
                done.append(&mut open);
            }
            rest = done;
            rest.append(&mut v4);
            (c, rest, missed, used_here)
        }
    }))
    .await;

    // Token metadata and prices.
    let mut all: Vec<Pos> = Vec::new();
    let mut skipped: Vec<&str> = Vec::new();
    for (c, ps, missed, used_here) in per_chain {
        if !used_here {
            skipped.push(chain_name(c));
        }
        not_read.extend(missed);
        all.extend(ps);
    }
    let here: Vec<i64> = chains.iter().copied().filter(|c| *used.get(c).unwrap_or(&true)).collect();
    let (Rows { mut rows, mut value, fees, mut unpriced, rewards_usd }, metric) = futures::join!(self::rows(http, &wallet, &all, &jobs, kr.as_deref()), crate::metric::held(http, &wallet, &here));
    rows.extend(metric.rows);
    value += metric.value;
    unpriced += metric.unpriced;
    rows.sort_by(|x, y| y["valueUsd"].as_f64().unwrap_or(-1.0).total_cmp(&x["valueUsd"].as_f64().unwrap_or(-1.0)));
    let n = rows.len();
    not_read.extend(crate::missed::so_far().into_iter().map(|(c, what)| if c == 0 { what } else { format!("{} {what}", chain_name(c)) }));
    Ok(json!({
        "address": wallet,
        "ownersRead": std::iter::once(json!({ "address": wallet, "kind": "wallet" })).chain(smart.iter().map(|s| json!({ "address": s, "kind": "BTB smart wallet" }))).collect::<Vec<_>>(),
        "totals": { "positions": n, "inRange": rows.iter().filter(|r| r["inRange"] == true).count(), "outOfRange": idle(&rows).0, "outOfRangeUsd": idle(&rows).1, "valueUsd": if n > unpriced { json!((value * 100.0).round() / 100.0) } else { Value::Null }, "uncollectedFeesUsd": if n > unpriced { json!((fees * 100.0).round() / 100.0) } else { Value::Null }, "stakingRewardsUsd": (rewards_usd * 100.0).round() / 100.0, "unpriced": unpriced },
        "positions": rows,
        "notRead": not_read,
        "skippedChains": skipped,
        "sources": [format!("On-chain reads of {}. Chains where the wallet never sent anything and holds no position are skipped. Closed positions are not listed.", chains.iter().map(|c| chain_name(*c)).collect::<Vec<_>>().join(", ")), if kr.is_some() { "Krystal LP index (PnL, V4 ids)." } else { "Krystal LP index did not answer: no PnL." }],
    }))
}

#[cfg(test)]
mod tests {
    use super::price_json;
    use serde_json::json;

    // Ethereum Uniswap V4 #418343 and #335793 on 2026-12-24: both pools really stood at the edge of the range.
    #[test]
    fn a_pool_stopped_at_the_edge_shows_the_market_price() {
        let v = price_json(3.348938e-5, Some((3.348938e-5, 4.09323e-5)), Some(2.005e-5), "USDC per BTB".into());
        assert_eq!(v["current"], v["rangeLow"]);
        assert_eq!(v["market"], json!(2.005e-5));
        assert_eq!(v["offMarketPct"], json!(67.0));
        assert_eq!(v["marketInRange"], false);
        assert!(v["note"].as_str().unwrap().contains("above the market") && v["note"].as_str().unwrap().contains("out of range"));
        let v = price_json(0.000573055, Some((0.000468854, 0.000573055)), Some(0.00065), "WETH per USDC".into());
        assert_eq!(v["marketInRange"], false);
        assert!(v["note"].as_str().unwrap().contains("below the market"));
        // Measured from the market, not from the edge the pool is stopped at (that would say 0%).
        assert_eq!(v["toEnterPct"], -11.84);
    }

    #[test]
    fn a_pool_at_the_market_gets_no_note() {
        let v = price_json(1541.9, Some((1400.0, 1700.0)), Some(1545.0), "USDC per WETH".into());
        assert_eq!(v["market"], 1545.0);
        assert!(v["note"].is_null() && v["offMarketPct"].is_null() && v["marketInRange"].is_null());
        // No market price for a token: nothing is claimed. No pool price: null, never 0.
        assert!(price_json(2.0, None, None, "A per B".into())["market"].is_null());
        assert!(price_json(0.0, None, Some(2.0), "A per B".into())["current"].is_null());
    }

    #[test]
    fn the_move_to_each_end_of_the_range() {
        let v = price_json(100.0, Some((95.0, 110.0)), None, "A per B".into());
        assert_eq!((&v["toLowPct"], &v["toHighPct"]), (&json!(-5.0), &json!(10.0)));
        assert!(v["toEnterPct"].is_null());
        // Above the range the price has to fall, below it has to rise.
        assert_eq!(price_json(0.0002039, Some((0.0001617, 0.0002015)), None, "WETH per VIRTUAL".into())["toEnterPct"], -1.18);
        assert_eq!(price_json(100.0, Some((120.0, 130.0)), None, "A per B".into())["toEnterPct"], 20.0);
        assert!(price_json(100.0, None, None, "A per B".into())["toLowPct"].is_null());
    }

    #[test]
    fn sub_wraps() {
        let a = [0u8; 32];
        let mut b = [0u8; 32];
        b[31] = 1;
        assert!(super::sub256(&a, &b) > 1e76);
    }
}

#[cfg(test)]
mod whole_wallet {
    /// The whole tool for WALLETS (address:chain, comma between), one line for each position. Run it once more with
    /// ONE_CALL=off to compare: cargo test whole_wallet_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn whole_wallet_live() {
        let http = &reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(http).await;
        for w in std::env::var("WALLETS").unwrap_or_default().split(',').filter(|w| !w.is_empty()) {
            let (address, chain) = w.split_once(':').unwrap();
            let t = std::time::Instant::now();
            let v = crate::missed::collect(super::read_wallet(serde_json::json!({ "address": address, "chain": chain }).as_object().unwrap(), http)).await.map_err(|e| e.0).unwrap();
            println!("# {w}: {} positions in {} ms, not read {}", v["totals"]["positions"], t.elapsed().as_millis(), v["notRead"]);
            for p in v["positions"].as_array().unwrap() {
                println!("{w} {} {} {} {} {} {} staked {}", p["positionManager"], p["tokenId"], p["pair"], p["feePct"], p["price"]["rangeLow"], p["price"]["rangeHigh"], p["staked"]["contract"]);
            }
        }
    }
}

#[cfg(test)]
mod v4_debug {
    #[tokio::test]
    #[ignore]
    async fn robinhood_v4_scan() {
        let http = reqwest::Client::new();
        crate::rpcpool::rank(&http).await;
        let v = super::V4S.iter().find(|v| v.chain == 4663).unwrap();
        let owner = "0x742a479378f683ed3e52cea5769a2bf7bcfe9de5";
        for _ in 0..4 {
            let t = std::time::Instant::now();
            let r = super::v4_log_ids(&http, v, owner).await;
            println!("logs {:?} in {:?}", r.as_ref().map(|x| x.len()), t.elapsed());
            let Ok(ids) = r else { continue };
            let t = std::time::Instant::now();
            let ps = super::v4_positions(&http, v, owner, Some(ids)).await.unwrap();
            println!("read {} in {:?}", ps.len(), t.elapsed());
            let t = std::time::Instant::now();
            let toks: Vec<String> = ps.iter().flat_map(|p| [p.token0.clone(), p.token1.clone()]).collect();
            println!("{} tokens in {:?}", super::token_meta(&http, 4663, &toks).await.len(), t.elapsed());
            let t = std::time::Instant::now();
            println!("{} rows in {:?}", super::rows(&http, owner, &ps, &[], None).await.rows.len(), t.elapsed());
        }
        let r: Result<(), String> = Ok(());
        if let Err(e) = r { println!("error: {e}"); }
    }
}

#[cfg(test)]
mod quickswap_tests {
    use super::*;

    fn dex(protocol: &str) -> &'static Dex {
        DEXES.iter().find(|d| d.chain == 137 && d.protocol == protocol).unwrap()
    }

    /// Two real positions on Polygon, read 2026-12-31.
    #[test]
    fn reads_both_kinds_of_position() {
        let v3 = decode_position(dex("quickswap-v3"), ZERO, 187500, &unhex(include_str!("positions/quickswap_v3_187500.hex"))).unwrap();
        assert_eq!((v3.liquidity, v3.fee_or_spacing), (390183908163830, 0));
        assert!(v3.tick_lower < v3.tick_upper);
        let b = unhex(include_str!("positions/quickswap_v4_912.hex"));
        let v4 = decode_position(dex("quickswap-v4"), ZERO, 912, &b).unwrap();
        assert_eq!((v4.liquidity, v4.fee_or_spacing), (624399735386056611, 0));
        assert!(v4.tick_lower < v4.tick_upper);
        // A pool of another deployer never passes for the pair's own one.
        let mut other = b.clone();
        other[4 * 32 + 12] = 1;
        assert_ne!(decode_position(dex("quickswap-v4"), ZERO, 912, &other).unwrap().fee_or_spacing, 0);
        assert!(decode_position(dex("quickswap-v4"), ZERO, 912, &b[..11 * 32]).is_none());
        assert_eq!((outside(Layout::AlgebraV1), outside(Layout::AlgebraPlus)), ((2, 3), (4, 5)));
    }
}
