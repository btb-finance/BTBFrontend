//! On-chain Safe (Gnosis Safe) security audit and ERC-20 token approval scanner.
//! Built for autonomous agents and users to detect Safe module backdoors, compromised signers,
//! and stale/unlimited token allowances across Ethereum, Base, Arbitrum, Optimism, Polygon, Gnosis, BNB, and more.

use crate::lite::token_chain_id;
use crate::rpcpool;
use crate::tools::{bad, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::time::Duration;

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "safe_audit",
            "title": "Audit a Safe (Gnosis Safe) smart account",
            "description": "Inspect a Safe multisig on Ethereum, Base, Arbitrum, Optimism, Polygon, Gnosis, BNB, or other EVM chains: lists owners, threshold, nonce, enabled modules (detects unauthorized module backdoors with ready-to-sign disableModule calldata), fallback handler, and guard.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string", "description": "Chain name or ID (e.g. ethereum, base, polygon, gnosis, arbitrum, 100)." },
                    "address": { "type": "string", "description": "Safe contract 0x address." }
                },
                "required": ["chain", "address"]
            },
            "annotations": read
        }),
        json!({
            "name": "wallet_approvals",
            "title": "Scan ERC-20 token approvals & revoke calldata",
            "description": "Scan active and unlimited ERC-20 allowances for a wallet across Ethereum, Base, Polygon, Gnosis, Arbitrum, Optimism, and BNB (use chain=\"all\" or omit chain to scan every chain at once). Checks the chain's token list against known spenders, and also the approvals kept inside Permit2 (marked grantedThrough: \"Permit2\", with their expiry), adds what Approval event logs show where they can be read, calculates dollars exposed per approval, grades risk (high/medium/low), and returns ready-to-sign revoke calldata.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string", "description": "Chain name or ID (e.g. ethereum, base, polygon, gnosis, arbitrum, bnb) or \"all\" to scan all supported chains at once." },
                    "wallet": { "type": "string", "description": "Wallet 0x address to audit." },
                    "token": { "type": "string", "description": "Optional custom ERC-20 token 0x address to include." },
                    "spender": { "type": "string", "description": "Optional custom spender 0x address to include." }
                },
                "required": ["wallet"]
            },
            "annotations": read
        }),
    ]
}

fn is_addr(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}

fn pad_addr(addr: &str) -> String {
    format!("{:0>64}", addr.trim_start_matches("0x").to_lowercase())
}

fn pad_u256(n: u64) -> String {
    format!("{n:064x}")
}

fn decode_u64(hex: &str) -> Option<u64> {
    let h = hex.trim_start_matches("0x");
    if h.len() < 64 {
        return None;
    }
    u64::from_str_radix(&h[h.len() - 16..], 16).ok()
}

fn decode_addr_from_word(word: &str) -> Option<String> {
    let h = word.trim_start_matches("0x");
    if h.len() < 64 {
        return None;
    }
    let a = &h[24..64];
    if a.chars().all(|c| c == '0') {
        return None;
    }
    Some(format!("0x{a}"))
}

fn decode_addr_array(hex: &str) -> Vec<String> {
    let h = hex.trim_start_matches("0x");
    if h.len() < 128 {
        return Vec::new();
    }
    // First word is offset (bytes), usually 0x20 (32) -> 64 hex chars
    let offset = usize::from_str_radix(&h[48..64], 16).unwrap_or(32) * 2;
    if h.len() < offset + 64 {
        return Vec::new();
    }
    let len = usize::from_str_radix(&h[offset + 48..offset + 64], 16).unwrap_or(0).min(64);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let start = offset + 64 + i * 64;
        if h.len() < start + 64 {
            break;
        }
        if let Some(a) = decode_addr_from_word(&h[start..start + 64]) {
            out.push(a);
        }
    }
    out
}

fn decode_string(hex: &str) -> Option<String> {
    let h = hex.trim_start_matches("0x");
    if h.len() < 128 {
        return None;
    }
    let offset = usize::from_str_radix(&h[48..64], 16).ok()? * 2;
    if h.len() < offset + 64 {
        return None;
    }
    let len = usize::from_str_radix(&h[offset + 48..offset + 64], 16).ok()?.min(64);
    let data_start = offset + 64;
    if h.len() < data_start + len * 2 {
        return None;
    }
    let bytes: Vec<u8> = (0..len)
        .filter_map(|i| u8::from_str_radix(&h[data_start + i * 2..data_start + i * 2 + 2], 16).ok())
        .collect();
    String::from_utf8(bytes).ok()
}

/// `safe_audit`: inspects a Safe smart account on any supported EVM chain for owners, threshold,
/// enabled modules (backdoors), fallback handler, guard, and nonce.
pub async fn safe_audit(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let chain_raw = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required (e.g. ethereum, base, polygon, gnosis, arbitrum)"))?;
    let chain_id = token_chain_id(&chain_raw).ok_or_else(|| bad(format!("Unsupported chain: {chain_raw}")))?;
    let address = opt_str(a, "address")?
        .or(opt_str(a, "safe")?)
        .or(opt_str(a, "wallet")?)
        .ok_or_else(|| bad("address (Safe 0x...) is required"))?;
    if !is_addr(&address) {
        return Err(bad("address must be a valid 0x EVM address"));
    }

    // getModulesPaginated(SENTINEL=0x1, pageSize=20)
    let modules_data = format!("0xcc2f8452{}{}", pad_u256(1), pad_u256(20));
    let batch = json!([
        { "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": &address, "data": "0xa0e67e2b" }, "latest"] }, // getOwners()
        { "jsonrpc": "2.0", "id": 2, "method": "eth_call", "params": [{ "to": &address, "data": "0xe75235b8" }, "latest"] }, // getThreshold()
        { "jsonrpc": "2.0", "id": 3, "method": "eth_call", "params": [{ "to": &address, "data": "0xaffed0e0" }, "latest"] }, // nonce()
        { "jsonrpc": "2.0", "id": 4, "method": "eth_call", "params": [{ "to": &address, "data": "0xffa1ad74" }, "latest"] }, // VERSION()
        { "jsonrpc": "2.0", "id": 5, "method": "eth_call", "params": [{ "to": &address, "data": modules_data }, "latest"] }, // getModulesPaginated(1, 20)
        { "jsonrpc": "2.0", "id": 6, "method": "eth_getStorageAt", "params": [&address, "0x6c9a6c4a39284e37ed1cf53d337577d14212a4870fb976a4366c693b939918d5", "latest"] }, // fallbackHandler
        { "jsonrpc": "2.0", "id": 7, "method": "eth_getStorageAt", "params": [&address, "0x4a204f620c8c5ccd23fd5fab19f8f4d81e3d680072f5053e447c365f8b981a09", "latest"] }, // guard
    ]);

    let resp = rpcpool::post(http, chain_id, &batch, Duration::from_secs(12))
        .await
        .map_err(|e| ToolError(format!("RPC error on chain {chain_id}: {e}")))?;

    let mut by_id = std::collections::HashMap::new();
    if let Some(arr) = resp.as_array() {
        for item in arr {
            if let (Some(id), Some(res)) = (item["id"].as_u64(), item["result"].as_str()) {
                by_id.insert(id, res.to_string());
            }
        }
    }

    let owners = by_id.get(&1).map(|h| decode_addr_array(h)).unwrap_or_default();
    if owners.is_empty() {
        return Err(ToolError(format!("{address} on chain {chain_id} did not respond as a Safe contract (no owners returned).")));
    }
    let threshold = by_id.get(&2).and_then(|h| decode_u64(h)).unwrap_or(0);
    let nonce = by_id.get(&3).and_then(|h| decode_u64(h)).unwrap_or(0);
    let version = by_id.get(&4).and_then(|h| decode_string(h)).unwrap_or_else(|| "unknown".into());
    let modules = by_id.get(&5).map(|h| decode_addr_array(h)).unwrap_or_default();
    let fallback_handler = by_id.get(&6).and_then(|h| decode_addr_from_word(h));
    let guard = by_id.get(&7).and_then(|h| decode_addr_from_word(h));

    let mut findings: Vec<Value> = Vec::new();
    for (idx, m) in modules.iter().enumerate() {
        let prev = if idx == 0 {
            "0x0000000000000000000000000000000000000001".to_string()
        } else {
            modules[idx - 1].clone()
        };
        // disableModule(address prevModule, address module) selector = 0xe009cfde
        let disable_calldata = format!("0xe009cfde{}{}", pad_addr(&prev), pad_addr(m));
        findings.push(json!({
            "severity": "high",
            "kind": "enabled_module",
            "module": m,
            "summary": "Safe has an enabled module that can execute transactions bypassing owner threshold signatures. Verify it is intentional or disable it immediately.",
            "prevModule": prev,
            "disableModuleCalldata": disable_calldata,
        }));
    }
    if threshold == 1 && owners.len() > 1 {
        findings.push(json!({
            "severity": "medium",
            "kind": "single_signer_threshold",
            "summary": format!("Threshold is 1 of {} owners: any single compromised owner key can drain the Safe.", owners.len()),
        }));
    }
    if let Some(ref g) = guard {
        findings.push(json!({
            "severity": "info",
            "kind": "guard_set",
            "guard": g,
            "summary": "A transaction guard is installed on this Safe.",
        }));
    }

    let risk = if !modules.is_empty() {
        "high"
    } else if threshold == 1 && owners.len() > 1 {
        "medium"
    } else {
        "low"
    };

    Ok(json!({
        "chainId": chain_id,
        "safe": address.to_lowercase(),
        "version": version,
        "nonce": nonce,
        "threshold": threshold,
        "ownerCount": owners.len(),
        "owners": owners,
        "enabledModules": modules,
        "fallbackHandler": fallback_handler,
        "guard": guard,
        "risk": risk,
        "findings": findings,
    }))
}

