//! `build_revoke`: takes back what apps may spend, many at once. One chain at a time, because a signature (and a Safe)
//! belongs to one chain. Each approval is read again first, so nothing that is already 0 costs gas, and a token that
//! refuses is left out and named: one bad token never stops the rest.

use crate::builders::{flow, is_addr, tx_out, wallet_arg, Call};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};

/// Approvals in one signature: enough for a long list, and well inside a block on every chain.
pub const MOST: usize = 40;
/// Tokens that refuse and are left out before we stop looking for more.
const REFUSALS: usize = 6;

#[derive(Clone, Debug, PartialEq)]
struct One {
    token: String,
    spender: String,
    /// Set when the approval is kept inside Permit2, not on the token.
    permit2: Option<String>,
}

impl One {
    /// "token:spender" or "token:spender:permit2", or the same as an object, or a row of wallet_approvals.
    fn read(v: &Value, chain: i64) -> Result<One, ToolError> {
        let (t, s, p) = match v {
            Value::String(x) => {
                let mut i = x.split(':').map(|y| y.trim().to_lowercase());
                (i.next().unwrap_or_default(), i.next().unwrap_or_default(), i.next())
            }
            _ => {
                let g = |a: &str, b: &str| v[a].as_str().or_else(|| v[b].as_str()).map(|y| y.trim().to_lowercase());
                (g("token", "tokenAddress").filter(|x| is_addr(x)).or_else(|| g("tokenAddress", "token")).unwrap_or_default(), g("spender", "spenderAddress").unwrap_or_default(), g("permit2", "permit2Address"))
            }
        };
        if !is_addr(&t) || !is_addr(&s) { return Err(bad("each approval is \"token:spender\" with both full 0x addresses, as wallet_approvals gives them")); }
        // Only the real Permit2: any other address here would be a call to a contract the caller chose.
        if let Some(p) = &p && !crate::security::permit2s(chain).iter().any(|k| k.eq_ignore_ascii_case(p)) { return Err(bad("the third part must be Permit2's own address on this chain")); }
        Ok(One { token: t, spender: s, permit2: p })
    }

    fn word(a: &str) -> String {
        format!("{:0>64}", a.trim_start_matches("0x"))
    }

    /// The question "how much may it still spend": (contract, data).
    fn ask(&self, wallet: &str) -> (String, Vec<u8>) {
        let w = Self::word(&wallet.to_lowercase());
        match &self.permit2 {
            Some(p) => (p.clone(), crate::launchpads::unhex(&format!("0x927da105{w}{}{}", Self::word(&self.token), Self::word(&self.spender)))),
            None => (self.token.clone(), crate::launchpads::unhex(&format!("0xdd62ed3e{w}{}", Self::word(&self.spender)))),
        }
    }

    fn call(&self, symbol: &str, who: &str) -> Call {
        let (to, data) = match &self.permit2 {
            Some(p) => (p.clone(), crate::security::revoke_inner(&self.token, &self.spender)),
            None => (self.token.clone(), format!("0x095ea7b3{}{}", Self::word(&self.spender), "0".repeat(64))),
        };
        Call { to, data, value: 0, gas: None, label: format!("Stop {who} from spending {symbol}") }
    }
}

fn list(v: Option<&Value>, chain: i64) -> Result<Vec<One>, ToolError> {
    let l: Vec<Value> = match v {
        Some(Value::Array(l)) => l.clone(),
        Some(Value::String(s)) => s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(|x| json!(x)).collect(),
        _ => vec![],
    };
    let mut out: Vec<One> = vec![];
    for x in &l {
        let o = One::read(x, chain)?;
        if !out.contains(&o) { out.push(o); }
    }
    Ok(out)
}

pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required: one signature works on one chain"))?;
    let chain = crate::lite::rpc_chain_id(&chain_in).or_else(|| crate::lite::token_chain_id(&chain_in)).ok_or_else(|| bad("BTB does not know this chain"))?;
    let wallet = wallet_arg(a)?;
    let name = crate::portfolio::chain_label(chain);
    let all = matches!(a.get("all"), Some(Value::Bool(true))) || a.get("all").and_then(Value::as_str) == Some("true");
    let mut asked = if all {
        let q = Map::from_iter([("wallet".to_string(), json!(wallet)), ("chain".to_string(), json!(chain.to_string()))]);
        list(crate::security::wallet_approvals(&q, http).await?.get("approvals"), chain)?
    } else {
        list(a.get("approvals"), chain)?
    };
    if asked.is_empty() {
        return Err(if all { ToolError(format!("No app can spend this wallet's tokens on {name}.")) } else { bad("approvals is required: a list of \"token:spender\", or all: true for every one on this chain") });
    }
    let over = asked.len().saturating_sub(MOST);
    asked.truncate(MOST);

    // Read each one again: 0 already is left out. One that could not be read stays in, the dry run tells.
    let now = crate::positions::mc(http, chain, &asked.iter().map(|o| o.ask(&wallet)).collect::<Vec<_>>()).await;
    let total = asked.len();
    let open: Vec<One> = asked.into_iter().zip(now).filter(|(_, b)| b.as_ref().is_none_or(|b| b.len() < 32 || b[..32].iter().any(|x| *x != 0))).map(|(o, _)| o).collect();
    let done = total - open.len();
    if open.is_empty() {
        return Err(ToolError("These are revoked already. Nothing is left to sign.".into()));
    }
    // What a token allows every wallet in its own code cannot be taken back: a revoke there only costs gas.
    let fixed = crate::security::built_in(http, chain, &open.iter().filter(|o| o.permit2.is_none()).map(|o| (o.token.clone(), o.spender.clone())).collect::<Vec<_>>()).await;
    let (stuck, open): (Vec<One>, Vec<One>) = open.into_iter().partition(|o| o.permit2.is_none() && fixed.contains(&(o.token.clone(), o.spender.clone())));
    if open.is_empty() {
        return Err(ToolError("The token allows this app for every wallet, in its own code. Nobody can revoke it.".into()));
    }
    let tokens: Vec<String> = open.iter().map(|o| o.token.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let meta = crate::positions::token_meta(http, chain, &tokens).await;
    let known = crate::security::spender_names(chain);
    let mut calls: Vec<Call> = open.iter().map(|o| {
        let sym = meta.get(&o.token).map_or("a token", |m| m.0.as_str());
        let who = known.get(&o.spender).cloned().unwrap_or_else(|| format!("{}...{}", &o.spender[..6], &o.spender[38..]));
        o.call(&crate::outcome::name(sym), &who)
    }).collect();

    // A token may refuse to change an approval (paused, or made to trap). It is left out, and the rest goes on.
    let mut refused: Vec<String> = vec![];
    while refused.len() < REFUSALS && !calls.is_empty() {
        let steps: Vec<crate::sim::Step> = calls.iter().map(|c| crate::sim::Step { to: &c.to, data: &c.data, value: 0 }).collect();
        let Some(i) = crate::sim::run(http, chain, &wallet, &steps).await.and_then(|(s, _)| s.iter().position(|x| x["status"] == "reverted")) else { break };
        refused.push(calls.remove(i).label);
    }
    if calls.is_empty() {
        return Err(ToolError("The token refuses to change this approval, so it cannot be revoked.".into()));
    }
    let n = calls.len();
    let title = if n == 1 { calls[0].label.clone() } else { format!("Revoke {n} approvals on {name}") };
    let mut warnings = vec![];
    if !refused.is_empty() { warnings.push(format!("Left out, because the token refuses it: {}.", refused.join(", "))); }
    if !stuck.is_empty() { warnings.push(format!("{} left out: the token allows that app for every wallet, so it cannot be revoked.", stuck.len())); }
    if over > 0 { warnings.push(format!("{over} more are left for the next signature: one holds up to {MOST}.")); }
    let r = json!({
        "chainId": chain, "wallet": wallet, "action": "revoke", "revokes": n, "alreadyRevoked": done, "refused": refused, "builtInByToken": stuck.iter().map(|o| format!("{}:{}", o.token, o.spender)).collect::<Vec<_>>(), "leftForNext": over, "warnings": warnings,
        "simulation": flow(http, chain, &wallet, &calls).await, "transactions": tx_out(&calls, chain, &wallet), "noXp": true,
        "notes": ["No token leaves the wallet. The apps ask for permission again when they are used next.", "Nothing was signed or sent."],
    });
    let sims: Vec<Option<Value>> = vec![Some(r["simulation"].clone()); n];
    Ok(crate::signlink::with_sign_link(r, &title, &wallet, &sims, None))
}

