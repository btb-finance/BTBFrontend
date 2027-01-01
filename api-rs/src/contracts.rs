//! Any contract, any function, in Rust: get_abi (what a contract can do), read_contract (call a read function, results
//! labelled by output name), build_tx (encode any calls into unsigned transactions, dry run in order, safety checks),
//! and explain_tx (decode a sign link or raw calldata before signing). A port of src/lib/mcp/contracts.ts.
//!
//! ABI order: Blockscout's verified source (which also names a proxy's implementation), Sourcify, then the function
//! selectors in the deployed bytecode named from OpenChain's signature database (guessed). EIP-1967, beacon,
//! EIP-1822, legacy OpenZeppelin, EIP-1167 and Safe proxies are followed one hop.

use futures::StreamExt;
use crate::lite::token_chain_id;
use crate::tools::{bad, opt_str, ToolError};
use alloy_dyn_abi::{DynSolType, DynSolValue, FunctionExt, JsonAbiExt, Specifier};
use alloy_json_abi::{Function, JsonAbi, Param, StateMutability};
use alloy_primitives::{Address, I256, U256};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Fun {
    pub f: Function,
    pub known: bool, // signature known (verified source or signature database)
    pub kind: &'static str, // read | write | unknown
    pub flags: Vec<&'static str>,
}

pub struct Resolved {
    pub address: String,
    pub abi_address: String,
    pub proxies: Vec<&'static str>,
    pub verified: bool,
    pub source: &'static str,
    pub name: Option<String>,
    pub has_code: bool,
    pub funs: Vec<Fun>,
}

const ADMIN: &[&str] = &[
    "set", "upgrade", "initialize", "initialise", "init", "pause", "unpause", "transferOwnership", "acceptOwnership", "renounceOwnership",
    "grantRole", "revokeRole", "renounceRole", "changeAdmin", "rescue", "sweep", "recover", "emergency", "kill", "withdrawFees",
    "collectProtocol", "addMinter", "removeMinter", "blacklist", "whitelist",
];
const ARBITRARY: &[&str] = &["multicall", "execute", "exec", "aggregate", "tryAggregate", "delegatecall", "delegateCall", "callFunction", "batchCall"];

fn flags_for(f: &Function, guessed: bool) -> Vec<&'static str> {
    let n = f.name.as_str();
    let mut out = Vec::new();
    let admin = ADMIN.iter().any(|a| {
        if *a == "set" || *a == "recover" || *a == "init" {
            n.starts_with(a) && n[a.len()..].chars().next().is_some_and(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()) || n == *a
        } else {
            n.starts_with(a)
        }
    });
    if admin {
        out.push("admin-likely");
    }
    if ARBITRARY.iter().any(|a| n.starts_with(a)) {
        out.push("arbitrary-call");
    }
    if f.state_mutability == StateMutability::Payable {
        out.push("payable");
    }
    if guessed {
        out.push("guessed");
    }
    out
}

fn fun(f: Function, guessed: bool) -> Fun {
    let kind = if guessed {
        "unknown"
    } else if matches!(f.state_mutability, StateMutability::View | StateMutability::Pure) {
        "read"
    } else {
        "write"
    };
    Fun { flags: flags_for(&f, guessed), f, known: true, kind }
}

// ---- RPC ----

async fn rpc(http: &reqwest::Client, chain: i64, method: &str, params: Value) -> Result<Value, String> {
    let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }), Duration::from_secs(15)).await?;
    if let Some(e) = v.get("error") {
        return Err(e["message"].as_str().unwrap_or("rpc error").to_string());
    }
    Ok(v["result"].clone())
}

pub async fn code_at(http: &reqwest::Client, chain: i64, addr: &str) -> Result<Vec<u8>, String> {
    let r = rpc(http, chain, "eth_getCode", json!([addr, "latest"])).await?;
    Ok(hex_bytes(r.as_str().unwrap_or("0x")))
}