fn default_tokens(chain_id: i64) -> &'static [(&'static str, &'static str, u8)] {
    match chain_id {
        1 => &[
            ("USDC", "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", 6),
            ("USDT", "0xdAC17F958D2ee523a2206206994597C13D831ec7", 6),
            ("WETH", "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", 18),
            ("DAI", "0x6B175474E89094C44Da98b954EedeAC495271d0F", 18),
            ("WBTC", "0x2260FAC5E5542a773Aa44fBCfeDf7C193bc2C599", 8),
        ],
        8453 => &[
            ("USDC", "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", 6),
            ("WETH", "0x4200000000000000000000000000000000000006", 18),
            ("cbBTC", "0xcbB7C0000aB88B473b1f5aFd9ef808440eed33Bf", 8),
            ("AERO", "0x940181a94A35A4569E4529A3CDfB74e38FD98631", 18),
        ],
        137 => &[
            ("USDC", "0x3c499c542cEF5E3811e1192ce70d8cC03d5c3359", 6),
            ("USDC.e", "0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174", 6),
            ("USDT", "0xc2132D05D31c914a87C6611C10748AEb04B58e8F", 6),
            ("WETH", "0x7ceB23fD6bC0adD59E62ac25578270cFf1b9f619", 18),
            ("WPOL", "0x0d500B1d8E8eF31E21C99d1Db9A6444d3ADf1270", 18),
        ],
        42161 => &[
            ("USDC", "0xaf88d065e77c8cC2239327C5EDb3A432268e5831", 6),
            ("USDT", "0xFd086bC7CD5C481DCC9C85ebE478A1C0b69FCbb9", 6),
            ("WETH", "0x82aF49447D8a07e3bd95BD0d56f35241523fBab1", 18),
            ("WBTC", "0x2f2a2543B76A4166549F7aaB2e75Bef0aefC5B0f", 8),
        ],
        10 => &[
            ("USDC", "0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85", 6),
            ("USDT", "0x94b008aA00579c1307B0EF2c499aD98a8ce58e58", 6),
            ("WETH", "0x4200000000000000000000000000000000000006", 18),
        ],
        100 => &[
            ("WXDAI", "0xe91D153E0b41518A2Ce8Dd3D7944Fa863463a97d", 18),
            ("sDAI", "0xaf204776c7245bF4147c2612BF6e5972Ee483701", 18),
            ("USDC.e", "0x2a22f9c3b484c3629090FeED35F17Ff8F88f76F0", 6),
            ("USDC", "0xDDAfbb505ad214D7b80b1f830fcCc89B60fb7A83", 6),
            ("WETH", "0x6A023CCd1ff6F2045C3309768eAd9E68F978f6e1", 18),
        ],
        56 => &[
            ("USDT", "0x55d398326f99059fF775485246999027B3197955", 18),
            ("USDC", "0x8AC76a51cc950d9822D68b83fE1Ad97B32Cd580d", 18),
            ("WBNB", "0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c", 18),
        ],
        _ => &[],
    }
}

const PERMIT2: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
/// PancakeSwap runs its own copy of Permit2 (developer.pancakeswap.finance).
const PANCAKE_PERMIT2: &str = "0x31c2F6fcFf4F8759b3Bd5Bf0e1084A055615c768";

/// The Permit2 contracts of a chain that `default_spenders` lists: approvals to apps are kept inside them.
pub(crate) fn permit2s(chain_id: i64) -> &'static [&'static str] {
    if matches!(chain_id, 1 | 42161 | 8453 | 56) { &[PERMIT2, PANCAKE_PERMIT2] } else { &[PERMIT2] }
}

/// Uniswap's Universal Routers (2.0 and later) and, marked true, its V4 position manager. These get their approvals
/// inside Permit2. From Uniswap/universal-router deploy-addresses and docs.uniswap.org.
fn uniswap_v4_spenders(chain_id: i64) -> &'static [(bool, &'static str)] {
    match chain_id {
        1 => &[(false, "0x66a9893cC07D91D95644AEDD05D03f95e1dBA8Af"), (false, "0x4C82D1fBFe28C977cBB58D8C7FF8FCF9F70a2cCA"), (false, "0x23617e59A5925b2A4Bf75d73ff6711cD0b29De85"), (true, "0xbD216513d74C8cf14cf4747E6AaA6420FF64ee9e")],
        8453 => &[(false, "0xFdf682F51FE81Aa4898F0AE2163d8A55c127fbC7"), (false, "0xd6145b2D3F379919E8CdEda7B97e37c4b2Ca9c40"), (true, "0x7C5f5A4bBd8fD63184577525326123B519429bDc")],
        42161 => &[(false, "0xA51afAFe0263b40EdaEf0Df8781eA9aa03E381a3"), (false, "0x8B844f885672f333Bc0042cB669255f93a4C1E6b"), (false, "0x2d01411773c8C24805306E89A41F7855C3c4Fe65"), (true, "0xd88F38F930b7952f2DB2432Cb002E7abbF3dD869")],
        10 => &[(false, "0x851116D9223fabED8E56C0E6b8Ad0c31d98B3507"), (false, "0x8B844f885672f333Bc0042cB669255f93a4C1E6b"), (false, "0xC09255D86DB563cBc11C2fCf4a0C512e160111B4"), (true, "0x3C3Ea4B57a46241e54610e5f022E5c45859A1017")],
        137 => &[(false, "0x1095692A6237d83C6a72F3F5eFEdb9A670C49223"), (false, "0x8B844f885672f333Bc0042cB669255f93a4C1E6b"), (false, "0xDc264714F68d84CF29BC605589405E78bDBE7C9f"), (true, "0x1Ec2eBf4F37E7363FDfe3551602425af0B3ceef9")],
        56 => &[(false, "0x1906c1d672b88cD1B9aC7593301cA990F94Eae07"), (false, "0x8B844f885672f333Bc0042cB669255f93a4C1E6b"), (false, "0xDc264714F68d84CF29BC605589405E78bDBE7C9f"), (true, "0x7A4a5c919aE2541AeD11041A1AEeE68f1287f95b")],
        _ => &[],
    }
}

/// Names of the apps BTB knows on a chain, by address in small letters.
pub(crate) fn spender_names(chain_id: i64) -> std::collections::HashMap<String, String> {
    default_spenders(chain_id).iter().map(|(n, a)| (a.to_lowercase(), (*n).to_string())).collect()
}