pub fn definition(write: &Value) -> Value {
    json!({
        "name": "build_revoke", "title": "Revoke many token approvals at once (unsigned)",
        "description": format!("Take back what apps may spend from a wallet: up to {MOST} approvals on one chain in one sign link. A Safe or a wallet that can batch signs once, other wallets confirm each in turn. Approvals that are 0 already are skipped, and a token that refuses is left out and named. Get the list from wallet_approvals, then call this once for each chain. Permit2 approvals work too."),
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string", "description": "Chain name or id. One chain for each call." },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The wallet or Safe that gave the approvals." },
            "approvals": { "type": "array", "items": { "type": "string" }, "maxItems": 200, "description": "\"token:spender\" for each, with full addresses. For one kept inside Permit2: \"token:spender:permit2Address\"." },
            "all": { "type": "boolean", "description": "Every approval found on this chain, instead of a list." }
        }, "required": ["chain", "wallet"] },
        "annotations": write.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
    const S: &str = "0x1111111111111111111111111111111111111111";
    const W: &str = "0x2222222222222222222222222222222222222222";
    const P2: &str = "0x000000000022d473030f116ddee9f6b43ac78ba3";

    #[test]
    fn reads_every_way_to_name_an_approval() {
        let plain = One { token: T.into(), spender: S.into(), permit2: None };
        let l = list(Some(&json!([format!("{T}:{S}"), { "tokenAddress": T, "token": "USDC", "spenderAddress": S }, { "token": T.to_uppercase().replacen("0X", "0x", 1), "spender": S }])), 8453).map_err(|e| e.0).unwrap();
        assert_eq!(l, vec![plain.clone()], "the same one three times is one");
        let inner = list(Some(&json!(format!("{T}:{S}:{P2},{T}:{S}"))), 8453).map_err(|e| e.0).unwrap();
        assert_eq!(inner, vec![One { permit2: Some(P2.into()), ..plain.clone() }, plain]);
        assert!(list(Some(&json!([format!("{T}:0x12")])), 8453).is_err());
        assert!(list(Some(&json!([format!("{T}:{S}:{W}")])), 8453).is_err(), "only the real Permit2 is called");
    }

    /// Every call sets to 0 and can do nothing else.
    #[test]
    fn a_revoke_only_ever_sets_zero() {
        let c = One { token: T.into(), spender: S.into(), permit2: None }.call("USDC", "Some app");
        assert_eq!((c.to.as_str(), c.value, c.data.len()), (T, 0, 138));
        assert!(c.data.starts_with("0x095ea7b3") && c.data.ends_with(&"0".repeat(64)) && c.data.contains(&S[2..]));
        let c = One { token: T.into(), spender: S.into(), permit2: Some(P2.into()) }.call("USDC", "Some app");
        assert_eq!((c.to.as_str(), c.data.len()), (P2, 10 + 4 * 64));
        assert!(c.data.starts_with("0x87517c45") && c.data.ends_with(&"0".repeat(128)));
    }
}
