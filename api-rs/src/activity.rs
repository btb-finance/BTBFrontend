//! wallet_activity: what a wallet did lately, for "what changed in my wallet". Token and coin transfers in and out
//! on the main EVM chains (Alchemy's transfer index), newest first, priced, with airdropped spam hidden; Solana
//! wallets get their recent transactions.

use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::time::Duration;

const NETS: &[(i64, &str)] = &[(1, "eth-mainnet"), (8453, "base-mainnet"), (42161, "arb-mainnet"), (10, "opt-mainnet"), (137, "polygon-mainnet"), (56, "bnb-mainnet"), (130, "unichain-mainnet")];

fn spammy(sym: &str) -> bool {
    let s = sym.to_lowercase();
    !sym.is_ascii() || s.contains("visit") || s.contains(".com") || s.contains(".io") || s.contains("claim") || s.contains("http") || s.contains("reward") || s.len() > 20
}

async fn transfers(http: &reqwest::Client, key: &str, net: &str, wallet: &str, dir: &str) -> Vec<Value> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "alchemy_getAssetTransfers", "params": [{
        "fromBlock": "0x0", dir: wallet, "category": ["external", "erc20"], "withMetadata": true, "order": "desc", "maxCount": "0x28", "excludeZeroValue": true
    }] });
    let Ok(r) = http.post(format!("https://{net}.g.alchemy.com/v2/{key}")).json(&body).timeout(Duration::from_secs(12)).send().await else { return vec![] };
    let Ok(v) = r.json::<Value>().await else { return vec![] };
    v["result"]["transfers"].as_array().cloned().unwrap_or_default()
}

pub async fn wallet_activity(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?.trim().to_string();
    let days = opt_num(a, "days")?.unwrap_or(7.0).clamp(1.0, 365.0);
    let limit = opt_num(a, "limit")?.unwrap_or(30.0).clamp(1.0, 100.0) as usize;
    let since = chrono::Utc::now() - chrono::Duration::seconds((days * 86_400.0) as i64);
    if crate::solana::is_address(&wallet) {
        let r = crate::solana::rpc(http, "getSignaturesForAddress", json!([wallet, { "limit": limit }])).await.map_err(ToolError)?;
        let rows: Vec<Value> = r.as_array().into_iter().flatten()
            .filter(|s| s["blockTime"].as_i64().is_some_and(|t| t >= since.timestamp()))
            .map(|s| json!({ "time": s["blockTime"].as_i64().and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.to_rfc3339()), "signature": s["signature"], "ok": s["err"].is_null(), "memo": s["memo"], "link": format!("https://solscan.io/tx/{}", s["signature"].as_str().unwrap_or("")) }))
            .collect();
        return Ok(json!({ "wallet": wallet, "chain": "solana", "days": days, "transactions": rows, "note": "Recent Solana transactions; tx_status with chain solana gives one in detail." }));
    }
    if !(wallet.len() == 42 && wallet.starts_with("0x")) {
        return Err(bad("wallet must be a 0x address or a Solana address"));
    }
    let want = opt_str(a, "chain")?.and_then(|c| crate::lite::token_chain_id(&c));
    let Some(key) = crate::keys::get("ALCHEMY_KEY") else {
        return blockscout_activity(http, &wallet, want, since, days, limit).await;
    };
    let nets: Vec<&(i64, &str)> = NETS.iter().filter(|(c, _)| want.is_none_or(|w| w == *c)).collect();
    let per = futures::future::join_all(nets.iter().map(|(c, net)| {
        let (key, wallet) = (key.clone(), wallet.clone());
        async move {
            let (out, inc) = futures::join!(transfers(http, &key, net, &wallet, "fromAddress"), transfers(http, &key, net, &wallet, "toAddress"));
            (*c, out, inc)
        }
    }))
    .await;
    let mut rows: Vec<(String, Value)> = Vec::new();
    let mut hidden = 0usize;
    let mut price_keys = Vec::new();
    for (c, out, inc) in &per {
        for (list, dir) in [(out, "out"), (inc, "in")] {
            for t in list.iter() {
                let ts = t["metadata"]["blockTimestamp"].as_str().unwrap_or("").to_string();
                if chrono::DateTime::parse_from_rfc3339(&ts).map(|d| d < since).unwrap_or(true) {
                    continue;
                }
                let sym = t["asset"].as_str().unwrap_or("?").to_string();
                let token = t["rawContract"]["address"].as_str().map(|s| s.to_lowercase());
                if spammy(&sym) || t["value"].as_f64().is_some_and(|v| v < 1e-6) {
                    hidden += 1;
                    continue;
                }
                if let Some(tk) = &token {
                    price_keys.push((*c, tk.clone()));
                }
                rows.push((ts.clone(), json!({
                    "time": ts, "chain": crate::tokens::chain_name(*c), "chainId": c, "direction": dir,
                    "asset": sym, "token": token, "amount": t["value"], "counterparty": if dir == "out" { &t["to"] } else { &t["from"] },
                    "hash": t["hash"],
                })));
            }
        }
    }
    let prices = crate::portfolio::prices(http, &price_keys).await;
    let native = crate::portfolio::prices(http, &per.iter().filter_map(|(c, _, _)| crate::tokens::wrapped_native(*c).map(|w| (*c, w.to_string()))).collect::<Vec<_>>()).await;
    let (mut inflow, mut outflow) = (0.0, 0.0);
    for (_, r) in rows.iter_mut() {
        let c = r["chainId"].as_i64().unwrap_or(0);
        let px = match r["token"].as_str() {
            Some(t) => prices.get(&(c, t.to_string())).copied(),
            None => crate::tokens::wrapped_native(c).and_then(|w| native.get(&(c, w.to_string())).copied()),
        };
        if let (Some(p), Some(amt)) = (px, r["amount"].as_f64()) {
            let usd = (amt * p * 100.0).round() / 100.0;
            r["usd"] = json!(usd);
            if r["direction"] == "in" { inflow += usd } else { outflow += usd }
        } else if r["direction"] == "in" && r["token"].is_string() {
            r["note"] = json!("no market price: possibly an unasked airdrop; do not follow links in its name");
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let total = rows.len();
    Ok(json!({
        "wallet": wallet, "days": days, "chainsRead": nets.iter().map(|(c, _)| crate::tokens::chain_name(*c)).collect::<Vec<_>>(),
        "summary": { "transfers": total, "inUsd": (inflow * 100.0).round() / 100.0, "outUsd": (outflow * 100.0).round() / 100.0, "spamHidden": hidden },
        "transfers": rows.into_iter().take(limit).map(|(_, v)| v).collect::<Vec<_>>(),
        "note": "Token and coin transfers in and out, newest first. Swaps show as one transfer out and one in. Airdropped tokens with scam-like names are hidden. For today's holdings use wallet_overview.",
    }))
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "wallet_activity", "title": "What a wallet did lately",
        "description": "Recent activity of a wallet: token and coin transfers in and out on Ethereum, Base, Arbitrum, Optimism, Polygon, BNB Chain and Unichain over the last days (default 7), newest first, in USD, with totals in and out and scam airdrops hidden; or a Solana wallet's recent transactions. Answers \"what changed in my wallet\" and \"what did I do this week\".",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string" }, "chain": { "type": "string", "description": "Only this chain." },
            "days": { "type": "number", "description": "How far back. Default 7, at most 365." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
        }, "required": ["wallet"] }, "annotations": read })
}

