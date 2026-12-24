//! The tools the model may call, and the checks it cannot talk its way past.
use super::*;

/// The tools the model may call: the same catalog the connector serves, minus hidden ones; build tools only with a wallet,
/// and always for the connected wallet (the wallet argument is not offered).
/// Without a wallet only the build actions that need none are offered.
pub(super) const BUILD_WITHOUT_WALLET: &[&str] = &["quote", "aero_plan"];

pub(super) fn to_model_tools(defs: Vec<Value>, wallet: bool) -> Vec<Value> {
    defs.into_iter().filter_map(|t| {
        let name = t["name"].as_str()?.to_string();
        let is_build = name == "build" || name.starts_with("build_");
        if HIDDEN.contains(&name.as_str()) || (is_build && !wallet && name != "build") {
            return None;
        }
        let mut params = t["inputSchema"].clone();
        if name == "build" {
            let all = params["properties"]["action"]["enum"].as_array().cloned().unwrap_or_default();
            // add_liquidity is refused here (exec.rs), so it is not offered either.
            params["properties"]["action"]["enum"] = if wallet { all.into_iter().filter(|a| a != "add_liquidity").collect() } else { json!(BUILD_WITHOUT_WALLET) };
        }
        if let Some(o) = params.as_object_mut() {
            o.remove("$schema");
            if is_build {
                if let Some(p) = o.get_mut("properties").and_then(|p| p.as_object_mut()) {
                    p.remove("wallet");
                    p.remove("recipient");
                }
                if let Some(r) = o.get_mut("required").and_then(|r| r.as_array_mut()) {
                    r.retain(|x| x != "wallet");
                }
            }
        }
        if name == "build" && !wallet {
            return Some(json!({ "type": "function", "function": { "name": name, "description": "Quote a trade, or rank Aero pools for votes. Transactions need a connected wallet.", "parameters": params } }));
        }
        let desc: String = t["description"].as_str().or(t["title"].as_str()).unwrap_or(&name).replace(" add_liquidity,", "").chars().take(900).collect();
        Some(json!({ "type": "function", "function": { "name": name, "description": desc, "parameters": params } }))
    }).collect()
}

/// Tool results still carry the old app's pool links (`/discover/<chain>/<pair>?id=<id>`); the new site's pool page is
/// `/pools/<chain>/<id>`. Rewritten before the model sees them and again in its answer.
pub(super) fn new_links(text: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"https://btb\.finance/discover/([A-Za-z0-9_-]+)/[^?\s\x22)]*\?id=([^\s\x22&)]+)").unwrap());
    let text = re.replace_all(text, "https://btb.finance/pools/$1/$2");
    // The pages live here until the main domain moves to this site: several of them do not exist there yet.
    text.replace("https://btb.finance/", "https://mcp.btb.finance/")
}

/// The same catalog the MCP server lists: the tools built into this service. The Pakistan stock tools are many, so they
/// come only with a question about that market.
pub(super) async fn model_tools(_app: &App, wallet: bool, psx: bool) -> Vec<Value> {
    let defs = crate::tools::definitions();
    let mut list = to_model_tools(defs, wallet);
    // Pakistan Stock Exchange market data, the same tools psxlens.com serves (reads only).
    if psx {
        list.extend(to_model_tools(crate::psx::edge::ask_tools(), false));
    }
    list.push(skills::tool_def());
    list.push(charts::tool_def());
    list
}