fn default_spenders(chain_id: i64) -> Vec<(&'static str, &'static str)> {
    let mut out = vec![
        ("Permit2", "0x000000000022D473030F116dDEE9F6B43aC78BA3"),
        ("1inch v6", "0x111111125421cA6dc452d289314280a0f8842A65"),
        ("KyberSwap MetaRouter", "0x6131B5fae19EA4f9D964eAc0408E4408b66337b5"),
        // Below: each address from the project's own published list, checked 2026-12-25 to have code on the chain.
        ("1inch v5", "0x1111111254EEB25477B68fb85Ed929f73A960582"),
        ("LI.FI", "0x1231DEB6f5749EF6cE6943a275A1D3E7486F4EaE"),
        ("0x AllowanceHolder", "0x0000000000001fF3684f28c67538d4D072C22734"),
    ];
    if chain_id != 100 {
        out.push(("CoW VaultRelayer", "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110"));
        if chain_id != 10 {
            out.push(("0x Exchange Proxy", "0xDef1C0ded9bec7F1a1670819833240f027b25EfF"));
        }
    }
    if matches!(chain_id, 1 | 42161 | 10 | 137) {
        out.push(("Uniswap V3 Router", "0xE592427A0AEce92De3Edee1F18E0157C05861564"));
        out.push(("Uniswap V3 Router 2", "0x68b3465833fb72A70ecDF485E0e4C7bD8665Fc45"));
    }
    if matches!(chain_id, 1 | 42161 | 8453 | 56) {
        out.push(("PancakeSwap Permit2", PANCAKE_PERMIT2));
    }
    out.extend(uniswap_v4_spenders(chain_id).iter().map(|(manager, a)| (if *manager { "Uniswap V4 Position Manager" } else { "Uniswap Universal Router" }, *a)));
    match chain_id {
        1 => {
            out.push(("Uniswap V2 Router", "0x7a250d5630B4cF539739dF2C5dAcb4c659F2488D"));
            out.push(("Uniswap Universal Router", "0x3fC91A3afd70395Cd496C647d5a6CC9D4B2b7FAD"));
            out.push(("Aave V3 Pool", "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2"));
        }
        8453 => {
            out.push(("Uniswap V3 Router 2", "0x2626664c2603336E57B271c5C0b26F421741e481"));
            out.push(("Uniswap Universal Router", "0x6fF5693b99212Da76ad316178A184AB56D299b43"));
            out.push(("Aave V3 Pool", "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5"));
        }
        137 => {
            out.push(("Uniswap Universal Router", "0xec7BE89e9d109e7e3Fec59c222CF297125FEFda2"));
            out.push(("Aave V3 Pool", "0x794a61358D6845594F94dc1DB02A252b5b4814aD"));
        }
        42161 | 10 => {
            out.push(("Aave V3 Pool", "0x794a61358D6845594F94dc1DB02A252b5b4814aD"));
        }
        100 => {
            out.push(("Aave V3 Pool (Gnosis)", "0xb50201558B00496A145fE76f7424749556E326D8"));
            out.push(("CoW VaultRelayer", "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110"));
        }
        56 => {
            out.push(("Uniswap V3 Router 2", "0xB971eF87ede563556b2ED4b1C0b0019111Dd85d2"));
            out.push(("PancakeSwap V2 Router", "0x10ED43C718714eb63d5aA57B78B54704E256024E"));
            out.push(("PancakeSwap V3 Router", "0x1b81D678ffb9C0263b24A97847620C99d213eB14"));
            out.push(("PancakeSwap Universal Router", "0xd9C500DfF816a1Da21A48A732d3498Bf09dc9AEB"));
            out.push(("PancakeSwap SmartRouter", "0x13f4EA83D0bd40E75C8222255bc855a974568Dd4"));
            out.push(("Aave V3 Pool", "0x6807dc923806fE8Fd134338EABCA509979a7e0cB"));
        }
        _ => {}
    }
    out
}

const APPROVAL_CHAINS: &[(i64, &str)] = &[
    (1, "Ethereum"),
    (8453, "Base"),
    (42161, "Arbitrum"),
    (10, "Optimism"),
    (137, "Polygon"),
    (100, "Gnosis"),
    (56, "BNB Chain"),
];

fn chain_label(chain_id: i64) -> &'static str {
    APPROVAL_CHAINS.iter().find(|(id, _)| *id == chain_id).map(|(_, n)| *n).unwrap_or("EVM")
}

/// Blockscout REST API base for chains with public Blockscout instances.
/// BNB, Polygon, Gnosis and Base also keep the known token/spender check.
fn blockscout_api(chain_id: i64) -> Option<&'static str> {
    match chain_id {
        1 => Some("https://eth.blockscout.com/api"),
        42161 => Some("https://arbitrum.blockscout.com/api"),
        10 => Some("https://optimism.blockscout.com/api"),
        _ => None,
    }
}

/// ERC-20 Approval(address indexed owner, address indexed spender, uint256 value) topic0.
const APPROVAL_TOPIC0: &str = "0x8c5be1e5ebec7d5bd14f71427d1e84f3dd0314c0f7b2291e5b200ac8c7c3b925";

/// Discover (token, spender, last_timestamp) pairs from Blockscout Approval event logs. None: not searched, because
/// the chain has no public Blockscout or it did not answer.
async fn blockscout_approval_pairs(http: &reqwest::Client, chain_id: i64, wallet: &str) -> Option<Vec<(String, String, Option<i64>)>> {
    let base = blockscout_api(chain_id)?;
    let topic1 = format!("0x{}", pad_addr(wallet));
    let url = format!("{base}?module=logs&action=getLogs&topic0={APPROVAL_TOPIC0}&topic1={topic1}&fromBlock=0&toBlock=latest");
    let resp = http.get(&url).timeout(Duration::from_secs(6)).header("accept", "application/json").send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v = resp.json::<Value>().await.ok()?;
    let mut seen: std::collections::HashMap<(String, String), Option<i64>> = std::collections::HashMap::new();
    for log in v["result"].as_array()?.iter().take(250) {
        let Some(tok) = log["address"].as_str().filter(|a| is_addr(a)) else { continue };
        let Some(topics) = log["topics"].as_array() else { continue };
        let Some(sp) = topics.get(2).and_then(|t| t.as_str()).and_then(decode_addr_from_word) else { continue };
        let ts = log["timeStamp"].as_str().and_then(|s| {
            if let Some(h) = s.strip_prefix("0x") {
                i64::from_str_radix(h, 16).ok()
            } else {
                s.parse::<i64>().ok()
            }
        });
        let key = (tok.to_lowercase(), sp.to_lowercase());
        let entry = seen.entry(key).or_insert(ts);
        if let (Some(new_t), Some(old_t)) = (ts, *entry) {
            if new_t > old_t {
                *entry = Some(new_t);
            }
        }
    }
    Some(seen.into_iter().map(|((t, s), ts)| (t, s, ts)).collect())
}

// ---- many tokens and spenders in one program ----

/// One approval kept inside a Permit2 contract.
#[derive(Clone, Debug, PartialEq)]
struct Inner {
    permit2: &'static str,
    token: String,
    spender: String,
    amount: ruint::aliases::U256,
    expires: i64,
}

#[derive(Default, Debug)]
struct Grid {
    /// (token, spender) and the allowance, only those above zero.
    given: Vec<(String, String, ruint::aliases::U256)>,
    inner: Vec<Inner>,
    /// Of the tokens with an approval.
    balances: std::collections::HashMap<String, f64>,
    /// Tokens this did not settle, to be asked the usual way.
    open: Vec<String>,
}

/// Tokens read against every spender whether held or not; of the rest of a chain's list only what the wallet holds.
const ALWAYS: usize = 1_000;

