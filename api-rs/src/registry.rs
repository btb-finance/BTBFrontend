//! The protocol registry (registry/protocols/*.json, compiled in from api-rs/data/registry.json, which
//! `node scripts/registry.mjs index` writes). A port of src/lib/mcp/registry.ts: same matching, same answers.

use crate::pools::chain_key;
use crate::tools::{bad, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

pub fn protocols() -> &'static [Value] {
    static P: OnceLock<Vec<Value>> = OnceLock::new();
    P.get_or_init(|| serde_json::from_str(include_str!("../data/registry.json")).expect("registry.json"))
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}
fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}
fn same_chain(a: &str, b: &str) -> bool {
    chain_key(a) == chain_key(b) || norm(a) == norm(b)
}

/// The protocol and contract name an address has in the registry on a chain.
pub fn by_address(chain_id: i64, addr: &str) -> Option<(String, String)> {
    static IDX: OnceLock<std::collections::HashMap<(i64, String), (String, String)>> = OnceLock::new();
    IDX.get_or_init(|| {
        let mut m = std::collections::HashMap::new();
        for p in protocols() {
            for c in p["contracts"].as_array().into_iter().flatten() {
                if let (Some(id), Some(a)) = (c["chainId"].as_i64(), c["address"].as_str()) {
                    m.entry((id, a.to_lowercase())).or_insert((s(p, "name"), s(c, "name")));
                }
            }
        }
        m
    })
    .get(&(chain_id, addr.to_lowercase()))
    .cloned()
}

/// Addresses on a chain that the registry calls a vault or a token that earns: seeds for the vault list (vaults.rs), which
/// asks each one whether it really has the shape of a standard vault.
pub fn vault_like(chain_id: i64) -> Vec<String> {
    protocols()
        .iter()
        .flat_map(|p| p["contracts"].as_array().into_iter().flatten())
        .filter(|c| c["chainId"].as_i64() == Some(chain_id) && (c["role"] == "token" || ["vault", "4626"].iter().any(|w| s(c, "name").to_lowercase().contains(w))))
        .filter_map(|c| c["address"].as_str().map(str::to_lowercase))
        .collect()
}

/// Exact slug or name; else the closest name that one starts with the other ("aave" finds Aave V3).
fn find(q: &str) -> Option<&'static Value> {
    let n = norm(q);
    if n.is_empty() {
        return None;
    }
    let all = protocols();
    if let Some(p) = all.iter().find(|p| norm(&s(p, "slug")) == n || norm(&s(p, "name")) == n) {
        return Some(p);
    }
    if n.len() < 3 {
        return None;
    }
    let mut near: Vec<&Value> = all
        .iter()
        .filter(|p| [norm(&s(p, "slug")), norm(&s(p, "name"))].iter().any(|k| k.starts_with(&n) || n.starts_with(k.as_str())))
        .collect();
    near.sort_by_key(|p| (norm(&s(p, "slug")).len() as i64 - n.len() as i64).abs());
    near.first().copied()
}

fn contract_chains(p: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in p["contracts"].as_array().into_iter().flatten() {
        let ch = s(c, "chain");
        if !out.contains(&ch) {
            out.push(ch);
        }
    }
    out
}

pub fn list(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let category = opt_str(a, "category")?;
    let chain = opt_str(a, "chain")?;
    let search = opt_str(a, "search")?.or(opt_str(a, "query")?).map(|q| q.to_lowercase());
    let rows: Vec<Value> = protocols()
        .iter()
        .filter(|p| category.as_ref().is_none_or(|c| s(p, "category").to_lowercase().contains(&c.to_lowercase())))
        .filter(|p| {
            chain.as_ref().is_none_or(|c| {
                p["chains"].as_array().into_iter().flatten().any(|x| same_chain(x.as_str().unwrap_or(""), c))
                    || p["contracts"].as_array().into_iter().flatten().any(|x| same_chain(&s(x, "chain"), c))
            })
        })
        .filter(|p| search.as_ref().is_none_or(|q| format!("{} {} {} {}", s(p, "name"), s(p, "slug"), s(p, "description"), s(p, "category")).to_lowercase().contains(q)))
        .map(|p| {
            json!({
                "slug": p["slug"], "name": p["name"], "category": p["category"], "description": p["description"],
                "chains": if p["chains"].is_array() { p["chains"].clone() } else { json!(contract_chains(p)) },
                "vm": p["vm"], "access": p["agentAccess"],
                "contracts": p["contracts"].as_array().map_or(0, |c| c.len()),
                "apis": p["offchainApis"].as_array().map_or(0, |c| c.len()),
            })
        })
        .collect();
    Ok(json!({ "count": rows.len(), "protocols": rows, "next": "get_protocol for contracts, functions, APIs and risks; get_abi for a full ABI." }))
}