pub(super) fn is_addr(v: &str) -> bool {
    v.len() == 42 && v.starts_with("0x") && v[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Checks a model cannot talk its way past: an address it passes to a build tool must have come from a tool result.
pub(super) fn guard_build(name: &str, args: &Map<String, Value>, seen: &str) -> Result<(), String> {
    let flat = if name == "build" { crate::registry_tools::flatten_group_args(args) } else { args.clone() };
    let known = |a: &str| a.eq_ignore_ascii_case(BTB_ETH) || seen.contains(&a.to_lowercase());
    let mut addrs: Vec<String> = Vec::new();
    for k in ["address", "tokenIn", "tokenOut", "token", "vault", "pool"] {
        if let Some(v) = flat.get(k).and_then(|v| v.as_str()) {
            if is_addr(v) {
                addrs.push(v.to_string());
            }
        }
    }
    // Several tokens at once: a list, or one text with commas.
    match flat.get("tokens") {
        Some(Value::Array(l)) => addrs.extend(l.iter().filter_map(|x| x.as_str()).filter(|x| is_addr(x)).map(String::from)),
        Some(Value::String(l)) => addrs.extend(l.split(',').map(str::trim).filter(|x| is_addr(x)).map(String::from)),
        _ => {}
    }
    if let Some(a) = addrs.iter().find(|a| !known(a)) {
        return Err(format!("Error: the address {a} did not come from a tool. Look it up first (token find, wallet tokens, market get_protocol or yield compare), then build again."));
    }
    let is_raw_tx = name == "build_tx" || (name == "build" && args.get("action").and_then(|v| v.as_str()) == Some("tx"));
    if is_raw_tx {
        let f = flat.get("function").and_then(|v| v.as_str()).unwrap_or("");
        if f.to_lowercase().starts_with("approve") || f.to_lowercase().starts_with("increaseallowance") {
            let huge = flat.get("args").and_then(|a| a.as_array()).map(|a| a.iter().any(|x| {
                let s = x.as_str().map(String::from).unwrap_or_else(|| x.to_string());
                s.len() > 70 || (s.len() >= 60 && s.chars().all(|c| c.is_ascii_digit()) && s.starts_with(['1', '2', '3', '4', '5', '6', '7', '8', '9']) && s.len() > 75)
            })).unwrap_or(false);
            if huge {
                return Err("Error: unlimited approvals are not allowed. Approve the exact amount in base units.".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_blocks_invented_addresses() {
        let mut a = Map::new();
        a.insert("tokenOut".into(), json!("0x1111111111111111111111111111111111111111"));
        assert!(guard_build("build_swap", &a, "nothing here").is_err());
        assert!(guard_build("build_swap", &a, "found 0x1111111111111111111111111111111111111111 in a tool").is_ok());
        a.insert("tokenOut".into(), json!("USDC"));
        assert!(guard_build("build_swap", &a, "").is_ok());
    }

    #[test]
    fn guard_blocks_unlimited_approvals() {
        let mut a = Map::new();
        a.insert("function".into(), json!("approve(address,uint256)"));
        a.insert("args".into(), json!(["0x2222222222222222222222222222222222222222", "115792089237316195423570985008687907853269984665640564039457584007913129639935"]));
        assert!(guard_build("build_tx", &a, "0x2222222222222222222222222222222222222222").is_err());
        a.insert("args".into(), json!(["0x2222222222222222222222222222222222222222", "1000000"]));
        assert!(guard_build("build_tx", &a, "0x2222222222222222222222222222222222222222").is_ok());
    }

    #[test]
    fn old_pool_links_become_new_ones() {
        let t = "see https://btb.finance/discover/base/eth-usdc?id=0xabc123 and (https://btb.finance/discover/ethereum/x?id=uuid-1)";
        assert_eq!(new_links(t), "see https://mcp.btb.finance/pools/base/0xabc123 and (https://mcp.btb.finance/pools/ethereum/uuid-1)");
    }

    #[test]
    fn tools_hide_wallet_and_hidden() {
        let with = to_model_tools(crate::tools::definitions(), true);
        let bld = with.iter().find(|t| t["function"]["name"] == "build").expect("build offered with a wallet");
        assert!(bld["function"]["parameters"]["properties"].get("wallet").is_none());
        let acts = bld["function"]["parameters"]["properties"]["action"]["enum"].as_array().unwrap();
        assert!(acts.contains(&json!("zap")) && !acts.contains(&json!("add_liquidity")));
        let without = to_model_tools(crate::tools::definitions(), false);
        let bld = without.iter().find(|t| t["function"]["name"] == "build").expect("quotes need no wallet");
        assert_eq!(bld["function"]["parameters"]["properties"]["action"]["enum"], json!(BUILD_WITHOUT_WALLET));
    }
}