/// For each token: the balance, its allowance for each spender, and what each Permit2 keeps for each spender.
/// `held`: tokens the wallet does not hold are passed over. Answer: how many tokens were done, then three words for
/// each finding: what it is (1 allowance, 2 inside Permit2, 3 balance, 4 no answer), which Permit2, token and spender;
/// the amount; the expiry.
fn approvals_code(wallet: &str, permit2: &[&str], spenders: usize, tokens: usize, held: bool) -> Vec<u8> {
    use crate::positions::oneread::{ask_at, ld};
    const T: usize = 0x00;
    const S: usize = 0x20;
    const P: usize = 0x40;
    const TOKEN: usize = 0x60;
    const HELD: usize = 0x80;
    const SEEN: usize = 0xa0;
    const A: usize = 0x300;
    const LIST: usize = 0x400;
    // Enough for one more token whose reads are all dear.
    const KEEP: u64 = 4_000_000;
    let out = LIST + (20 * (spenders + tokens)).div_ceil(32) * 32 + 32;
    let ask = |to: &str, sig: &str, args: &[&str], out: usize, words: usize| ask_at(0x200, 150_000, to, sig, args, &out.to_string(), words, words);
    let put = |kind: usize, which: usize, amount: usize, expiry: &str| {
        format!("{} {} 32 SHL OR {} OR {} MSTORE {} {} 32 ADD MSTORE {expiry} {} 64 ADD MSTORE {} 96 ADD {P} MSTORE", ld(S), ld(T), format_args!("{kind} 248 SHL {which} 240 SHL OR"), ld(P), ld(amount), ld(P), ld(P), ld(P))
    };
    let spender = format!("{} 20 MUL {LIST} ADD MLOAD 96 SHR", ld(S));
    let inner: String = permit2
        .iter()
        .enumerate()
        .map(|(k, p)| {
            format!(
                "0 {S} MSTORE
                in{k}: {} {A} MLOAD ISZERO ISZERO AND ISZERO @none{k} JUMPI 1 {SEEN} MSTORE {}
                none{k}: {} 1 ADD {S} MSTORE {spenders} {} LT @in{k} JUMPI ",
                ask(p, "allowance(address,address,address)", &[wallet, &ld(TOKEN), &spender], A, 3),
                put(2, k, A, &ld(A + 32)),
                ld(S),
                ld(S)
            )
        })
        .collect();
    crate::onecall::asm(&format!(
        "{} @END {LIST} CODECOPY {} {P} MSTORE
        token: {KEEP} GAS LT @fin JUMPI
          {} 20 MUL {} ADD MLOAD 96 SHR {TOKEN} MSTORE 0 {S} MSTORE 0 {SEEN} MSTORE
          {} @known JUMPI {} @next JUMP
          known: {} ISZERO @next JUMPI
          one: {} ISZERO @silent JUMPI {A} MLOAD ISZERO @zero JUMPI 1 {SEEN} MSTORE {}
          zero: {} 1 ADD {S} MSTORE {spenders} {} LT @one JUMPI @inner JUMP
          silent: 0 {A} MSTORE {}
          inner: {inner}
          {} ISZERO @next JUMPI 0 {S} MSTORE {}
        next: {} 1 ADD {T} MSTORE {tokens} {} LT @token JUMPI
        fin: {} {out} MSTORE {out} {} SUB {out} RETURN",
        20 * (spenders + tokens),
        out + 32,
        ld(T),
        LIST + 20 * spenders,
        ask(&ld(TOKEN), "balanceOf(address)", &[wallet], HELD, 1),
        put(4, 0, SEEN, "0"),
        if held { ld(HELD) } else { "1".into() },
        ask(&ld(TOKEN), "allowance(address,address)", &[wallet, &spender], A, 1),
        put(1, 0, A, "0"),
        ld(S),
        ld(S),
        put(4, 0, A, "0"),
        ld(SEEN),
        put(3, 0, HELD, "0"),
        ld(T),
        ld(T),
        ld(T),
        ld(P),
    ))
}

/// Every approval of these tokens to these spenders. `held`: as in `approvals_code`. None when no node ran it.
async fn grid(http: &reqwest::Client, chain_id: i64, wallet: &str, tokens: &[String], spenders: &[String], held: bool, block: Option<u64>) -> Option<Grid> {
    use crate::onecall::{on, run, Fail, AT};
    use futures::StreamExt;
    use ruint::aliases::U256;
    if tokens.is_empty() || spenders.is_empty() || !on(chain_id) {
        return None;
    }
    let permit2 = permit2s(chain_id);
    let wallet = &wallet.to_lowercase();
    let part = async |list: &[String]| -> Grid {
        let (mut g, mut at, mut size) = (Grid::default(), 0, list.len());
        for _ in 0..8 {
            if at == list.len() {
                break;
            }
            let now = &list[at..(at + size).min(list.len())];
            let mut code = approvals_code(wallet, permit2, spenders.len(), now.len(), held);
            spenders.iter().chain(now).for_each(|a| code.extend(crate::launchpads::unhex(a)));
            let b = match run(http, chain_id, AT, &code, Value::Null, block, Duration::from_secs(8)).await {
                Ok(b) if b.len() >= 32 && (b.len() - 32).is_multiple_of(96) => b,
                Err(Fail::TooMuch) if size > 20 => {
                    size = size.div_ceil(4);
                    continue;
                }
                _ => break,
            };
            let done = U256::from_be_slice(&b[..32]).to::<usize>();
            if done == 0 || done > now.len() {
                break;
            }
            for row in b[32..].chunks(96) {
                let n = |i: usize| u32::from_be_bytes(row[i..i + 4].try_into().unwrap()) as usize;
                let (Some(token), Some(spender)) = (now.get(n(24)), spenders.get(n(28))) else { continue };
                let amount = U256::from_be_slice(&row[32..64]);
                match row[0] {
                    1 => g.given.push((token.clone(), spender.clone(), amount)),
                    2 => g.inner.push(Inner { permit2: permit2[row[1] as usize], token: token.clone(), spender: spender.clone(), amount, expires: i64::try_from(U256::from_be_slice(&row[64..96])).unwrap_or(i64::MAX) }),
                    3 => _ = g.balances.insert(token.clone(), f64::from(amount)),
                    _ => g.open.push(token.clone()),
                }
            }
            at += done;
        }
        g.open.extend(list[at..].iter().cloned());
        g
    };
    let asks: Vec<futures::future::BoxFuture<'_, Grid>> = tokens.chunks(if held { 1_500 } else { 200 }).map(|l| Box::pin(part(l)) as _).collect();
    let mut all = Grid::default();
    for g in futures::stream::iter(asks).buffered(4).collect::<Vec<_>>().await {
        all.given.extend(g.given);
        all.inner.extend(g.inner);
        all.balances.extend(g.balances);
        all.open.extend(g.open);
    }
    if all.open.len() == tokens.len() {
        crate::onecall::fell_back();
        return None;
    }
    // A token that stopped answering half way is read again whole.
    let open: std::collections::HashSet<&String> = all.open.iter().collect();
    all.given.retain(|x| !open.contains(&x.0));
    Some(all)
}