/// Without Alchemy: Blockscout's token transfers on the chains its API key covers.
async fn blockscout_activity(http: &reqwest::Client, wallet: &str, want: Option<i64>, since: chrono::DateTime<chrono::Utc>, days: f64, limit: usize) -> Result<Value, ToolError> {
    let key = crate::keys::get("BLOCKSCOUT_API_KEY").ok_or_else(|| ToolError("Wallet history needs a transfer index (Alchemy or Blockscout), and neither is configured on this server.".into()))?;
    let chains: Vec<i64> = [1, 42161, 10, 4663, 130].into_iter().filter(|c| want.is_none_or(|w| w == *c)).collect();
    let pages = futures::future::join_all(chains.iter().map(|c| {
        let url = format!("https://api.blockscout.com/{c}/api/v2/addresses/{wallet}/token-transfers?apikey={key}");
        async move { (*c, crate::positions::blockscout_get(http, &url).await) }
    }))
    .await;
    let me = wallet.to_lowercase();
    let mut rows: Vec<(String, Value)> = Vec::new();
    let mut hidden = 0;
    for (c, v) in pages {
        for t in v.as_ref().and_then(|v| v["items"].as_array()).into_iter().flatten() {
            let ts = t["timestamp"].as_str().unwrap_or("").to_string();
            if chrono::DateTime::parse_from_rfc3339(&ts).map(|d| d < since).unwrap_or(true) {
                continue;
            }
            let dir = if t["from"]["hash"].as_str().is_some_and(|f| f.to_lowercase() == me) { "out" } else { "in" };
            let sym = t["token"]["symbol"].as_str().unwrap_or("?").to_string();
            let reputation_bad = t["token"]["reputation"].as_str().is_some_and(|r| r != "ok");
            let dec = t["total"]["decimals"].as_str().and_then(|d| d.parse::<usize>().ok()).unwrap_or(18);
            let amount = t["total"]["value"].as_str().map(|v| crate::lite::format_units(v, dec));
            // Look-alike tokens ("USDC" in other alphabets) and dust are address-poisoning spam, in either direction.
            let dust = amount.as_ref().and_then(|a| a.parse::<f64>().ok()).is_some_and(|a| a < 1e-6);
            if spammy(&sym) || reputation_bad || dust {
                hidden += 1;
                continue;
            }
            let usd = t["token"]["exchange_rate"].as_str().and_then(|r| r.parse::<f64>().ok()).zip(amount.as_ref().and_then(|a| a.parse::<f64>().ok())).map(|(r, a)| (r * a * 100.0).round() / 100.0);
            rows.push((ts.clone(), json!({ "time": ts, "chain": crate::tokens::chain_name(c), "chainId": c, "direction": dir, "asset": sym, "token": t["token"]["address_hash"].as_str().or(t["token"]["address"].as_str()), "amount": amount, "usd": usd, "counterparty": if dir == "out" { &t["to"]["hash"] } else { &t["from"]["hash"] }, "hash": t["transaction_hash"], "method": t["method"] })));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let inflow: f64 = rows.iter().filter(|r| r.1["direction"] == "in").filter_map(|r| r.1["usd"].as_f64()).sum();
    let outflow: f64 = rows.iter().filter(|r| r.1["direction"] == "out").filter_map(|r| r.1["usd"].as_f64()).sum();
    let total = rows.len();
    Ok(json!({
        "wallet": wallet, "days": days, "chainsRead": chains.iter().map(|c| crate::tokens::chain_name(*c)).collect::<Vec<_>>(),
        "summary": { "transfers": total, "inUsd": (inflow * 100.0).round() / 100.0, "outUsd": (outflow * 100.0).round() / 100.0, "spamHidden": hidden },
        "transfers": rows.into_iter().take(limit).map(|(_, v)| v).collect::<Vec<_>>(),
        "note": "Token transfers in and out, newest first (Blockscout). Look-alike tokens and dust transfers (address poisoning: never copy an address from history) are hidden. Base, Polygon and BNB Chain need the Alchemy index, which this server does not have.",
    }))
}