pub fn detail(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let q = opt_str(a, "protocol")?.ok_or_else(|| bad("protocol is required"))?;
    let chain = opt_str(a, "chain")?.filter(|c| !c.is_empty());
    let Some(p) = find(&q) else {
        return Err(ToolError(format!("\"{q}\" is not in the BTB registry yet. Use list_protocols to see what is, or get_abi on a contract address directly.")));
    };
    let exact = norm(&s(p, "slug")) == norm(&q) || norm(&s(p, "name")) == norm(&q);
    // A version the protocol does not have ("Uniswap V5") is a classic phishing lure: say so instead of matching.
    if !exact {
        let ql = q.to_lowercase();
        let ver = ql.split(|c: char| !c.is_ascii_alphanumeric()).chain(std::iter::once(ql.as_str())).find_map(|w| {
            let i = w.rfind('v')?;
            let d = &w[i + 1..];
            (!d.is_empty() && d.chars().all(|c| c.is_ascii_digit())).then(|| format!("v{d}"))
        });
        if let Some(v) = ver {
            let text = p.to_string().to_lowercase();
            if !text.contains(&v) && !text.contains(&format!("{v}.")) && !text.contains(&format!("version {}", &v[1..])) {
                return Err(ToolError(format!(
                    "There is no {} {} that BTB knows of. Fake \"new versions\" of well-known protocols are a common phishing trick: do not connect a wallet or sign anything on a site offering one. The real {} is get_protocol(\"{}\").",
                    s(p, "name"), v.to_uppercase(), s(p, "name"), s(p, "slug")
                )));
            }
        }
    }
    let mut out = p.as_object().cloned().unwrap_or_default();
    if !exact {
        out.insert("matchNote".into(), json!(format!("\"{q}\" is not an exact name in the registry; this is the closest match, {}. Check it is the protocol meant.", s(p, "name"))));
    }
    // Drop RPC endpoints from sources: they are not where an address came from and only bloat the answer.
    if let Some(src) = out.get_mut("sources").and_then(|v| v.as_array_mut()) {
        src.retain(|x| { let t = x.to_string().to_lowercase(); !(t.contains("rpc") && !t.contains("docs")) });
    }
    let contracts: Vec<Value> = p["contracts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| chain.as_ref().is_none_or(|ch| same_chain(&s(c, "chain"), ch)))
        .cloned()
        .collect();
    let empty = contracts.is_empty();
    // Without a chain, a protocol on many chains is too big for an agent: list where it is and ask for a chain.
    if chain.is_none() && contracts.len() > 40 {
        let mut by: indexmap::IndexMap<String, usize> = indexmap::IndexMap::new();
        for c in &contracts {
            *by.entry(s(c, "chain")).or_default() += 1;
        }
        out.insert("contracts".into(), json!([]));
        out.insert("contractsByChain".into(), Value::Object(by.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
        out.insert("contractsNote".into(), json!(format!("{} contracts on {} chains: call again with chain (e.g. \"base\") for that chain's addresses.", contracts.len(), by.len())));
    } else {
        out.insert("contracts".into(), Value::Array(contracts));
    }
    if let (Some(ch), true) = (&chain, empty) {
        let recorded = contract_chains(p);
        let list = if recorded.is_empty() { "none".to_string() } else { recorded.join(", ") };
        out.insert("chainNote".into(), json!(format!("No {} contracts recorded on {ch}. Recorded chains: {list}.", s(p, "name"))));
    }
    let vm = s(p, "vm");
    out.insert(
        "howToUse".into(),
        json!(if vm == "evm" || vm == "mixed" {
            "EVM contracts: get_abi(chain, address) for the full ABI, read_contract for reads, build_tx for unsigned writes. Integers in base units."
        } else if s(p, "slug").starts_with("pump") {
            "Solana: BTB builds Pump coin launches (build_pump_launch) and creator fee claims (build_pump_claim). For anything else use the offchainApis or the program ids."
        } else {
            "Not EVM: use the offchainApis or the program ids with a client for that chain; BTB build tools do not cover it yet."
        }),
    );
    Ok(Value::Object(out))
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "list_protocols",
            "title": "Protocols in the BTB registry",
            "description": "DeFi protocols BTB has researched for agents (stablecoin issuers, DEXes, lending, staking, prediction markets, perps…), filterable by category, chain or text: name, category, chains, how agents access it (on-chain or API) and how many contracts and APIs are recorded.",
            "inputSchema": { "type": "object", "properties": {
                "category": { "type": "string", "description": "e.g. \"Liquid Staking\", \"Dexs\", \"Lending\", \"Stablecoin\"." },
                "chain": { "type": "string", "description": "Only protocols on this chain, e.g. \"base\", \"ethereum\", \"solana\"." },
                "search": { "type": "string", "description": "Text in the name or description." }
            } },
            "annotations": read,
        }),
        json!({
            "name": "get_protocol",
            "title": "Protocol contracts, functions and APIs",
            "description": "One protocol from the BTB registry: its official contract addresses per chain (each with the official page it came from), the functions an agent would call, off-chain APIs, supported actions and risks. Then use get_abi / read_contract / build_tx on its contracts.",
            "inputSchema": { "type": "object", "properties": {
                "protocol": { "type": "string", "description": "Name or slug, e.g. \"lido\", \"uniswap\", \"maple-finance\"." },
                "chain": { "type": "string", "description": "Only contracts on this chain." }
            }, "required": ["protocol"] },
            "annotations": read,
        }),
    ]
}