/// What the Permit2 contracts keep, asked the usual way: for a few tokens, when `grid` gave nothing.
async fn inner_usual(http: &reqwest::Client, chain_id: i64, wallet: &str, tokens: &[String], spenders: &[String]) -> Vec<Inner> {
    let asked: Vec<(&'static str, &String, &String)> = permit2s(chain_id).iter().flat_map(|p| tokens.iter().flat_map(move |t| spenders.iter().map(move |s| (*p, t, s)))).collect();
    let calls: Vec<(String, Vec<u8>)> = asked.iter().map(|(p, t, s)| (p.to_string(), crate::launchpads::unhex(&format!("0x927da105{}{}{}", pad_addr(wallet), pad_addr(t), pad_addr(s))))).collect();
    let said = crate::positions::mc(http, chain_id, &calls).await;
    asked
        .into_iter()
        .zip(said)
        .filter_map(|((permit2, t, s), b)| {
            let b = b.filter(|b| b.len() >= 96)?;
            let amount = ruint::aliases::U256::from_be_slice(&b[..32]);
            (!amount.is_zero()).then(|| Inner { permit2, token: t.clone(), spender: s.clone(), amount, expires: i64::try_from(ruint::aliases::U256::from_be_slice(&b[32..64])).unwrap_or(i64::MAX) })
        })
        .collect()
}

fn hex_u256_to_f64(hex: &str) -> f64 {
    let clean = hex.trim_start_matches("0x");
    if clean.is_empty() {
        return 0.0;
    }
    let mut val = 0.0f64;
    for ch in clean.chars() {
        if let Some(d) = ch.to_digit(16) {
            val = val * 16.0 + d as f64;
        }
    }
    val
}

fn approx_token_price(chain_id: i64, tok_addr: &str, sym: &str, live: &std::collections::HashMap<(i64, String), f64>) -> f64 {
    if let Some(&p) = live.get(&(chain_id, tok_addr.to_lowercase())) {
        if p.is_finite() && p > 0.0 {
            return p;
        }
    }
    match sym.to_uppercase().as_str() {
        "USDC" | "USDT" | "DAI" | "USDC.E" | "WXDAI" | "SDAI" | "USDBC" | "USDG" | "PYUSD" => 1.0,
        "WETH" | "ETH" => 2500.0,
        "WBTC" | "CBBTC" => 90000.0,
        "WBNB" => 600.0,
        "WPOL" => 0.35,
        _ => 0.0,
    }
}

struct Scan {
    pairs: usize,
    tokens: usize,
    approvals: Vec<Value>,
    /// What the tokens allow every wallet, apart from the approvals.
    fixed: Vec<Value>,
    blockscout: bool,
}

async fn scan_chain_approvals(
    http: &reqwest::Client,
    chain_id: i64,
    wallet: &str,
    custom_token: Option<&str>,
    custom_spender: Option<&str>,
) -> Scan {
    let known_tokens = default_tokens(chain_id);
    let known_spenders = default_spenders(chain_id);

    let mut spender_names: std::collections::HashMap<String, String> = known_spenders
        .iter()
        .map(|(n, a)| (a.to_lowercase(), (*n).to_string()))
        .collect();
    if let Some(sp) = custom_spender.filter(|s| is_addr(s)) {
        spender_names.entry(sp.to_lowercase()).or_insert_with(|| "Custom spender".into());
    }

    let mut token_meta: std::collections::HashMap<String, (String, u8)> = known_tokens
        .iter()
        .map(|(s, a, d)| (a.to_lowercase(), ((*s).to_string(), *d)))
        .collect();
    // The chain's token list: names, decimals and prices, and more tokens to check. Without it the known ones are read.
    let list = crate::tokens::token_list(http, chain_id).await;
    for t in list.iter() {
        token_meta.entry(t.address.clone()).or_insert_with(|| (t.symbol.clone(), t.decimals.min(36) as u8));
    }

    // Pair set: (token_lc, spender_lc) -> last_approval_ts
    let mut pair_map: std::collections::HashMap<(String, String), Option<i64>> = std::collections::HashMap::new();
    for (_, tok_a, _) in known_tokens {
        for (_, sp_a) in &known_spenders {
            pair_map.insert((tok_a.to_lowercase(), sp_a.to_lowercase()), None);
        }
        if let Some(sp) = custom_spender.filter(|s| is_addr(s)) {
            pair_map.insert((tok_a.to_lowercase(), sp.to_lowercase()), None);
        }
    }
    if let Some(t) = custom_token.filter(|s| is_addr(s)) {
        for (_, sp_a) in &known_spenders {
            pair_map.insert((t.to_lowercase(), sp_a.to_lowercase()), None);
        }
        if let Some(sp) = custom_spender.filter(|s| is_addr(s)) {
            pair_map.insert((t.to_lowercase(), sp.to_lowercase()), None);
        }
    }

    // Merge Blockscout discovered Approval events (when available for this chain).
    let found = blockscout_approval_pairs(http, chain_id, wallet).await;
    let used_blockscout = found.is_some();
    let bs_pairs = found.unwrap_or_default();
    for (t, s, ts) in bs_pairs {
        pair_map.entry((t, s)).or_insert(ts);
    }

    // Known and listed tokens against all known spenders in a few programs, together with what Permit2 keeps.
    let spenders: Vec<String> = {
        let mut l: Vec<String> = known_spenders.iter().map(|(_, a)| a.to_lowercase()).chain(custom_spender.filter(|s| is_addr(s)).map(str::to_lowercase)).collect();
        let mut seen = std::collections::HashSet::new();
        l.retain(|a| seen.insert(a.clone()));
        l
    };
    let mut first: Vec<String> = known_tokens.iter().map(|(_, a, _)| a.to_lowercase()).chain(custom_token.filter(|s| is_addr(s)).map(str::to_lowercase)).collect();
    let few = first.len();
    first.extend(list.iter().filter(|t| t.price.is_some()).chain(list.iter().filter(|t| t.price.is_none())).map(|t| t.address.clone()));
    let mut seen = std::collections::HashSet::from(["0x0000000000000000000000000000000000000000".to_string()]);
    first.retain(|a| is_addr(a) && seen.insert(a.clone()));
    let few = few.min(first.len());
    let rest = first.split_off(first.len().min(ALWAYS));
    let (near, far) = futures::join!(grid(http, chain_id, wallet, &first, &spenders, false, None), grid(http, chain_id, wallet, &rest, &spenders, true, None));
    let mut tokens_checked = 0;
    let mut given: Vec<(String, String, Option<i64>, String)> = Vec::new();
    let mut balances: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    let mut inner: Vec<Inner> = Vec::new();
    let mut grid_pairs = 0usize;
    match near {
        Some(g) => {
            let open: std::collections::HashSet<&String> = g.open.iter().collect();
            tokens_checked += first.len() - open.len();
            grid_pairs += (first.len() - open.len()) * spenders.len();
            let mine: std::collections::HashSet<&String> = spenders.iter().collect();
            let settled: std::collections::HashSet<&String> = first.iter().filter(|t| !open.contains(t)).collect();
            // Answered already; when an approval was given is only known from the logs.
            let when: std::collections::HashMap<(String, String), Option<i64>> = pair_map.extract_if(|(t, s), _| settled.contains(t) && mine.contains(s)).collect();
            // A token that did not answer the program is asked the usual way, with every spender.
            for t in g.open.iter().take(20) {
                for s in &spenders {
                    pair_map.entry((t.clone(), s.clone())).or_insert(None);
                }
            }
            if open.len() > 20 {
                crate::missed::note(chain_id, "approvals of some tokens");
            }
            given.extend(g.given.into_iter().map(|(t, s, a)| { let ts = when.get(&(t.clone(), s.clone())).copied().flatten(); (t, s, ts, format!("0x{a:064x}")) }));
            balances.extend(g.balances);
            inner.extend(g.inner);
        }
        None => {
            inner = inner_usual(http, chain_id, wallet, &first[..few], &spenders).await;
            tokens_checked += few;
        }
    }
    if let Some(g) = far {
        // Tokens of a long list that answer nothing are dead ones; when whole parts are missing that is said.
        if g.open.len() > rest.len() / 10 {
            crate::missed::note(chain_id, "approvals of some tokens");
        }
        tokens_checked += rest.len() - g.open.len().min(rest.len());
        grid_pairs += (rest.len() - g.open.len().min(rest.len())) * spenders.len();
        given.extend(g.given.into_iter().map(|(t, s, a)| (t, s, None, format!("0x{a:064x}"))));
        balances.extend(g.balances);
        inner.extend(g.inner);
    } else if grid_pairs > 0 && !rest.is_empty() {
        crate::missed::note(chain_id, "approvals of some tokens");
    }

    let pairs: Vec<(String, String, Option<i64>)> = pair_map.into_iter().map(|((t, s), ts)| (t, s, ts)).collect();
    if pairs.is_empty() && given.is_empty() && inner.is_empty() {
        return Scan { pairs: grid_pairs, tokens: tokens_checked, approvals: Vec::new(), fixed: vec![], blockscout: used_blockscout };
    }

    // Unique tokens for balanceOf() queries (plus symbol/decimals for discovered unknown tokens).
    let mut unique_tokens: Vec<String> = pairs.iter().map(|(t, _, _)| t.clone()).collect();
    unique_tokens.sort();
    unique_tokens.dedup();

    let mut batch: Vec<Value> = Vec::new();
    let mut id = 1usize;
    let mut allowance_ids: Vec<(usize, usize)> = Vec::new();
    for (idx, (tok, sp, _)) in pairs.iter().enumerate() {
        let data = format!("0xdd62ed3e{}{}", pad_addr(wallet), pad_addr(sp));
        batch.push(json!({ "jsonrpc": "2.0", "id": id, "method": "eth_call", "params": [{ "to": tok, "data": data }, "latest"] }));
        allowance_ids.push((id, idx));
        id += 1;
    }
    let mut bal_ids: Vec<(usize, String)> = Vec::new();
    let mut sym_ids: Vec<(usize, String)> = Vec::new();
    let mut dec_ids: Vec<(usize, String)> = Vec::new();
    for tok in &unique_tokens {
        // balanceOf(address) = 0x70a08231
        let data = format!("0x70a08231{}", pad_addr(wallet));
        batch.push(json!({ "jsonrpc": "2.0", "id": id, "method": "eth_call", "params": [{ "to": tok, "data": data }, "latest"] }));
        bal_ids.push((id, tok.clone()));
        id += 1;
        if !token_meta.contains_key(tok) {
            // symbol() = 0x95d89b41, decimals() = 0x313ce567
            batch.push(json!({ "jsonrpc": "2.0", "id": id, "method": "eth_call", "params": [{ "to": tok, "data": "0x95d89b41" }, "latest"] }));
            sym_ids.push((id, tok.clone()));
            id += 1;
            batch.push(json!({ "jsonrpc": "2.0", "id": id, "method": "eth_call", "params": [{ "to": tok, "data": "0x313ce567" }, "latest"] }));
            dec_ids.push((id, tok.clone()));
            id += 1;
        }
    }

    let mut by_id = std::collections::HashMap::new();
    for chunk in batch.chunks(120) {
        let answer = rpcpool::post(http, chain_id, &Value::Array(chunk.to_vec()), Duration::from_secs(12)).await;
        match answer.as_ref().ok().and_then(Value::as_array) {
            Some(arr) => {
                for item in arr {
                    if let (Some(i), Some(res)) = (item["id"].as_u64(), item["result"].as_str()) {
                        by_id.insert(i as usize, res.to_string());
                    }
                }
            }
            None => crate::missed::note(chain_id, "token approvals"),
        }
    }

    for (req_id, tok) in sym_ids {
        if let Some(h) = by_id.get(&req_id).and_then(|x| decode_string(x)) {
            let e = token_meta.entry(tok).or_insert_with(|| ("TOKEN".into(), 18));
            e.0 = h;
        }
    }
    for (req_id, tok) in dec_ids {
        if let Some(d) = by_id.get(&req_id).and_then(|x| decode_u64(x)).filter(|d| *d <= 36) {
            let e = token_meta.entry(tok).or_insert_with(|| ("TOKEN".into(), 18));
            e.1 = d as u8;
        }
    }
    for (req_id, tok) in bal_ids {
        if let Some(hex) = by_id.get(&req_id) {
            balances.insert(tok, hex_u256_to_f64(hex));
        }
    }

    for (req_id, pair_idx) in allowance_ids {
        let Some(hex) = by_id.get(&req_id) else { continue };
        let clean = hex.trim_start_matches("0x");
        if clean.is_empty() || clean.chars().all(|c| c == '0') {
            continue;
        }
        let (t, s, ts) = &pairs[pair_idx];
        given.push((t.clone(), s.clone(), *ts, hex.clone()));
    }

    let unnamed: Vec<String> = given.iter().map(|g| &g.0).chain(inner.iter().map(|i| &i.token)).filter(|t| !token_meta.contains_key(*t)).cloned().collect();
    for (t, (sym, dec)) in crate::positions::token_meta(http, chain_id, &unnamed).await {
        token_meta.insert(t, (sym, dec.min(36) as u8));
    }
    let price_keys: Vec<(i64, String)> = given.iter().map(|g| &g.0).chain(inner.iter().map(|i| &i.token)).map(|t| (chain_id, t.clone())).collect();
    let mut live_prices = crate::prices::usd_of(&price_keys);
    for t in list.iter() {
        if let Some(p) = t.price {
            live_prices.entry((chain_id, t.address.clone())).or_insert(p);
        }
    }
    // Inside Permit2 when the program did not run: the balance and what the token itself allows Permit2 are still open.
    let lacking: Vec<String> = inner.iter().map(|i| i.token.clone()).filter(|t| !balances.contains_key(t)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if !lacking.is_empty() {
        let calls: Vec<(String, Vec<u8>)> = lacking.iter().map(|t| (t.clone(), crate::launchpads::unhex(&format!("0x70a08231{}", pad_addr(wallet))))).collect();
        for (t, b) in lacking.into_iter().zip(crate::positions::mc(http, chain_id, &calls).await) {
            if let Some(b) = b.filter(|b| b.len() >= 32) {
                balances.insert(t, crate::extra::number(&b));
            }
        }
    }
    let now_ts = chrono::Utc::now().timestamp();

    let mut approvals: Vec<Value> = Vec::new();
    for i in &inner {
        if i.expires < now_ts {
            continue;
        }
        let (sym, dec) = token_meta.get(&i.token).cloned().unwrap_or_else(|| ("TOKEN".into(), 18));
        let to_permit2 = given.iter().find(|g| g.0 == i.token && g.1.eq_ignore_ascii_case(i.permit2)).map(|g| hex_u256_to_f64(&g.3)).unwrap_or(0.0);
        if !balances.contains_key(&i.token) {
            crate::missed::note(chain_id, &format!("the balance of {sym}"));
        }
        let name = spender_names.get(&i.spender).cloned().unwrap_or_else(|| "Unknown contract".into());
        approvals.push(inner_json(chain_id, i, &name, &sym, dec, balances.get(&i.token).copied().unwrap_or(0.0), to_permit2, approx_token_price(chain_id, &i.token, &sym, &live_prices)));
    }
    for (tok_addr, sp_addr, last_ts, hex) in &given {
        let clean = hex.trim_start_matches("0x");
        let (sym, dec) = token_meta.get(tok_addr).cloned().unwrap_or_else(|| ("TOKEN".into(), 18));
        let scale = 10f64.powi(dec as i32);
        let unlimited = clean.len() >= 64 && clean[..14].chars().any(|c| c != '0');
        let allowance_tokens = if unlimited { f64::INFINITY } else { hex_u256_to_f64(hex) / scale };
        if !balances.contains_key(tok_addr) {
            crate::missed::note(chain_id, &format!("the balance of {sym}"));
        }
        let balance_tokens = balances.get(tok_addr).copied().unwrap_or(0.0) / scale;
        let price_usd = approx_token_price(chain_id, tok_addr, &sym, &live_prices);
        let exposed_tokens = allowance_tokens.min(balance_tokens);
        let exposed_usd = ((exposed_tokens * price_usd) * 100.0).round() / 100.0;

        let known_spender = spender_names.get(sp_addr);
        let idle_days = last_ts.map(|ts| ((now_ts - ts) / 86400).max(0));
        let risk = if known_spender.is_none() {
            "high"
        } else if unlimited || idle_days.is_some_and(|d| d >= 90) {
            "medium"
        } else {
            "low"
        };
        let spender_name = known_spender.cloned().unwrap_or_else(|| "Unknown contract".into());
        // approve(address spender, uint256 0) = 0x095ea7b3
        let revoke_calldata = format!("0x095ea7b3{}{}", pad_addr(sp_addr), pad_u256(0));
        approvals.push(json!({
            "chain": chain_label(chain_id),
            "chainId": chain_id,
            "token": sym,
            "tokenAddress": tok_addr,
            "spenderName": spender_name,
            "spenderAddress": sp_addr,
            "spenderKnown": known_spender.is_some(),
            "rawAllowanceHex": hex,
            "unlimited": unlimited,
            "balance": (balance_tokens * 10000.0).round() / 10000.0,
            "exposedUsd": exposed_usd,
            "idleDays": idle_days,
            "risk": risk,
            "revokeTo": tok_addr,
            "revokeCalldata": revoke_calldata,
        }));
    }
    Scan { pairs: grid_pairs + pairs.len(), tokens: tokens_checked, approvals, fixed: vec![], blockscout: used_blockscout }
}

/// An approval kept inside Permit2 as the tool shows it. `to_permit2`: what the token itself allows Permit2; without
/// that nobody can use it. The token's own approve does not change it: revoking is a call to Permit2.
#[allow(clippy::too_many_arguments)]
fn inner_json(chain_id: i64, i: &Inner, name: &str, sym: &str, dec: u8, balance: f64, to_permit2: f64, price: f64) -> Value {
    let scale = 10f64.powi(dec as i32);
    let unlimited = i.amount >= (ruint::aliases::U256::from(1) << 160) - ruint::aliases::U256::from(1);
    let active = to_permit2 > 0.0;
    let exposed = if active { f64::from(i.amount).min(to_permit2).min(balance) / scale * price } else { 0.0 };
    let known = name != "Unknown contract";
    json!({
        "chain": chain_label(chain_id),
        "chainId": chain_id,
        "token": sym,
        "tokenAddress": i.token,
        "spenderName": format!("{name}, through Permit2"),
        "spenderAddress": i.spender,
        "spenderKnown": known,
        "grantedThrough": "Permit2",
        "permit2Address": i.permit2.to_lowercase(),
        "active": active,
        "expiresAt": chrono::DateTime::from_timestamp(i.expires, 0).map_or("never".into(), |t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        "rawAllowanceHex": format!("0x{:064x}", i.amount),
        "unlimited": unlimited,
        "balance": (balance / scale * 10000.0).round() / 10000.0,
        "exposedUsd": (exposed * 100.0).round() / 100.0,
        "idleDays": Value::Null,
        "risk": if !active { "low" } else if !known { "high" } else if unlimited { "medium" } else { "low" },
        "revokeTo": i.permit2.to_lowercase(),
        "revokeCalldata": revoke_inner(&i.token, &i.spender),
        "revokeNote": if active {
            "Kept inside Permit2, not on the token: this call sets it to 0 there. Setting the token's own approval to Permit2 to 0 stops every app that spends it through Permit2."
        } else {
            "Kept inside Permit2, but the token no longer allows Permit2 to move it, so it cannot be used now. It would work again if that approval is given again."
        },
    })
}

/// Permit2's approve(address token, address spender, uint160 amount, uint48 expiration) with both numbers 0.
pub(crate) fn revoke_inner(token: &str, spender: &str) -> String {
    format!("0x87517c45{}{}{}{}", pad_addr(token), pad_addr(spender), pad_u256(0), pad_u256(0))
}

/// A wallet nobody has: what a token lets an app take from it was never approved by anyone.
const NOBODY: &str = "0x00000000000000000000000000000000b7b00001";

/// Of these (token, spender) pairs, the ones the token itself allows for every wallet (some tokens have Permit2 in their
/// code). Nobody gave them and nobody can take them back: a revoke fails, or costs gas and changes nothing.
pub(crate) async fn built_in(http: &reqwest::Client, chain: i64, pairs: &[(String, String)]) -> std::collections::HashSet<(String, String)> {
    let calls: Vec<(String, Vec<u8>)> = pairs.iter().map(|(t, s)| (t.clone(), crate::launchpads::unhex(&format!("0xdd62ed3e{}{}", pad_addr(NOBODY), pad_addr(s))))).collect();
    let got = crate::positions::mc(http, chain, &calls).await;
    pairs.iter().zip(got).filter(|(_, b)| b.as_ref().is_some_and(|b| b.len() >= 32 && b[..32].iter().any(|x| *x != 0))).map(|(p, _)| p.clone()).collect()
}

/// `wallet_approvals`: checks active ERC-20 allowances for a wallet across one chain or all chains
/// (combining Blockscout Approval event discovery with known token/spender checks) and returns
/// dollars exposed, risk grades, and ready-to-sign revoke calldata.
pub async fn wallet_approvals(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let chain_raw = opt_str(a, "chain")?.unwrap_or_else(|| "all".into());
    let wallet = opt_str(a, "wallet")?
        .or(opt_str(a, "address")?)
        .ok_or_else(|| bad("wallet (0x...) is required"))?;
    if !is_addr(&wallet) {
        return Err(bad("wallet must be a valid 0x EVM address"));
    }
    let custom_token = opt_str(a, "token")?;
    let custom_spender = opt_str(a, "spender")?;

    let target_chains: Vec<i64> = if chain_raw.eq_ignore_ascii_case("all") || chain_raw.trim().is_empty() {
        APPROVAL_CHAINS.iter().map(|(id, _)| *id).collect()
    } else {
        let cid = token_chain_id(&chain_raw).ok_or_else(|| bad(format!("Unsupported chain: {chain_raw}")))?;
        vec![cid]
    };

    let futs = target_chains.iter().map(|&cid| {
        let ct = custom_token.as_deref();
        let cs = custom_spender.as_deref();
        let w = wallet.as_str();
        async move {
            let mut scan = scan_chain_approvals(http, cid, w, ct, cs).await;
            let pair = |x: &Value| (x["tokenAddress"].as_str().unwrap_or("").to_lowercase(), x["spenderAddress"].as_str().unwrap_or("").to_lowercase());
            let own: Vec<(String, String)> = scan.approvals.iter().filter(|x| !x["grantedThrough"].is_string()).map(pair).collect();
            if !own.is_empty() {
                let fixed = built_in(http, cid, &own).await;
                scan.fixed = scan.approvals.extract_if(.., |x| !x["grantedThrough"].is_string() && fixed.contains(&pair(x))).map(|x| json!({ "chain": x["chain"], "chainId": x["chainId"], "token": x["token"], "tokenAddress": x["tokenAddress"], "spenderName": x["spenderName"], "spenderAddress": x["spenderAddress"] })).collect();
            }
            (cid, scan)
        }
    });
    let (results, missed) = crate::missed::trial(futures::future::join_all(futs)).await;

    let (mut checked_pairs, mut checked_tokens) = (0usize, 0usize);
    let mut approvals: Vec<Value> = Vec::new();
    let mut fixed: Vec<Value> = Vec::new();
    let mut blockscout_chains: Vec<&'static str> = Vec::new();
    // Chains where only the known apps were asked about.
    let mut not_searched: Vec<&'static str> = Vec::new();
    for (cid, mut scan) in results {
        checked_pairs += scan.pairs;
        checked_tokens += scan.tokens;
        if scan.blockscout {
            blockscout_chains.push(chain_label(cid));
        } else {
            not_searched.push(chain_label(cid));
        }
        approvals.append(&mut scan.approvals);
        fixed.append(&mut scan.fixed);
    }

    // Sort highest risk then highest dollars exposed first.
    let rank = |r: &str| match r {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    approvals.sort_by(|a, b| {
        rank(a["risk"].as_str().unwrap_or("low"))
            .cmp(&rank(b["risk"].as_str().unwrap_or("low")))
            .then_with(|| b["exposedUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["exposedUsd"].as_f64().unwrap_or(0.0)))
    });

    let sum_risk = |level: &str| -> f64 {
        let total: f64 = approvals
            .iter()
            .filter(|x| x["risk"].as_str() == Some(level))
            .map(|x| x["exposedUsd"].as_f64().unwrap_or(0.0))
            .sum();
        // An empty sum is -0.0.
        (total * 100.0).round() / 100.0 + 0.0
    };
    let high_usd = sum_risk("high");
    let med_usd = sum_risk("medium");
    let low_usd = sum_risk("low");
    // Money that can move through Permit2 is counted once, with the token's own approval to Permit2.
    let twice: f64 = approvals.iter().filter(|x| x["grantedThrough"].is_string()).filter_map(|x| x["exposedUsd"].as_f64()).sum();
    let total_exposed = ((high_usd + med_usd + low_usd - twice) * 100.0).round().max(0.0) / 100.0;

    Ok(json!({
        "chain": if target_chains.len() > 1 { json!("all") } else { json!(chain_label(target_chains[0])) },
        "chainId": if target_chains.len() == 1 { json!(target_chains[0]) } else { Value::Null },
        "chainsScanned": target_chains.len(),
        "blockscoutChains": blockscout_chains,
        "unknownAppsNotSearched": not_searched,
        "wallet": wallet.to_lowercase(),
        "checkedPairs": checked_pairs,
        "tokensChecked": checked_tokens,
        "activeCount": approvals.len(),
        "unlimitedCount": approvals.iter().filter(|x| x["unlimited"] == true).count(),
        "throughPermit2Count": approvals.iter().filter(|x| x["grantedThrough"].is_string()).count(),
        "exposedUsdTotal": total_exposed,
        "exposedByRisk": {
            "high": high_usd,
            "medium": med_usd,
            "low": low_usd,
        },
        "countsByRisk": {
            "high": approvals.iter().filter(|x| x["risk"] == "high").count(),
            "medium": approvals.iter().filter(|x| x["risk"] == "medium").count(),
            "low": approvals.iter().filter(|x| x["risk"] == "low").count(),
        },
        "approvals": approvals,
        "builtInByToken": fixed,
        "builtInNote": "Permissions in builtInByToken are part of the token's own code, for every wallet. Nobody gave them and they cannot be revoked, so they are not counted.",
        "notRead": missed.into_iter().map(|(c, what)| format!("{} {what}", chain_label(c))).collect::<Vec<_>>(),
        "hint": "On the chains in unknownAppsNotSearched only well known apps were checked: an approval to any other app there would be missing here. To revoke, pass rows to build_revoke: up to 40 on one chain in one signature. Rows with grantedThrough Permit2 are revoked on the Permit2 contract, not on the token. Checked: tokens on the chain's list and spenders BTB knows, the token and spender you pass, and those found in event logs.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruint::aliases::U256;

    #[test]
    fn the_approvals_program_builds() {
        let w = "0xd8da6bf26964af9d7eed9e03e53415d37aa96045";
        for (c, _) in APPROVAL_CHAINS {
            let l = default_spenders(*c);
            assert!(l.iter().all(|x| is_addr(x.1)), "{c}");
            let mut one: Vec<String> = l.iter().map(|x| x.1.to_lowercase()).collect();
            one.sort();
            one.dedup();
            assert_eq!(one.len(), l.len(), "a spender twice on {c}");
            for held in [true, false] {
                assert!(approvals_code(w, permit2s(*c), l.len(), 1_500, held).len() < 2_000);
            }
        }
    }

    #[test]
    fn a_permit2_approval_is_revoked_on_permit2() {
        assert_eq!(crate::launchpads::selector("approve(address,address,uint160,uint48)").trim_start_matches("0x"), "87517c45");
        assert_eq!(crate::launchpads::selector("allowance(address,address,address)").trim_start_matches("0x"), "927da105");
        let max = (U256::from(1) << 160) - U256::from(1);
        let i = Inner { permit2: PERMIT2, token: "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48".into(), spender: "0x66a9893cc07d91d95644aedd05d03f95e1dba8af".into(), amount: max, expires: 1_800_000_000 };
        let v = inner_json(1, &i, "Uniswap Universal Router", "USDC", 6, 5e6, f64::MAX, 1.0);
        assert_eq!(v["revokeTo"], PERMIT2.to_lowercase());
        assert_eq!(v["revokeCalldata"].as_str().unwrap().len(), 2 + 8 + 4 * 64);
        assert_eq!((&v["risk"], &v["unlimited"], &v["exposedUsd"], &v["active"]), (&json!("medium"), &json!(true), &json!(5.0), &json!(true)));
        // The token no longer allows Permit2: nothing can move.
        let v = inner_json(1, &i, "Uniswap Universal Router", "USDC", 6, 5e6, 0.0, 1.0);
        assert_eq!((&v["risk"], &v["exposedUsd"], &v["active"]), (&json!("low"), &json!(0.0), &json!(false)));
    }

    /// Wallets seen giving approvals inside Permit2 lately: the program against Multicall3 at one block, the whole tool,
    /// and a dry run of the revoke. cargo test approvals_same_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn approvals_same_live() {
        let http = &reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        rpcpool::rank(http).await;
        let only: Option<i64> = std::env::var("CHAIN").ok().and_then(|c| c.parse().ok());
        let ask = async |chain: i64, method: &str, params: Value| rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }), Duration::from_secs(15)).await.ok().map(|v| v["result"].clone());
        let mut bad = 0;
        for chain in [1, 8453, 42161, 56].into_iter().filter(|c| only.is_none_or(|o| o == *c)) {
            let Some(top) = ask(chain, "eth_blockNumber", json!([])).await.and_then(|v| u64::from_str_radix(v.as_str()?.trim_start_matches("0x"), 16).ok()) else { continue };
            let mut who: Vec<String> = Vec::new();
            for k in 0..12u64 {
                let span = if chain == 1 { 60 } else { 400 };
                let l = ask(chain, "eth_getLogs", json!([{ "address": PERMIT2, "fromBlock": format!("0x{:x}", top - span * (k + 1)), "toBlock": format!("0x{:x}", top - span * k - 1) }])).await.unwrap_or_default();
                who.extend(l.as_array().into_iter().flatten().filter(|x| x["topics"].as_array().is_some_and(|t| t.len() == 4)).filter_map(|x| decode_addr_from_word(x["topics"][1].as_str()?)));
                who.sort();
                who.dedup();
                if who.len() >= 12 {
                    break;
                }
            }
            who.truncate(4);
            let list = crate::tokens::token_list(http, chain).await;
            let mut tokens: Vec<String> = default_tokens(chain).iter().map(|t| t.1.to_lowercase()).chain(list.iter().filter(|t| t.price.is_some()).map(|t| t.address.clone())).filter(|a| a != "0x0000000000000000000000000000000000000000").collect();
            let mut seen = std::collections::HashSet::new();
            tokens.retain(|t| seen.insert(t.clone()));
            tokens.truncate(400);
            let spenders: Vec<String> = default_spenders(chain).iter().map(|s| s.1.to_lowercase()).collect();
            println!("chain {chain}: {} wallets, list of {}, comparing {} tokens x {} spenders", who.len(), list.len(), tokens.len(), spenders.len());
            for w in &who {
                let Some(b) = ask(chain, "eth_blockNumber", json!([])).await.and_then(|v| u64::from_str_radix(v.as_str()?.trim_start_matches("0x"), 16).ok()).map(|b| b - 2) else { continue };
                let t = std::time::Instant::now();
                let Some(g) = grid(http, chain, w, &tokens, &spenders, false, Some(b)).await else { println!("  {w}: program gave nothing"); continue };
                let ms = t.elapsed().as_millis();
                let pairs: Vec<(&String, &String)> = tokens.iter().filter(|t| !g.open.contains(t)).flat_map(|t| spenders.iter().map(move |s| (t, s))).collect();
                let calls: Vec<(String, Vec<u8>)> = pairs.iter().map(|(t, s)| (t.to_string(), crate::launchpads::unhex(&format!("0xdd62ed3e{}{}", pad_addr(w), pad_addr(s))))).collect();
                let t = std::time::Instant::now();
                let old = crate::positions::mc_usual(http, chain, &calls, Some(b)).await;
                let mut old: Vec<(String, String, U256)> = pairs.iter().zip(old).filter_map(|((t, s), b)| Some((t.to_string(), s.to_string(), U256::from_be_slice(b?.get(..32)?)))).filter(|x| !x.2.is_zero()).collect();
                let few: Vec<String> = tokens.iter().take(100).cloned().chain(g.inner.iter().map(|i| i.token.clone())).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
                let mut old_inner = crate::positions::USUAL_AT.scope(Some(b), inner_usual(http, chain, w, &few, &spenders)).await;
                let old_ms = t.elapsed().as_millis();
                let (mut new, mut new_inner) = (g.given.clone(), g.inner.clone());
                new_inner.retain(|i| few.contains(&i.token));
                old.sort();
                new.sort();
                let key = |i: &Inner| (i.permit2, i.token.clone(), i.spender.clone());
                old_inner.sort_by_key(key);
                new_inner.sort_by_key(key);
                let ok = old == new && old_inner == new_inner;
                bad += !ok as usize;
                println!("  {w}: program {ms} ms, usual {old_ms} ms; allowances {} and {}, inside Permit2 {} and {}, equal {ok}, silent tokens {}", new.len(), old.len(), new_inner.len(), old_inner.len(), g.open.len());
            }
            let Some(w) = who.first() else { continue };
            let t = std::time::Instant::now();
            let v = wallet_approvals(json!({ "chain": chain.to_string(), "wallet": w }).as_object().unwrap(), http).await.map_err(|e| e.0).unwrap();
            println!("  tool {} ms: {} approvals, {} through Permit2, tokens {}, pairs {}, not read {}", t.elapsed().as_millis(), v["activeCount"], v["throughPermit2Count"], v["tokensChecked"], v["checkedPairs"], v["notRead"]);
            // The revoke, dry run: allowance before, the call from the wallet, allowance after.
            if let Some(row) = v["approvals"].as_array().unwrap().iter().find(|r| r["grantedThrough"] == "Permit2") {
                println!("  {row}");
                let look = json!({ "from": w, "to": row["permit2Address"], "data": format!("0x927da105{}{}{}", pad_addr(w), pad_addr(row["tokenAddress"].as_str().unwrap()), pad_addr(row["spenderAddress"].as_str().unwrap())) });
                let r = ask(chain, "eth_simulateV1", json!([{ "blockStateCalls": [{ "calls": [look, { "from": w, "to": row["revokeTo"], "data": row["revokeCalldata"] }, look] }] }, "latest"])).await.unwrap_or_default();
                let c = &r[0]["calls"];
                let first = |i: usize| c[i]["returnData"].as_str().map(|h| h.chars().take(66).collect::<String>());
                println!("  revoke dry run: status {}, amount before {:?}, after {:?}", c[1]["status"], first(0), first(2));
                if c[1].is_object() {
                    assert!(c[1]["status"] == "0x1" && first(2).unwrap().trim_start_matches("0x").chars().all(|x| x == '0'));
                }
            }
        }
        assert_eq!(bad, 0);
    }
}