fn hex_bytes(h: &str) -> Vec<u8> {
    let h = h.trim_start_matches("0x");
    (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect()
}
fn hex(b: &[u8]) -> String {
    format!("0x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}
fn keccak(s: &str) -> String {
    use sha3::{Digest, Keccak256};
    hex(&Keccak256::digest(s.as_bytes()))
}
fn slot_addr(word: &str) -> Option<String> {
    let w = word.trim_start_matches("0x");
    if w.len() < 40 {
        return None;
    }
    let a = &w[w.len() - 40..];
    (w[..w.len() - 40].chars().all(|c| c == '0') && a.chars().any(|c| c != '0')).then(|| format!("0x{a}"))
}

/// The implementation behind a proxy, and the proxy kind, one hop.
async fn implementation(http: &reqwest::Client, chain: i64, addr: &str, code: &[u8]) -> Option<(String, &'static str)> {
    // EIP-1167 minimal proxy: the target is in the bytecode.
    let c = hex(code);
    if let Some(i) = c.find("363d3d373d3d3d363d73") {
        let start = i + 20;
        if c.len() >= start + 40 {
            return Some((format!("0x{}", &c[start..start + 40]), "EIP-1167"));
        }
    }
    let read = |slot: String| async move { rpc(http, chain, "eth_getStorageAt", json!([addr, slot, "latest"])).await.ok().and_then(|v| v.as_str().and_then(slot_addr)) };
    let eip1967 = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc".to_string();
    let beacon = "0xa3f0ad74e5423aebfd80d3ef4346578335a9a72aeaee59ff6cb3582b35133d50".to_string();
    let (a, b, uups, oz, slot0) = futures::join!(read(eip1967), read(beacon), read(keccak("PROXIABLE")), read(keccak("org.zeppelinos.proxy.implementation")), read("0x0".into()));
    if let Some(a) = a {
        return Some((a, "EIP-1967"));
    }
    if let Some(b) = b {
        let r = rpc(http, chain, "eth_call", json!([{ "to": b, "data": "0x5c60da1b" }, "latest"])).await.ok()?;
        return r.as_str().and_then(slot_addr).map(|a| (a, "EIP-1967 beacon"));
    }
    if let Some(a) = uups {
        return Some((a, "EIP-1822"));
    }
    if let Some(a) = oz {
        return Some((a, "OpenZeppelin legacy"));
    }
    // Safe proxies keep the singleton in slot 0 and have tiny code.
    if code.len() < 400 && let Some(a) = slot0 {
        return Some((a, "Safe-style"));
    }
    None
}

// ---- ABI sources ----

async fn blockscout(http: &reqwest::Client, chain: i64, addr: &str) -> Option<Value> {
    let key = crate::keys::get("BLOCKSCOUT_API_KEY")?;
    let v = crate::positions::blockscout_get(http, &format!("https://api.blockscout.com/{chain}/api/v2/smart-contracts/{addr}?apikey={key}")).await?;
    v.is_object().then_some(v)
}

async fn sourcify(http: &reqwest::Client, chain: i64, addr: &str) -> Option<Value> {
    let r = http.get(format!("https://sourcify.dev/server/v2/contract/{chain}/{addr}?fields=abi")).timeout(Duration::from_secs(8)).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: Value = r.json().await.ok()?;
    v["abi"].is_array().then(|| v["abi"].clone())
}

fn parse_abi(v: &Value) -> Option<Vec<Function>> {
    let abi: JsonAbi = serde_json::from_value(v.clone()).ok()?;
    let fs: Vec<Function> = abi.functions().cloned().collect();
    (!fs.is_empty()).then_some(fs)
}

/// Function selectors a Solidity dispatcher compares against (PUSH4 sel, EQ).
fn selectors(code: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < code.len() {
        let op = code[i];
        if (0x60..=0x7f).contains(&op) {
            let n = (op - 0x5f) as usize;
            if op == 0x63 && i + 5 < code.len() && code[i + 5] == 0x14 {
                let s = hex(&code[i + 1..i + 5]);
                if !out.contains(&s) && s != "0xffffffff" && s != "0x00000000" {
                    out.push(s);
                }
            }
            i += n + 1;
        } else {
            i += 1;
        }
    }
    out
}

async fn openchain(http: &reqwest::Client, sels: &[String]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for chunk in sels.chunks(60) {
        let url = format!("https://api.openchain.xyz/signature-database/v1/lookup?function={}&filter=true", chunk.join(","));
        let Ok(r) = http.get(&url).timeout(Duration::from_secs(8)).send().await else { continue };
        let Ok(v) = r.json::<Value>().await else { continue };
        for s in chunk {
            if let Some(n) = v["result"]["function"][s].as_array().and_then(|a| a.first()).and_then(|x| x["name"].as_str()) {
                names.insert(s.clone(), n.to_string());
            }
        }
    }
    names
}

static CACHE: LazyLock<Mutex<HashMap<(i64, String), (Instant, Arc<Resolved>)>>> = LazyLock::new(Default::default);

pub async fn abi_for(http: &reqwest::Client, chain: i64, address: &str) -> Result<Arc<Resolved>, String> {
    let address = address.to_lowercase();
    let key = (chain, address.clone());
    if let Some((at, r)) = CACHE.lock().unwrap().get(&key) && at.elapsed() < Duration::from_mins(if r.verified { 60 } else { 10 }) {
        return Ok(r.clone());
    }
    let r = Arc::new(resolve(http, chain, &address).await?);
    let mut c = CACHE.lock().unwrap();
    if c.len() > 5_000 {
        c.clear();
    }
    c.insert(key, (Instant::now(), r.clone()));
    Ok(r)
}

async fn resolve(http: &reqwest::Client, chain: i64, address: &str) -> Result<Resolved, String> {
    let code = code_at(http, chain, address).await?;
    let mut out = Resolved { address: address.into(), abi_address: address.into(), proxies: vec![], verified: false, source: "bytecode", name: None, has_code: !code.is_empty(), funs: vec![] };
    if code.is_empty() {
        return Ok(out);
    }
    let (bs, imp) = futures::join!(blockscout(http, chain, address), implementation(http, chain, address, &code));
    // The implementation: Blockscout's word first, then the proxy slots.
    let bs_impl = bs.as_ref().and_then(|v| v["implementations"].as_array().and_then(|a| a.first()).and_then(|i| i["address_hash"].as_str().or(i["address"].as_str())).map(|s| s.to_lowercase()));
    let target = match (&bs_impl, &imp) {
        (Some(a), _) => {
            out.proxies.push(imp.as_ref().map(|x| x.1).unwrap_or("proxy"));
            a.clone()
        }
        (None, Some((a, kind))) => {
            out.proxies.push(kind);
            a.clone()
        }
        _ => address.to_string(),
    };
    out.abi_address = target.clone();
    let bs_target = if target == address { bs.clone() } else { blockscout(http, chain, &target).await };
    if let Some(v) = &bs_target && let Some(fs) = v.get("abi").and_then(parse_abi) {
        out.verified = true;
        out.source = "verified source (Blockscout)";
        out.name = v["name"].as_str().map(String::from);
        out.funs = fs.into_iter().map(|f| fun(f, false)).collect();
        return Ok(out);
    }
    if let Some(fs) = sourcify(http, chain, &target).await.as_ref().and_then(parse_abi) {
        out.verified = true;
        out.source = "verified source (Sourcify)";
        out.name = bs.as_ref().and_then(|v| v["name"].as_str().map(String::from));
        out.funs = fs.into_iter().map(|f| fun(f, false)).collect();
        return Ok(out);
    }
    // Unverified: the selectors in the bytecode, named from the signature database.
    let tcode = if target == address { code } else { code_at(http, chain, &target).await.unwrap_or_default() };
    let sels = selectors(&tcode);
    let names = openchain(http, &sels).await;
    for s in sels {
        match names.get(&s).and_then(|n| Function::parse(n).ok()) {
            Some(f) => out.funs.push(fun(f, true)),
            None => {
                let f = Function { name: s.clone(), inputs: vec![], outputs: vec![], state_mutability: StateMutability::NonPayable };
                out.funs.push(Fun { f, known: false, kind: "unknown", flags: vec!["unnamed", "guessed"] });
            }
        }
    }
    Ok(out)
}

fn sig(f: &Fun) -> String {
    if f.known { f.f.signature() } else { format!("(unknown {})", f.f.name) }
}
fn sel(f: &Fun) -> String {
    if f.known { hex(f.f.selector().as_slice()) } else { f.f.name.clone() }
}
fn param_text(p: &Param) -> String {
    let t = if p.ty.starts_with("tuple") { format!("({}){}", p.components.iter().map(param_text).collect::<Vec<_>>().join(","), &p.ty[5..]) } else { p.ty.clone() };
    if p.name.is_empty() { t } else { format!("{t} {}", p.name) }
}

// ---- values ----

fn coerce(ty: &DynSolType, comps: &[Param], v: &Value, name: &str) -> Result<DynSolValue, String> {
    let label = if name.is_empty() { ty.sol_type_name().to_string() } else { name.to_string() };
    let as_text = || match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    Ok(match ty {
        DynSolType::Address => {
            let s = as_text().ok_or(format!("{label}: expected a 0x address"))?;
            DynSolValue::Address(s.parse::<Address>().map_err(|_| format!("{label}: \"{s}\" is not a 0x address"))?)
        }
        DynSolType::Bool => DynSolValue::Bool(matches!(v, Value::Bool(true)) || matches!(as_text().as_deref(), Some("true" | "1"))),
        DynSolType::Uint(n) => {
            if let Value::Number(x) = v && x.as_u64().is_none() {
                return Err(format!("{label}: pass large or fractional numbers as strings in base units"));
            }
            let s = as_text().ok_or(format!("{label}: expected an integer in base units"))?;
            let u = if s.eq_ignore_ascii_case("max") { if *n == 256 { U256::MAX } else { (U256::from(1) << *n) - U256::from(1) } } else { s.parse::<U256>().map_err(|_| format!("{label}: \"{s}\" is not an integer in base units"))? };
            DynSolValue::Uint(u, *n)
        }
        DynSolType::Int(n) => {
            let s = as_text().ok_or(format!("{label}: expected an integer"))?;
            DynSolValue::Int(s.parse::<I256>().map_err(|_| format!("{label}: \"{s}\" is not an integer"))?, *n)
        }
        DynSolType::Bytes => DynSolValue::Bytes(hex_arg(v, &label)?),
        DynSolType::FixedBytes(n) => {
            let b = hex_arg(v, &label)?;
            if b.len() != *n {
                return Err(format!("{label}: expected {n} bytes of 0x hex, got {}", b.len()));
            }
            let mut w = [0u8; 32];
            w[..*n].copy_from_slice(&b);
            DynSolValue::FixedBytes(w.into(), *n)
        }
        DynSolType::String => DynSolValue::String(as_text().ok_or(format!("{label}: expected text"))?),
        DynSolType::Array(inner) => {
            let a = v.as_array().ok_or(format!("{label}: expected an array"))?;
            DynSolValue::Array(a.iter().map(|x| coerce(inner, comps, x, name)).collect::<Result<_, _>>()?)
        }
        DynSolType::FixedArray(inner, n) => {
            let a = v.as_array().filter(|a| a.len() == *n).ok_or(format!("{label}: expected an array of {n}"))?;
            DynSolValue::FixedArray(a.iter().map(|x| coerce(inner, comps, x, name)).collect::<Result<_, _>>()?)
        }
        DynSolType::Tuple(types) => {
            let items: Vec<Value> = match v {
                Value::Array(a) => a.clone(),
                Value::Object(o) => comps.iter().map(|c| o.get(&c.name).cloned().unwrap_or(Value::Null)).collect(),
                _ => return Err(format!("{label}: expected an object or an array")),
            };
            if items.len() != types.len() {
                return Err(format!("{label}: expected {} fields", types.len()));
            }
            DynSolValue::Tuple(types.iter().enumerate().map(|(i, t)| { let c = comps.get(i); coerce(t, c.map(|c| c.components.as_slice()).unwrap_or(&[]), &items[i], c.map(|c| c.name.as_str()).unwrap_or("")) }).collect::<Result<_, _>>()?)
        }
        _ => return Err(format!("{label}: this argument type is not supported")),
    })
}

fn hex_arg(v: &Value, label: &str) -> Result<Vec<u8>, String> {
    let s = v.as_str().filter(|s| s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit()) && s.len() % 2 == 0).ok_or(format!("{label}: expected 0x hex"))?;
    Ok(hex_bytes(s))
}

fn args_for(f: &Function, args: &[Value]) -> Result<Vec<DynSolValue>, String> {
    if args.len() != f.inputs.len() {
        return Err(format!("{} takes {} argument(s): {}.", f.name, f.inputs.len(), if f.inputs.is_empty() { "none".into() } else { f.inputs.iter().map(param_text).collect::<Vec<_>>().join(", ") }));
    }
    f.inputs.iter().zip(args).map(|(p, v)| coerce(&p.resolve().map_err(|e| e.to_string())?, &p.components, v, &p.name)).collect()
}

/// A decoded value as JSON: integers as strings, tuples as objects when their fields have names.
pub fn to_json(v: &DynSolValue, comps: &[Param]) -> Value {
    match v {
        DynSolValue::Bool(b) => json!(b),
        DynSolValue::Uint(u, _) => json!(u.to_string()),
        DynSolValue::Int(i, _) => json!(i.to_string()),
        DynSolValue::Address(a) => json!(a.to_checksum(None)),
        DynSolValue::FixedBytes(w, n) => json!(hex(&w[..*n])),
        DynSolValue::Bytes(b) => json!(hex(b)),
        DynSolValue::String(s) => json!(s),
        DynSolValue::Array(a) | DynSolValue::FixedArray(a) => Value::Array(a.iter().map(|x| to_json(x, comps)).collect()),
        DynSolValue::Tuple(t) => named(t, comps),
        _ => Value::Null,
    }
}
fn named(vals: &[DynSolValue], params: &[Param]) -> Value {
    if !params.is_empty() && params.len() == vals.len() && params.iter().all(|p| !p.name.is_empty()) {
        let mut m = Map::new();
        for (p, v) in params.iter().zip(vals) {
            m.insert(p.name.trim_start_matches('_').to_string(), to_json(v, &p.components));
        }
        Value::Object(m)
    } else {
        Value::Array(vals.iter().enumerate().map(|(i, v)| to_json(v, params.get(i).map(|p| p.components.as_slice()).unwrap_or(&[]))).collect())
    }
}

// ---- picking a function ----

fn pick<'a>(r: &'a Resolved, want: &str, argc: usize) -> Result<Fun, String> {
    let want = want.trim();
    let by_sel = want.len() == 10 && want.starts_with("0x") && want[2..].chars().all(|c| c.is_ascii_hexdigit());
    let compact: String = want.chars().filter(|c| !c.is_whitespace()).collect();
    let hits: Vec<&Fun> = r
        .funs
        .iter()
        .filter(|f| if by_sel { sel(f).eq_ignore_ascii_case(want) } else if want.contains('(') { f.known && compact.starts_with(&f.f.signature()) } else { f.known && f.f.name == want })
        .collect();
    if hits.is_empty() {
        // Not in the ABI (unverified, or a function the agent knows): accept a full signature as given.
        if want.contains('(') {
            let text = if want.starts_with("function ") { want.to_string() } else { format!("function {want}") };
            if let Ok(f) = Function::parse(&text) {
                return Ok(Fun { flags: flags_for(&f, true), f, known: true, kind: "unknown" });
            }
        }
        return Err(format!("No function \"{want}\" in this contract's ABI. Use get_abi to list them, or pass a full signature such as \"balanceOf(address) returns (uint256)\"."));
    }
    let fit: Vec<&&Fun> = hits.iter().filter(|f| f.f.inputs.len() == argc).collect();
    let chosen: Vec<&Fun> = if fit.is_empty() { hits.clone() } else { fit.into_iter().copied().collect() };
    if chosen.len() > 1 {
        return Err(format!("\"{want}\" is overloaded: pass the full signature, one of {}.", chosen.iter().map(|f| f.f.signature()).collect::<Vec<_>>().join(", ")));
    }
    let f = chosen[0];
    if !f.known {
        return Err(format!("Function {} has no known signature, so its arguments cannot be encoded. Pass its full signature if you know it.", f.f.name));
    }
    // A signature given with "returns (...)" adds output types the ABI did not know.
    let mut f = f.clone();
    if f.f.outputs.is_empty() && want.contains("returns") && let Ok(g) = Function::parse(&if want.starts_with("function ") { want.to_string() } else { format!("function {want}") }) {
        f.f.outputs = g.outputs;
    }
    Ok(f)
}

fn target(a: &Map<String, Value>, key: &str) -> Result<(i64, String), ToolError> {
    let chain = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let id = token_chain_id(&chain).ok_or_else(|| ToolError(format!("BTB has no RPC for chain \"{chain}\". Use a chain id or a name such as ethereum, base, arbitrum, bnb.")))?;
    let addr = opt_str(a, key)?.ok_or_else(|| bad(format!("{key} is required")))?;
    if !(addr.len() == 42 && addr.starts_with("0x") && addr[2..].chars().all(|c| c.is_ascii_hexdigit())) {
        return Err(bad(format!("{key} must be a 0x contract address.")));
    }
    Ok((id, addr.to_lowercase()))
}

// ---- verified source: what the functions mean, their parameters and how fees work ----

/// The verified source files (path, text) of a contract: Sourcify, then Blockscout.
async fn sources(http: &reqwest::Client, chain: i64, addr: &str) -> Vec<(String, String)> {
    if let Ok(r) = http.get(format!("https://sourcify.dev/server/v2/contract/{chain}/{addr}?fields=sources")).timeout(Duration::from_secs(12)).send().await
        && let Ok(v) = r.json::<Value>().await
        && let Some(m) = v["sources"].as_object()
    {
        let out: Vec<(String, String)> = m.iter().filter_map(|(p, f)| f["content"].as_str().map(|c| (p.clone(), c.to_string()))).collect();
        if !out.is_empty() {
            return out;
        }
    }
    if let Some(v) = blockscout(http, chain, addr).await {
        let mut out = Vec::new();
        if let Some(c) = v["source_code"].as_str() {
            out.push((v["file_path"].as_str().unwrap_or("main.sol").to_string(), c.to_string()));
        }
        for a in v["additional_sources"].as_array().into_iter().flatten() {
            if let (Some(p), Some(c)) = (a["file_path"].as_str(), a["source_code"].as_str()) {
                out.push((p.to_string(), c.to_string()));
            }
        }
        return out;
    }
    vec![]
}

/// Source around each place `search` appears (the contract's own files before libraries), or the main file's start.
fn source_excerpt(files: &[(String, String)], search: Option<&str>, budget: usize) -> Value {
    let mut files: Vec<&(String, String)> = files.iter().collect();
    files.sort_by_key(|(p, _)| (p.contains("node_modules") || p.contains("lib/"), p.len()));
    let mut out = String::new();
    let mut hits = 0;
    match search {
        Some(q) => {
            let q = q.to_lowercase();
            for (path, text) in &files {
                let lines: Vec<&str> = text.lines().collect();
                let mut shown_to = 0usize;
                for (i, l) in lines.iter().enumerate() {
                    if out.len() > budget {
                        break;
                    }
                    if l.to_lowercase().contains(&q) && i >= shown_to {
                        let from = i.saturating_sub(25);
                        let to = (i + 45).min(lines.len());
                        out.push_str(&format!("\n// ---- {path}, lines {}-{} ----\n", from + 1, to));
                        out.push_str(&lines[from..to].join("\n"));
                        shown_to = to;
                        hits += 1;
                    }
                }
            }
        }
        None => {
            if let Some((path, text)) = files.first() {
                out.push_str(&format!("// ---- {path} ----\n"));
                out.push_str(&text.chars().take(budget).collect::<String>());
            }
        }
    }
    json!({
        "files": files.iter().take(60).map(|(p, t)| json!({ "path": p, "lines": t.lines().count() })).collect::<Vec<_>>(),
        "matches": hits,
        "excerpt": out.chars().take(budget + 2000).collect::<String>(),
        "note": "Verified source: read the NatSpec comments for what each parameter means, which values are fees (msg.value, value fields), and which view functions quote them. Narrow with search (a function or struct name).",
    })
}

// ---- get_abi ----

pub async fn get_abi(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let (chain, addr) = target(a, "address")?;
    let r = abi_for(http, chain, &addr).await.map_err(ToolError)?;
    let known = crate::registry::by_address(chain, &addr);
    if !r.has_code {
        return Ok(json!({ "chainId": chain, "address": addr, "hasCode": false, "note": "No contract is deployed at this address on this chain: it is a wallet (or the wrong chain). It is not a token or an app." }));
    }
    // The verified source, around a name, when asked for.
    if a.get("source").and_then(|v| v.as_bool()) == Some(true) {
        let files = sources(http, chain, &r.abi_address).await;
        if files.is_empty() {
            return Err(ToolError("No verified source for this contract (Sourcify or Blockscout). Use the ABI and read_contract instead.".into()));
        }
        let q = opt_str(a, "search")?;
        let mut v = source_excerpt(&files, q.as_deref(), 14_000);
        v["chainId"] = json!(chain);
        v["address"] = json!(addr);
        v["sourceOf"] = json!(r.abi_address);
        return Ok(v);
    }
    let kind = opt_str(a, "kind")?.unwrap_or_else(|| "all".into());
    let search = opt_str(a, "search")?.map(|s| s.to_lowercase());
    let fs: Vec<&Fun> = r.funs.iter().filter(|f| kind == "all" || f.kind == kind || f.kind == "unknown").filter(|f| search.as_ref().is_none_or(|q| sig(f).to_lowercase().contains(q))).collect();
    let rows: Vec<Value> = fs
        .iter()
        .take(200)
        .map(|f| {
            let mut m = json!({
                "signature": sig(f), "selector": sel(f), "kind": f.kind,
                "stateMutability": if f.kind == "unknown" { json!("unknown") } else { json!(f.f.state_mutability.as_json_str()) },
                "inputs": f.f.inputs.iter().map(param_text).collect::<Vec<_>>(),
                "outputs": if f.kind == "unknown" && f.f.outputs.is_empty() { json!("unknown") } else { json!(f.f.outputs.iter().map(param_text).collect::<Vec<_>>()) },
            });
            if !f.flags.is_empty() {
                m["flags"] = json!(f.flags);
            }
            m
        })
        .collect();
    Ok(json!({
        "chainId": chain, "address": addr, "name": r.name,
        "knownAs": known.map(|(p, c)| json!({ "protocol": p, "contract": c })),
        "abiFrom": if r.abi_address == r.address { "this contract".to_string() } else { format!("implementation {}", r.abi_address) },
        "proxy": if r.proxies.is_empty() { Value::Null } else { json!(r.proxies) },
        "source": if r.verified { r.source } else { "decoded from bytecode: names from the public signature database, read or write and outputs are unknown" },
        "counts": { "read": r.funs.iter().filter(|f| f.kind == "read").count(), "write": r.funs.iter().filter(|f| f.kind == "write").count(), "unknown": r.funs.iter().filter(|f| f.kind == "unknown").count() },
        "functions": rows,
        "truncated": (fs.len() > 200).then(|| format!("{} more: narrow with search or kind.", fs.len() - 200)),
        "flagsMean": { "admin-likely": "Named like an owner or role-only function; it will likely revert for other wallets.", "arbitrary-call": "Runs calls or code the caller passes in. Treat with care.", "guessed": "From bytecode, not verified source." },
    }))
}

// ---- read_contract ----

pub async fn read_contract(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let (chain, addr) = target(a, "address")?;
    let want = opt_str(a, "function")?.ok_or_else(|| bad("function is required"))?;
    let args = a.get("args").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let r = abi_for(http, chain, &addr).await.map_err(ToolError)?;
    if !r.has_code {
        return Err(ToolError(format!("No contract at {addr} on chain {chain}: nothing to read.")));
    }
    let f = pick(&r, &want, args.len()).map_err(ToolError)?;
    if f.kind == "write" {
        return Err(ToolError(format!("{} changes state; it cannot be read. Use build_tx to prepare it.", f.f.signature())));
    }
    let vals = args_for(&f.f, &args).map_err(ToolError)?;
    let data = f.f.abi_encode_input(&vals).map_err(|e| ToolError(e.to_string()))?;
    let raw = rpc(http, chain, "eth_call", json!([{ "to": addr, "data": hex(&data) }, "latest"])).await.map_err(|e| ToolError(format!("The call reverted: {}", crate::sim::revert_reason("", &e))))?;
    let raw = raw.as_str().unwrap_or("0x").to_string();
    let decoded = if f.f.outputs.is_empty() { None } else { f.f.abi_decode_output(&hex_bytes(&raw)).ok() };
    let result = decoded.as_ref().map(|d| if d.len() == 1 { to_json(&d[0], &f.f.outputs[0].components) } else { named(d, &f.f.outputs) });
    let ints = f.f.outputs.iter().any(|p| p.ty.contains("int"));
    Ok(json!({
        "chainId": chain, "contract": addr, "function": f.f.signature(), "args": args,
        "outputs": f.f.outputs.iter().map(param_text).collect::<Vec<_>>(),
        "result": result, "raw": if result.is_none() { json!(raw) } else { Value::Null },
        "note": if result.is_none() { "Output types are unknown (ABI decoded from bytecode): raw return data shown. Pass the function as a full signature with returns (...) to decode it." } else if ints { "Integers are raw: token amounts are in base units (divide by that token's decimals); times are in seconds; Aave rates are in ray (1e27); fees and LTVs are often in bps (1e4)." } else { "" },
    }))
}

// ---- build_tx ----

const APPROVALS: &[&str] = &["approve", "increaseAllowance", "setApprovalForAll", "permit", "approveDelegation"];

pub async fn build_tx(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("BTB has no RPC for chain \"{chain_in}\".")))?;
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
    if !(wallet.len() == 42 && wallet.starts_with("0x")) {
        return Err(bad("wallet must be a 0x address."));
    }
    let wallet = wallet.to_lowercase();
    let calls: Vec<Map<String, Value>> = match a.get("steps").and_then(|v| v.as_array()) {
        Some(s) if !s.is_empty() => s.iter().filter_map(|x| x.as_object().cloned()).collect(),
        _ => {
            let mut m = Map::new();
            for k in ["address", "function", "args", "valueEth"] {
                if let Some(v) = a.get(k) {
                    m.insert(k.into(), v.clone());
                }
            }
            if !m.contains_key("address") || !m.contains_key("function") {
                return Err(bad("Give address and function for one call, or steps for several."));
            }
            vec![m]
        }
    };
    if calls.len() > 6 {
        return Err(bad("At most 6 steps."));
    }
    struct Built {
        to: String,
        data: String,
        value: u128,
        label: String,
        sig: String,
        args: Value,
        decoded: Value,
        warnings: Vec<String>,
        abi_source: &'static str,
        approval: bool,
        block: Option<String>,
    }
    let mut built: Vec<Built> = Vec::new();
    for c in &calls {
        let mut cm = c.clone();
        cm.insert("chain".into(), json!(chain.to_string()));
        let (_, to) = target(&cm, "address")?;
        let want = c.get("function").and_then(|v| v.as_str()).ok_or_else(|| bad("each step needs function"))?;
        let args = c.get("args").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let r = abi_for(http, chain, &to).await.map_err(ToolError)?;
        if !r.has_code {
            return Err(ToolError(format!("{to} has no contract code on chain {chain}: there is nothing to call. Check the address and chain.")));
        }
        let f = pick(&r, want, args.len()).map_err(ToolError)?;
        let vals = args_for(&f.f, &args).map_err(ToolError)?;
        let data = hex(&f.f.abi_encode_input(&vals).map_err(|e| ToolError(e.to_string()))?);
        let auto = c.get("valueEth").and_then(|v| v.as_str()) == Some("auto");
        let value = match c.get("valueEth").and_then(|v| v.as_str()) {
            Some("auto") => auto_value(http, chain, &wallet, &to, &format!("0x{}", hex_of(&f.f.abi_encode_input(&vals).map_err(|e| ToolError(e.to_string()))?))).await?,
            Some(v) => crate::swap::to_base_units(v, 18).parse::<u128>().map_err(|_| bad("valueEth must be a number, or \"auto\""))?,
            None => 0,
        };
        let _ = auto;
        if value > 0 && r.verified && f.f.state_mutability != StateMutability::Payable {
            return Err(ToolError(format!("{} is not payable: it cannot take ETH.", f.f.signature())));
        }
        let mut warnings = Vec::new();
        let known = crate::registry::by_address(chain, &to);
        match &known {
            Some((p, n)) => warnings.push(format!("{to} is {p} ({n}) in the BTB registry.")),
            None => warnings.push(format!("{to} is not in the BTB registry: check it is the contract meant.")),
        }
        if !r.verified {
            warnings.push("The ABI was decoded from bytecode, not verified source: the function name is a guess from the public signature database.".into());
        }
        if f.flags.contains(&"admin-likely") {
            warnings.push("This looks like an owner or role-only function; it will likely revert for this wallet.".into());
        }
        if f.flags.contains(&"arbitrary-call") {
            warnings.push("This function runs calls or code passed in the arguments. Only sign if you know exactly what they do.".into());
        }
        if !r.proxies.is_empty() {
            warnings.push(format!("The contract is a proxy ({}); its code can be changed by its admin.", r.proxies.join(", ")));
        }
        if f.kind == "read" {
            warnings.push("This is a read function: sending it only costs gas. Use read_contract instead.".into());
        }
        let decoded = named(&vals, &f.f.inputs);
        let approval = APPROVALS.contains(&f.f.name.as_str());
        let mut block = None;
        let mut label = format!("Call {} on {}", f.f.name, known.as_ref().map(|k| k.0.clone()).unwrap_or_else(|| format!("{}…{}", &to[..6], &to[38..])));
        if approval {
            // Who gets the power to move tokens, and is it a contract at all?
            let spender = vals.first().and_then(|v| if let DynSolValue::Address(a) = v { Some(a.to_string().to_lowercase()) } else { None });
            let unlimited = vals.iter().any(|v| matches!(v, DynSolValue::Uint(u, _) if *u >= U256::from(1u128) << 200)) || (f.f.name == "setApprovalForAll" && matches!(vals.get(1), Some(DynSolValue::Bool(true))));
            let token_sym = crate::swap::token_meta(http, &crate::swap::Catalog::default(), chain, &to).await.map(|m| m.0).unwrap_or_else(|_| "this token".into());
            if let Some(sp) = &spender {
                let sp_code = code_at(http, chain, sp).await.unwrap_or_default();
                let sp_known = crate::registry::by_address(chain, sp);
                let who = sp_known.as_ref().map(|k| format!("{} ({})", k.0, k.1)).unwrap_or_else(|| sp.clone());
                label = format!("APPROVAL: let {who} move {} {token_sym} from this wallet", if unlimited { "ALL".to_string() } else { "an exact amount of".to_string() });
                if sp_code.is_empty() {
                    if unlimited {
                        block = Some(format!("Refused: this gives {sp}, an address with no contract code (a plain wallet), unlimited power over {token_sym}. That is how wallet drainers work. If this is truly intended, approve an exact amount."));
                    }
                    warnings.push(format!("The spender {sp} is not a contract: approvals normally go to an app's contract. Treat this as a likely scam."));
                } else if sp_known.is_none() {
                    warnings.push(format!("The spender {sp} is not in the BTB registry. Approve only apps you trust."));
                }
            }
            if unlimited {
                warnings.push(format!("Unlimited approval: the spender can move all {token_sym} from the wallet, now and later. Prefer the exact amount."));
            }
        }
        built.push(Built { to, data, value, label, sig: f.f.signature(), args: json!(args), decoded, warnings, abi_source: if r.verified { "verified" } else { "bytecode" }, approval, block });
    }
    if let Some(b) = built.iter().find_map(|b| b.block.clone()) {
        return Err(ToolError(b));
    }
    let plan: Vec<crate::sim::Step> = built.iter().map(|b| crate::sim::Step { to: &b.to, data: &b.data, value: b.value }).collect();
    let sims = crate::sim::steps(http, chain, &wallet, &plan).await;
    let txs: Vec<Value> = built
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let mut t = json!({ "step": i + 1, "label": b.label, "chainId": chain, "from": wallet, "to": b.to, "data": b.data, "value": format!("0x{:x}", b.value) });
            if let Some(g) = sims.get(i).and_then(|s| s["gasUsed"].as_u64()) {
                t["gas"] = json!(format!("0x{:x}", g * 13 / 10 + 21_000));
            }
            t
        })
        .collect();
    let has_approval = built.iter().any(|b| b.approval);
    // The title is shown big on the sign page: it may not hide an approval.
    let mut title = opt_str(a, "title")?.unwrap_or_else(|| if built.len() == 1 { format!("Call {}", built[0].sig) } else { format!("{} steps on chain {chain}", built.len()) });
    if has_approval && !title.to_lowercase().contains("approv") {
        title = format!("Includes an approval. {title}");
    }
    let mut r = json!({
        "chainId": chain, "wallet": wallet,
        "steps": built.iter().enumerate().map(|(i, b)| json!({ "step": i + 1, "contract": b.to, "function": b.sig, "args": b.args, "decoded": b.decoded, "abiSource": b.abi_source, "simulation": sims.get(i), "warnings": b.warnings })).collect::<Vec<_>>(),
        "simulation": crate::sim::summary(&sims),
        "transactions": txs,
        "notes": [
            "Generic call: BTB encodes exactly what was asked and does not check it is what the person meant. Review each step before signing.",
            "Every step was dry run in order, each on the state the step before leaves.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    if built.len() == 1 && built[0].approval {
        r["approvalOnly"] = json!("This link holds only the approval. Rebuild with steps: [this approve, the action that spends it] so the person signs both from one link.");
    }
    r["noXp"] = json!(true);
    let per: Vec<Option<Value>> = sims.iter().map(|s| Some(s.clone())).collect();
    Ok(crate::signlink::with_sign_link(r, &title, &wallet, &per, None))
}

fn hex_of(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The smallest native value (in wei) with which the call's dry run passes, for payable calls whose fee is not known
/// (cross-chain messages, mints): binary search between 0 and what the wallet holds, at most 1 ETH.
async fn auto_value(http: &reqwest::Client, chain: i64, from: &str, to: &str, data: &str) -> Result<u128, ToolError> {
    let ok = |v: u128| async move {
        let r = crate::sim::steps(http, chain, from, &[crate::sim::Step { to, data, value: v }]).await;
        r.first().is_some_and(|x| x["status"] == "passed")
    };
    if ok(0).await {
        return Ok(0);
    }
    let bal = rpc(http, chain, "eth_getBalance", json!([from, "latest"])).await.ok().and_then(|v| v.as_str().map(|h| u128::from_str_radix(h.trim_start_matches("0x"), 16).unwrap_or(0))).unwrap_or(0);
    let mut hi = bal.min(1_000_000_000_000_000_000);
    if hi == 0 || !ok(hi).await {
        return Err(ToolError("valueEth auto: the call fails even with all the wallet's ETH (up to 1 ETH) attached, so it is not a fee problem, or the wallet holds too little. Check the arguments, and the contract's quote or fee view functions (get_abi with source).".into()));
    }
    let mut lo = 0u128;
    for _ in 0..40 {
        if hi - lo <= hi / 1000 + 1 {
            break;
        }
        let mid = lo + (hi - lo) / 2;
        if ok(mid).await { hi = mid } else { lo = mid }
    }
    // A little headroom for fees that move between building and signing; most transports refund the excess.
    Ok(hi + hi / 10)
}

// ---- explain_tx ----

/// approve(address,uint256) and Permit2's own approve: the same on every contract that has them.
fn plain_approval(selector: &str) -> Option<Fun> {
    let sig = match selector { "0x095ea7b3" => "approve(address spender, uint256 amount)", "0x87517c45" => "approve(address token, address spender, uint160 amount, uint48 expiration)", _ => return None };
    Function::parse(sig).ok().map(|f| fun(f, true))
}

/// Whether an approval call sets everything to zero or false, so it only takes a permission away.
fn takes_back(vals: Option<&[DynSolValue]>) -> bool {
    vals.is_some_and(|v| {
        let set: Vec<bool> = v.iter().filter_map(|x| match x { DynSolValue::Uint(u, _) => Some(u.is_zero()), DynSolValue::Bool(b) => Some(!b), _ => None }).collect();
        !set.is_empty() && set.iter().all(|x| *x)
    })
}

/// Decode what a sign link or a raw transaction will do, from the calldata itself (not the titles in the link).
pub async fn explain_tx(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let mut steps: Vec<(i64, String, String, u128)> = Vec::new(); // chain, to, data, value
    let mut title = Value::Null;
    let mut link_wallet = Value::Null;
    if let Some(link) = opt_str(a, "signLink")? {
        match crate::signlink::open(&link) {
            crate::signlink::Opened::Ok(p) => {
                title = p["title"].clone();
                link_wallet = p["wallet"].clone();
                let chain = p["chainId"].as_i64().unwrap_or(0);
                if p["vm"] == "sui" {
                    return Ok(json!({ "title": p["title"], "vm": "sui", "chain": crate::sui::CHAIN, "wallet": p["wallet"], "steps": p["steps"], "note": "A Sui link: BTB builds the transaction fresh when it is signed, dry runs it on a public node, and the wallet shows it before signing." }));
                }
                if p["vm"] == "solana" {
                    return Ok(json!({ "title": p["title"], "vm": "solana", "steps": p["steps"], "note": "A Solana link: BTB builds the transaction fresh when it is signed, from the tool and arguments shown." }));
                }
                for s in p["steps"].as_array().into_iter().flatten() {
                    let v = s["value"].as_str().map(|x| if let Some(h) = x.strip_prefix("0x") { u128::from_str_radix(h, 16).unwrap_or(0) } else { x.parse().unwrap_or(0) }).unwrap_or(0);
                    steps.push((chain, s["to"].as_str().unwrap_or("").to_lowercase(), s["data"].as_str().unwrap_or("0x").to_string(), v));
                }
            }
            crate::signlink::Opened::Invalid => return Err(ToolError("That is not a valid BTB sign link (or it was changed). Do not sign it: links that do not verify may be fakes.".into())),
            crate::signlink::Opened::Unavailable => return Err(ToolError("Sign links cannot be read on this server.".into())),
        }
    } else {
        let (chain, to) = target(a, "to")?;
        let data = opt_str(a, "data")?.ok_or_else(|| bad("data (0x calldata) is required, or give signLink"))?;
        let value = opt_str(a, "valueEth")?.map(|v| crate::swap::to_base_units(&v, 18).parse::<u128>().unwrap_or(0)).unwrap_or(0);
        steps.push((chain, to, data, value));
    }
    let mut out = Vec::new();
    let mut alerts: Vec<String> = Vec::new();
    // Side by side: one after another, a link with 16 steps took over 10 seconds to open.
    let jobs: Vec<_> = steps.into_iter().enumerate().map(|(i, (chain, to, data, value))| async move {
        let (chain, to, data, value) = (&chain, &to, &data, &value);
        let mut alerts: Vec<String> = Vec::new();
        let known = crate::registry::by_address(*chain, to);
        let code = code_at(http, *chain, to).await.unwrap_or_default();
        let mut row = json!({ "step": i + 1, "chainId": chain, "to": to, "knownAs": known.as_ref().map(|k| format!("{} ({})", k.0, k.1)), "toIsContract": !code.is_empty(), "valueEth": crate::lite::format_units(&value.to_string(), 18) });
        let bytes = hex_bytes(data);
        if bytes.len() < 4 {
            row["action"] = json!(if *value > 0 { "Send the native coin" } else { "Empty call" });
            if *value > 0 && code.is_empty() && known.is_none() {
                alerts.push(format!("Step {}: sends {} of the native coin to {to}, a plain wallet not in the registry.", i + 1, crate::lite::format_units(&value.to_string(), 18)));
            }
            return (row, alerts);
        }
        let selector = hex(&bytes[..4]);
        // Setting an approval is the same call on every token: its own code need not be fetched to read it.
        let plain = plain_approval(&selector);
        let r = if plain.is_some() { None } else { abi_for(http, *chain, to).await.ok() };
        let f = r.as_ref().and_then(|r| r.funs.iter().find(|f| f.known && hex(f.f.selector().as_slice()) == selector).cloned());
        let f = match f.or(plain) {
            Some(f) => Some(f),
            None => openchain(http, std::slice::from_ref(&selector)).await.get(&selector).and_then(|n| Function::parse(n).ok()).map(|f| fun(f, true)),
        };
        match f {
            Some(f) => {
                row["function"] = json!(f.f.signature());
                let vals = f.f.abi_decode_input(&bytes[4..]).ok();
                if let Some(v) = &vals {
                    row["args"] = named(v, &f.f.inputs);
                }
                if APPROVALS.contains(&f.f.name.as_str()) {
                    // Permit2's approve names the token first, permit names the owner first.
                    let at = usize::from(f.f.name == "permit" || f.f.name == "approve" && f.f.inputs.len() == 4);
                    let spender = vals.as_ref().and_then(|v| v.get(at)).and_then(|v| if let DynSolValue::Address(a) = v { Some(a.to_string().to_lowercase()) } else { None });
                    let unlimited = vals.as_ref().is_some_and(|v| v.iter().any(|x| matches!(x, DynSolValue::Uint(u, _) if *u >= U256::from(1u128) << 200) || matches!(x, DynSolValue::Bool(true))));
                    let zero = takes_back(vals.as_deref());
                    if zero {
                        row["note"] = json!("Takes an approval back: it can spend nothing after this.");
                    }
                    if let Some(sp) = spender {
                        let sp_code = code_at(http, *chain, &sp).await.unwrap_or_default();
                        let sp_known = crate::registry::by_address(*chain, &sp);
                        row["approval"] = json!({ "spender": sp, "spenderKnownAs": sp_known.as_ref().map(|k| format!("{} ({})", k.0, k.1)), "spenderIsContract": !sp_code.is_empty(), "unlimited": unlimited, "revokes": zero });
                        if zero {
                            // The cure, whoever held the approval.
                        } else if sp_code.is_empty() {
                            alerts.push(format!("Step {}: approves {sp}, which is not a contract, to move tokens{}. This is the classic drainer pattern: do not sign.", i + 1, if unlimited { " without limit" } else { "" }));
                        } else if unlimited && sp_known.is_none() {
                            alerts.push(format!("Step {}: unlimited approval to {sp}, a contract not in the BTB registry.", i + 1));
                        }
                    }
                }
                if f.flags.contains(&"arbitrary-call") {
                    alerts.push(format!("Step {}: {} runs arbitrary calls given in its arguments; only sign if every inner call is understood.", i + 1, f.f.name));
                }
                if f.f.name == "transfer" || f.f.name == "transferFrom" {
                    row["note"] = json!("Moves tokens out of the wallet.");
                }
            }
            None => {
                row["function"] = json!(format!("unknown ({selector})"));
                alerts.push(format!("Step {}: the function {selector} could not be identified. Do not sign what cannot be read.", i + 1));
            }
        }
        if code.is_empty() {
            alerts.push(format!("Step {}: {to} has no contract code, yet the step calls a function on it.", i + 1));
        }
        (row, alerts)
    }).collect();
    let read: Vec<_> = futures::stream::iter(jobs).buffered(8).collect().await;
    for (row, a) in read {
        out.push(row);
        alerts.extend(a);
    }
    Ok(json!({
        "title": title, "wallet": link_wallet,
        "steps": out,
        "alerts": alerts,
        "verdict": if alerts.is_empty() { "Nothing alarming found in the calldata. Still check the amounts and that the contracts are the apps meant." } else { "Read the alerts before signing." },
        "note": "Decoded from the calldata itself, not from the link's titles or labels.",
    }))
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    let addr = json!({ "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" });
    let fn_arg = json!({ "type": "string", "description": "Function name (\"balanceOf\"), full signature (\"balanceOf(address)\", add \"returns (uint256)\" to decode a function the ABI lacks) or 4-byte selector." });
    let args = json!({ "type": "array", "description": "Arguments in order. Integers as strings in base units (\"max\" for the largest), addresses as 0x strings, tuples as objects or arrays.", "items": {} });
    vec![
        json!({ "name": "get_abi", "title": "Contract functions (ABI)",
            "description": "What any contract can do: its functions with signatures, inputs, outputs, read or write, and warning flags (admin-likely, arbitrary-call), plus its name in the BTB registry when known. From verified source (Blockscout, Sourcify), or decoded from the deployed bytecode when unverified; proxies are followed to their implementation. Says plainly when an address is a wallet, not a contract.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string" }, "address": addr.clone(),
                "kind": { "type": "string", "enum": ["read", "write", "all"] },
                "search": { "type": "string", "description": "Only functions whose signature contains this text, e.g. \"borrow\". With source, the name to find in the code." },
                "source": { "type": "boolean", "description": "Return the verified source code instead (around search): parameter meanings, fee rules, quote functions. Use it before building a call to an app you do not know." }
            }, "required": ["chain", "address"] }, "annotations": read }),
        json!({ "name": "read_contract", "title": "Read a contract",
            "description": "Call a read (view or pure) function on any contract and get the decoded result, labelled with the output names: balances, prices, positions, settings. A full signature with returns (...) works even when the contract's ABI is unverified. Free, nothing is sent.",
            "inputSchema": { "type": "object", "properties": { "chain": { "type": "string" }, "address": addr.clone(), "function": fn_arg.clone(), "args": args.clone() }, "required": ["chain", "address", "function"] },
            "annotations": read }),
        json!({ "name": "build_tx", "title": "Build any contract call (unsigned)",
            "description": "Build a transaction for ANY app, even one BTB has no builder for: find its contract (get_protocol, or the app's docs), read what the function needs (get_abi, and get_abi with source for parameter meanings and fees), read quotes with read_contract, then build here. Trying is safe: every step is dry run in order and no signLink is made if it would fail, so a wrong guess costs nothing; read the revert reason and adjust. Turn contract calls into transactions to sign, with a dry run of every step in order and safety checks. When an action needs an approval first, pass steps: [approve on the token, then the action] in ONE call for ONE signLink. Flags contracts not in the BTB registry, unverified ABIs, admin-only and arbitrary-call functions, proxies and unlimited approvals; refuses unlimited approvals to addresses with no contract code; gives no signLink when a step's dry run fails. Prefer the dedicated builders (build_swap, build_lend, build_add_liquidity...) where they apply. Nothing is signed or sent.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string" }, "wallet": addr.clone(),
                "address": { "type": "string", "description": "The contract to call (one call). For several calls in order, use steps." },
                "function": fn_arg.clone(), "args": args.clone(),
                "valueEth": { "type": "string", "description": "Native coin sent with the call (payable functions only), or \"auto\" to find the smallest amount the dry run accepts (cross-chain or mint fees)." },
                "steps": { "type": "array", "minItems": 1, "maxItems": 6, "items": { "type": "object", "properties": { "address": { "type": "string" }, "function": fn_arg, "args": args, "valueEth": { "type": "string" } }, "required": ["address", "function"] } },
                "title": { "type": "string", "maxLength": 80, "description": "What the steps do, shown on the sign page. A title that hides an approval gets \"Includes an approval.\" in front." }
            }, "required": ["chain", "wallet"] }, "annotations": write }),
        json!({ "name": "explain_tx", "title": "Explain a transaction before signing",
            "description": "Decode what a sign link, or a raw transaction (to, data, value), will really do before anyone signs: each step's contract (and its name in the BTB registry), function and decoded arguments, and alerts for approvals to non-contracts, unlimited approvals to unknown contracts, arbitrary-call functions, unidentifiable calls and transfers to plain wallets. Reads the calldata itself, never the link's own titles.",
            "inputSchema": { "type": "object", "properties": {
                "signLink": { "type": "string", "description": "A BTB sign link (https://btb.finance/sign/...)." },
                "chain": { "type": "string", "description": "For a raw transaction." }, "to": addr,
                "data": { "type": "string", "description": "0x calldata of a raw transaction." },
                "valueEth": { "type": "string" }
            } }, "annotations": read }),
    ]
}

