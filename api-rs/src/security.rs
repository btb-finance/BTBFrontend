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
            "description": "Scan active and unlimited ERC-20 allowances for a wallet across Ethereum, Base, Polygon, Gnosis, Arbitrum, Optimism, and BNB (use chain=\"all\" or omit chain to scan every chain at once). Discovers approvals via Blockscout Approval event logs plus known token/spender checks, calculates dollars exposed per approval, grades risk (high/medium/low), and returns ready-to-sign revoke calldata.",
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

fn default_spenders(chain_id: i64) -> Vec<(&'static str, &'static str)> {
    let mut out = vec![
        ("Permit2", "0x000000000022D473030F116dDEE9F6B43aC78BA3"),
        ("1inch v6", "0x111111125421cA6dc452d289314280a0f8842A65"),
        ("KyberSwap MetaRouter", "0x6131B5fae19EA4f9D964eAc0408E4408b66337b5"),
    ];
    match chain_id {
        1 => {
            out.push(("Uniswap Universal Router", "0x3fC91A3afd70395Cd496C647d5a6CC9D4B2b7FAD"));
            out.push(("Aave V3 Pool", "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2"));
        }
        8453 => {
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

/// Discover (token, spender, last_timestamp) pairs from Blockscout Approval event logs.
async fn blockscout_approval_pairs(http: &reqwest::Client, chain_id: i64, wallet: &str) -> Vec<(String, String, Option<i64>)> {
    let Some(base) = blockscout_api(chain_id) else { return Vec::new() };
    let topic1 = format!("0x{}", pad_addr(wallet));
    let url = format!("{base}?module=logs&action=getLogs&topic0={APPROVAL_TOPIC0}&topic1={topic1}&fromBlock=0&toBlock=latest");
    let Ok(resp) = http.get(&url).timeout(Duration::from_secs(6)).header("accept", "application/json").send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(v) = resp.json::<Value>().await else { return Vec::new() };
    let mut seen: std::collections::HashMap<(String, String), Option<i64>> = std::collections::HashMap::new();
    for log in v["result"].as_array().into_iter().flatten().take(250) {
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
    seen.into_iter().map(|((t, s), ts)| (t, s, ts)).collect()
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

async fn scan_chain_approvals(
    http: &reqwest::Client,
    chain_id: i64,
    wallet: &str,
    custom_token: Option<&str>,
    custom_spender: Option<&str>,
) -> (usize, Vec<Value>, bool) {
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
    if let Some(t) = custom_token.filter(|s| is_addr(s)) {
        token_meta.entry(t.to_lowercase()).or_insert_with(|| ("CUSTOM".into(), 18));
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
    let bs_pairs = blockscout_approval_pairs(http, chain_id, wallet).await;
    let used_blockscout = !bs_pairs.is_empty();
    for (t, s, ts) in bs_pairs {
        pair_map.entry((t, s)).or_insert(ts);
    }

    let pairs: Vec<(String, String, Option<i64>)> = pair_map.into_iter().map(|((t, s), ts)| (t, s, ts)).collect();
    if pairs.is_empty() {
        return (0, Vec::new(), used_blockscout);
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
        if let Ok(resp) = rpcpool::post(http, chain_id, &Value::Array(chunk.to_vec()), Duration::from_secs(12)).await {
            if let Some(arr) = resp.as_array() {
                for item in arr {
                    if let (Some(i), Some(res)) = (item["id"].as_u64(), item["result"].as_str()) {
                        by_id.insert(i as usize, res.to_string());
                    }
                }
            }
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
    let mut balances: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for (req_id, tok) in bal_ids {
        if let Some(hex) = by_id.get(&req_id) {
            balances.insert(tok, hex_u256_to_f64(hex));
        }
    }

    let price_keys: Vec<(i64, String)> = unique_tokens.iter().map(|t| (chain_id, t.clone())).collect();
    let live_prices = crate::prices::usd_of(&price_keys);
    let now_ts = chrono::Utc::now().timestamp();

    let mut approvals: Vec<Value> = Vec::new();
    for (req_id, pair_idx) in allowance_ids {
        let Some(hex) = by_id.get(&req_id) else { continue };
        let clean = hex.trim_start_matches("0x");
        if clean.is_empty() || clean.chars().all(|c| c == '0') {
            continue;
        }
        let (tok_addr, sp_addr, last_ts) = &pairs[pair_idx];
        let (sym, dec) = token_meta.get(tok_addr).cloned().unwrap_or_else(|| ("TOKEN".into(), 18));
        let scale = 10f64.powi(dec as i32);
        let unlimited = clean.len() >= 64 && clean[..14].chars().any(|c| c != '0');
        let allowance_tokens = if unlimited { f64::INFINITY } else { hex_u256_to_f64(hex) / scale };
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
    (pairs.len(), approvals, used_blockscout)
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
        async move { (cid, scan_chain_approvals(http, cid, w, ct, cs).await) }
    });
    let results = futures::future::join_all(futs).await;

    let mut checked_pairs = 0usize;
    let mut approvals: Vec<Value> = Vec::new();
    let mut blockscout_chains: Vec<&'static str> = Vec::new();
    for (cid, (checked, mut list, used_bs)) in results {
        checked_pairs += checked;
        if used_bs {
            blockscout_chains.push(chain_label(cid));
        }
        approvals.append(&mut list);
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
        (total * 100.0).round() / 100.0
    };
    let high_usd = sum_risk("high");
    let med_usd = sum_risk("medium");
    let low_usd = sum_risk("low");
    let total_exposed = ((high_usd + med_usd + low_usd) * 100.0).round() / 100.0;

    Ok(json!({
        "chain": if target_chains.len() > 1 { json!("all") } else { json!(chain_label(target_chains[0])) },
        "chainId": if target_chains.len() == 1 { json!(target_chains[0]) } else { Value::Null },
        "chainsScanned": target_chains.len(),
        "blockscoutChains": blockscout_chains,
        "wallet": wallet.to_lowercase(),
        "checkedPairs": checked_pairs,
        "activeCount": approvals.len(),
        "unlimitedCount": approvals.iter().filter(|x| x["unlimited"] == true).count(),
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
        "hint": "Pass revokeTo and revokeCalldata to build_tx to revoke any stale or unlimited allowance safely.",
    }))
}
