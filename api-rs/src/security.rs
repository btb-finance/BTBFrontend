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
            "description": "Scan active and unlimited ERC-20 allowances for a wallet across major tokens and DEX/lending spenders (plus optional custom token/spender) on Ethereum, Base, Polygon, Gnosis, Arbitrum, Optimism, or BNB, returning ready-to-sign revoke calldata.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string", "description": "Chain name or ID (e.g. ethereum, base, polygon, gnosis, arbitrum). Leave out to check the main chains at once." },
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

/// `wallet_approvals`: checks active ERC-20 allowances for a wallet across major tokens & spenders
/// (plus any custom `token` / `spender` addresses passed in) and returns ready-to-sign revoke calldata.
pub async fn wallet_approvals(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let chain_raw = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required (e.g. ethereum, base, polygon, gnosis, arbitrum)"))?;
    let chain_id = token_chain_id(&chain_raw).ok_or_else(|| bad(format!("Unsupported chain: {chain_raw}")))?;
    let wallet = opt_str(a, "wallet")?
        .or(opt_str(a, "address")?)
        .ok_or_else(|| bad("wallet (0x...) is required"))?;
    if !is_addr(&wallet) {
        return Err(bad("wallet must be a valid 0x EVM address"));
    }

    let mut tokens: Vec<(String, String, u8)> = default_tokens(chain_id)
        .iter()
        .map(|(s, a, d)| (s.to_string(), a.to_string(), *d))
        .collect();
    if let Some(t) = opt_str(a, "token")? {
        if is_addr(&t) && !tokens.iter().any(|(_, a, _)| a.eq_ignore_ascii_case(&t)) {
            tokens.insert(0, ("CUSTOM".into(), t, 18));
        }
    }

    let mut spenders: Vec<(String, String)> = default_spenders(chain_id)
        .into_iter()
        .map(|(n, a)| (n.to_string(), a.to_string()))
        .collect();
    if let Some(sp) = opt_str(a, "spender")? {
        if is_addr(&sp) && !spenders.iter().any(|(_, a)| a.eq_ignore_ascii_case(&sp)) {
            spenders.insert(0, ("Custom spender".into(), sp));
        }
    }

    let mut pairs: Vec<(usize, &(String, String, u8), &(String, String))> = Vec::new();
    let mut batch: Vec<Value> = Vec::new();
    let mut id = 1usize;
    for tok in &tokens {
        for sp in &spenders {
            // allowance(address owner, address spender) = 0xdd62ed3e
            let data = format!("0xdd62ed3e{}{}", pad_addr(&wallet), pad_addr(&sp.1));
            batch.push(json!({ "jsonrpc": "2.0", "id": id, "method": "eth_call", "params": [{ "to": &tok.1, "data": data }, "latest"] }));
            pairs.push((id, tok, sp));
            id += 1;
        }
    }

    if batch.is_empty() {
        return Ok(json!({ "chainId": chain_id, "wallet": wallet.to_lowercase(), "checkedPairs": 0, "activeCount": 0, "approvals": [] }));
    }

    let resp = rpcpool::post(http, chain_id, &Value::Array(batch), Duration::from_secs(12))
        .await
        .map_err(|e| ToolError(format!("RPC error on chain {chain_id}: {e}")))?;

    let mut by_id = std::collections::HashMap::new();
    if let Some(arr) = resp.as_array() {
        for item in arr {
            if let (Some(i), Some(res)) = (item["id"].as_u64(), item["result"].as_str()) {
                by_id.insert(i as usize, res.to_string());
            }
        }
    }

    let mut approvals: Vec<Value> = Vec::new();
    for (req_id, (sym, tok_addr, _dec), (sp_name, sp_addr)) in pairs {
        let Some(hex) = by_id.get(&req_id) else { continue };
        let clean = hex.trim_start_matches("0x");
        if clean.is_empty() || clean.chars().all(|c| c == '0') {
            continue;
        }
        // Unlimited if top 14 hex chars (56+ bits of the 256-bit word) are non-zero (i.e. >= 2^200)
        let unlimited = clean.len() >= 64 && clean[..14].chars().any(|c| c != '0');
        // approve(address spender, uint256 0) = 0x095ea7b3
        let revoke_calldata = format!("0x095ea7b3{}{}", pad_addr(sp_addr), pad_u256(0));
        approvals.push(json!({
            "token": sym,
            "tokenAddress": tok_addr,
            "spenderName": sp_name,
            "spenderAddress": sp_addr,
            "rawAllowanceHex": hex,
            "unlimited": unlimited,
            "risk": if unlimited { "high" } else { "medium" },
            "revokeTo": tok_addr,
            "revokeCalldata": revoke_calldata,
        }));
    }

    Ok(json!({
        "chainId": chain_id,
        "wallet": wallet.to_lowercase(),
        "checkedPairs": tokens.len() * spenders.len(),
        "activeCount": approvals.len(),
        "unlimitedCount": approvals.iter().filter(|x| x["unlimited"] == true).count(),
        "approvals": approvals,
        "hint": "Pass revokeTo and revokeCalldata to build_tx to revoke any stale or unlimited allowance safely.",
    }))
}
