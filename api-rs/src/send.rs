//! `build_send`: a token or the chain's own coin to another address. The whole recipient is shown, screened, and looked at
//! on chain first: money sent to a wrong address does not come back.

use crate::builders::{approve_data, balance_of, decimals, flow, is_addr, native_balance, parse_units, symbol, tx_out, units, wallet_arg, Call};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};

/// The coin left behind by "max", so the wallet can still pay for gas.
fn keep_for_gas(chain: i64) -> u128 {
    match chain { 1 => 2_000_000_000_000_000, 56 => 500_000_000_000_000, 137 => 50_000_000_000_000_000, _ => 100_000_000_000_000 }
}

/// What the recipient is, from its code: a plain wallet has none, or only a delegation (EIP-7702).
pub(crate) fn is_contract(code: &str) -> bool {
    let c = code.trim_start_matches("0x");
    !c.is_empty() && !c.starts_with("ef0100")
}

fn recipient_warnings(to: &str, contract: bool, gas: u128, sending_coin: bool, coin: &str) -> Vec<String> {
    let mut w = vec![format!("The money goes to {to}. A transfer cannot be undone: check every character of that address.")];
    if contract {
        w.push("The recipient is a contract, not a plain wallet. Many contracts cannot give tokens back: send only if its owner told you to.".into());
    } else if gas == 0 && !sending_coin {
        w.push(format!("The recipient holds no {coin} on this chain, so it cannot move these tokens until it gets some for gas."));
    }
    w
}

/// What the form needs before anything is typed: the symbol, what the wallet holds, and the most it can send (the chain's
/// own coin keeps some back for gas). `token` is an address or "native".
pub async fn balance(http: &reqwest::Client, chain: i64, token: &str, wallet: Option<&str>) -> Result<(String, String, String), ToolError> {
    if token == "native" {
        let held = match wallet { Some(w) => native_balance(http, chain, w).await, None => 0 };
        return Ok((crate::swap::native_symbol(chain).into(), units(held, 18), units(held.saturating_sub(keep_for_gas(chain)), 18)));
    }
    let (sym, dec, held) = futures::join!(symbol(http, chain, token), decimals(http, chain, token), async { match wallet { Some(w) => balance_of(http, chain, token, w).await, None => Ok(0) } });
    let held = units(held?, dec?);
    Ok((sym, held.clone(), held))
}

pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = crate::lite::rpc_chain_id(&chain_in).or_else(|| crate::lite::token_chain_id(&chain_in)).ok_or_else(|| bad("BTB does not know this chain"))?;
    let wallet = wallet_arg(a)?;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required: a symbol, a token address, or \"ETH\" for the chain's own coin"))?;
    let mut to = opt_str(a, "to")?.or(opt_str(a, "recipient")?).ok_or_else(|| bad("to is required: the address that receives it"))?.trim().to_string();
    let mut name = None;
    if to.to_lowercase().ends_with(".eth") {
        let r = crate::intel::resolve_name(&Map::from_iter([("name".to_string(), json!(to))]), http).await?;
        let addr = r["address"].as_str().ok_or_else(|| bad(format!("{to} does not resolve to an address on ENS")))?;
        name = Some(std::mem::replace(&mut to, addr.to_string()));
    }
    if !is_addr(&to) {
        return Err(bad("to must be a full 0x address (42 characters) or an ENS name"));
    }
    if crate::screen::burn(&to) {
        return Err(ToolError("That is a burn address: anything sent there is gone for good. BTB does not build that.".into()));
    }
    if to.eq_ignore_ascii_case(&wallet) {
        return Err(ToolError("The recipient is the sending wallet itself.".into()));
    }
    let coin = crate::swap::native_symbol(chain);
    let token = crate::swap::resolve_token(http, ctx.tokens, &token_in, &chain_in).await?;
    let native = !is_addr(&token) || token.to_lowercase() == "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    if to.eq_ignore_ascii_case(&token) {
        return Err(ToolError("The recipient is the token's own contract: tokens sent there are lost.".into()));
    }
    let (sym, dec, held) = if native {
        (coin.to_string(), 18, native_balance(http, chain, &wallet).await)
    } else {
        let (s, d, b) = futures::join!(symbol(http, chain, &token), decimals(http, chain, &token), balance_of(http, chain, &token, &wallet));
        (s, d?, b?)
    };
    let amount_in = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required: a number, or \"max\""))?;
    let raw = if amount_in.trim().eq_ignore_ascii_case("max") {
        if native { held.saturating_sub(keep_for_gas(chain)) } else { held }
    } else if crate::builders::is_decimal(&amount_in) {
        parse_units(&amount_in, dec)?
    } else {
        return Err(bad("amount must be a plain number such as \"14.2\", or \"max\""));
    };
    if raw == 0 {
        return Err(ToolError(if held == 0 { format!("The wallet holds no {sym} on this chain.") } else { "There is nothing to send at that amount.".into() }));
    }
    let amount = units(raw, dec);
    let ask = Map::from_iter([("address".to_string(), json!(to))]);
    let code = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getCode", "params": [to, "latest"] });
    let (screen, code, gas, before) = futures::join!(crate::screen::address_screen(&ask, http), crate::rpcpool::post(http, chain, &code, std::time::Duration::from_secs(10)), native_balance(http, chain, &to), crate::plan::sent_before(http, chain, &wallet, &to));
    let screened = match &screen {
        Ok(s) if s["sanctioned"] == true || s["knownScam"] == true => return Err(ToolError(format!("Refused: {to} is on a list of {} addresses. BTB does not build a transfer to it.", if s["sanctioned"] == true { "sanctioned" } else { "known scam" }))),
        Ok(_) => "No match on the sanctions and scam lists",
        Err(_) => "The sanctions and scam lists could not be read",
    };
    let contract = code.ok().and_then(|v| v["result"].as_str().map(is_contract));
    if contract == Some(true) && symbol(http, chain, &to).await != "?" {
        return Err(ToolError(format!("{to} is a token's contract, not a wallet: anything sent there is lost. BTB does not build that.")));
    }
    let mut warnings = recipient_warnings(&to, contract == Some(true), gas, native, coin);
    warnings.extend(crate::plan::first_time(before));
    if screen.is_err() {
        warnings.push("The recipient could not be checked against the sanctions and scam lists right now.".into());
    }
    let call = if native {
        Call { to: to.clone(), data: "0x".into(), value: raw, gas: None, label: format!("Send {amount} {sym} to {to}") }
    } else {
        // transfer(address,uint256): the same two words as approve, another selector.
        Call { to: token.clone(), data: approve_data(&to, raw).replacen("0x095ea7b3", "0xa9059cbb", 1), value: 0, gas: None, label: format!("Send {amount} {sym} to {to}") }
    };
    let ok = held >= raw;
    let sim = if ok { flow(http, chain, &wallet, std::slice::from_ref(&call)).await } else { json!({ "status": "skipped", "reason": format!("The wallet holds {} {sym}, less than {amount}.", units(held, dec)) }) };
    let mut r = json!({
        "chainId": chain, "wallet": wallet, "action": "send", "token": { "symbol": sym, "address": if native { "native".to_string() } else { token.to_lowercase() } }, "amount": amount,
        "recipient": to, "recipientName": name, "recipientIsContract": contract, "sentBefore": before, "recipientScreen": screened,
        "balanceOk": ok, "balanceIn": units(held, dec), "warnings": warnings, "simulation": sim, "transactions": tx_out(&[call], chain, &wallet), "noXp": true,
        "notes": ["Read the whole recipient address back to the person before they sign.", "Nothing was signed or sent."],
    });
    if !ok {
        r["signLinkWithheld"] = r["simulation"]["reason"].clone();
        return Ok(r);
    }
    let sims = [Some(r["simulation"].clone())];
    Ok(crate::signlink::with_sign_link(r, &format!("Send {amount} {sym}"), &wallet, &sims, None))
}

pub fn definitions(write: &Value) -> Vec<Value> {
    vec![json!({
        "name": "build_send", "title": "Send a token (unsigned)",
        "description": "Send a token or the chain's own coin to another address, as one dry run step with a sign link. Shows the whole recipient address, screens it against the sanctions and scam lists, and warns when it is a contract or holds no gas coin. Read the address back to the person before they sign.",
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string", "description": "Chain name or id." },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The wallet that sends." },
            "token": { "type": "string", "description": "Symbol, token address, or \"ETH\" for the chain's own coin." },
            "amount": { "type": "string", "description": "Whole units, e.g. \"14.2\", or \"max\" (for the coin, all but a little for gas)." },
            "to": { "type": "string", "description": "The full 0x address that receives it, or an ENS name." }
        }, "required": ["chain", "wallet", "token", "amount", "to"] },
        "annotations": write.clone(),
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_address_is_shown_and_contracts_are_called_out() {
        let to = "0x00000000000000000000000000000000000000Ab";
        let w = recipient_warnings(to, true, 0, false, "ETH");
        assert!(w[0].contains(to) && w[1].contains("contract") && w.len() == 2);
        assert!(recipient_warnings(to, false, 0, false, "ETH")[1].contains("holds no ETH"));
        assert_eq!(recipient_warnings(to, false, 5, false, "ETH").len(), 1);
        // Sending the coin itself brings the gas along.
        assert_eq!(recipient_warnings(to, false, 0, true, "ETH").len(), 1);
    }

    #[test]
    fn a_delegated_wallet_is_not_a_contract() {
        assert!(!is_contract("0x") && !is_contract("0xef01001234") && is_contract("0x6080"));
    }
}