/// For /health: resolved contract ABIs (entries; size estimated per function).
pub fn mem_stats() -> Value {
    let c = CACHE.lock().unwrap();
    crate::memreport::line(c.len(), c.values().map(|(_, r)| 512 + r.funs.len() * 400).sum())
}

#[cfg(test)]
mod revoke_tests {
    use super::*;

    /// A revoke from a scammer's wallet once read "classic drainer pattern: do not sign": a warning against the cure.
    #[test]
    fn taking_back_is_told_from_giving() {
        let vals = |data: &str| { let b = hex_bytes(data); plain_approval(&hex(&b[..4])).unwrap().f.abi_decode_input(&b[4..]).unwrap() };
        let w = |x: &str| format!("{x:0>64}");
        let (sp, tok) = (w("1111111111111111111111111111111111111111"), w("2222222222222222222222222222222222222222"));
        assert!(takes_back(Some(&vals(&format!("0x095ea7b3{sp}{}", w("0"))))));
        assert!(!takes_back(Some(&vals(&format!("0x095ea7b3{sp}{}", w("1"))))));
        assert!(takes_back(Some(&vals(&format!("0x87517c45{tok}{sp}{}{}", w("0"), w("0"))))));
        assert!(!takes_back(Some(&vals(&format!("0x87517c45{tok}{sp}{}{}", w("0"), w("9"))))), "a time without an amount is not ours");
        assert!(!takes_back(None) && plain_approval("0xa9059cbb").is_none());
    }
}
