//! Sign links (opened on this server's /sign page), in the same format as src/lib/signLink.ts so old links keep working and the other
//! way round: the plan as gzip JSON in base64url, sealed with HMAC-SHA256 under sha256("btb-sign-link:" + secret).
//! Also sign_status: which steps of a link were signed, each checked on chain.

use base64::Engine;
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

pub const TTL_MS: i64 = 15 * 60_000;
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

fn key() -> Option<[u8; 32]> {
    let secret = std::env::var("SIGN_LINK_SECRET").or_else(|_| std::env::var("BTB_API_SECRET")).ok()?;
    Some(Sha256::digest(format!("btb-sign-link:{secret}").as_bytes()).into())
}

/// The sign page for a sign link on this server's web app: /sign/{plan}.{sig} (PUBLIC_URL, default the Flux address).
pub fn web_link(sign_link: &str) -> Option<String> {
    Some(page_url(token_of(sign_link)))
}

/// Where sign links open: this server's sign page (PUBLIC_URL, default mcp.btb.finance).
pub fn page_url(token: &str) -> String {
    let base = std::env::var("PUBLIC_URL").unwrap_or_else(|_| "https://mcp.btb.finance".into());
    format!("{}/sign/{token}", base.trim_end_matches('/'))
}

/// Scannable SVG QR code for a sign link so users on desktop can scan and sign on mobile.
pub fn qr_url(token: &str) -> String {
    let base = std::env::var("PUBLIC_URL").unwrap_or_else(|_| "https://mcp.btb.finance".into());
    format!("{}/sign/{token}/qr.svg", base.trim_end_matches('/'))
}

/// The sealed token in any form of link: .../sign/{token}, ...#{token}, or the token itself.
pub fn token_of(link: &str) -> &str {
    let l = link.trim();
    let l = l.split_once('#').map(|x| x.1).unwrap_or(l);
    let l = l.rsplit_once("/sign/").map(|x| x.1).unwrap_or(l);
    l.split(['?', '&']).next().unwrap_or(l)
}

fn mac(k: &[u8; 32], body: &str) -> String {
    let mut m = <Hmac<Sha256>>::new_from_slice(k).expect("hmac key");
    m.update(body.as_bytes());
    B64.encode(m.finalize().into_bytes())
}

/// What the person pays BTB and others for this, in words, from a build result.
fn fee_line(r: &Value) -> Option<String> {
    let q = &r["quote"];
    if let Some(p) = q["btbFeePct"].as_f64() {
        let mut s = if p > 0.0 { format!("{}% BTB fee, already taken from what you get", crate::pools::num_text(p)) } else { "No BTB fee".to_string() };
        if let Some(f) = q["feesUsd"].as_f64().filter(|f| *f > 0.0) {
            s.push_str(&format!("; bridge fees about ${}", crate::pools::num_text((f * 100.0).round() / 100.0)));
        }
        if let Some(m) = q["minReceived"].as_str().or(q["receiveAtLeast"].as_str()) {
            s.push_str(&format!("; at least {m} guaranteed{}", q["symbolOut"].as_str().map(|x| format!(" {x}")).unwrap_or_default()));
        }
        return Some(s);
    }
    if let Some(f) = r["fee"].as_str() {
        return Some(format!("{f} kept by the contract"));
    }
    r["btbFee"].as_str().map(String::from)
}

/// A sign link (this server's /sign page) for these steps and its id, or None when this server has no secret.
pub fn seal_with_fee(title: &str, chain_id: i64, wallet: &str, steps: Vec<Value>, fee: Option<&str>) -> Option<(String, String)> {
    let k = key()?;
    if steps.is_empty() {
        return None;
    }
    let mut idb = [0u8; 12];
    getrandom::fill(&mut idb).ok()?;
    let id: String = idb.iter().map(|b| format!("{b:02x}")).collect();
    let exp = chrono::Utc::now().timestamp_millis() + TTL_MS;
    // Same field order as the TypeScript plan: v, title, chainId, wallet, steps, exp, id.
    let mut plan = json!({ "v": 1, "title": title, "chainId": chain_id, "wallet": wallet, "steps": steps, "exp": exp, "id": id });
    if let Some(f) = fee {
        plan["fee"] = json!(f);
    }
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(serde_json::to_string(&plan).ok()?.as_bytes()).ok()?;
    let body = B64.encode(gz.finish().ok()?);
    let sig = mac(&k, &body);
    Some((page_url(&format!("{body}.{sig}")), id))
}

/// A Solana sign link: each step names the BTB tool and arguments the page calls to build a fresh transaction when
/// the person signs (Solana transactions expire about a minute after they are built, links last 15 minutes).
pub fn seal_solana(title: &str, wallet: &str, steps: Vec<Value>) -> Option<(String, String)> {
    let k = key()?;
    let mut idb = [0u8; 12];
    getrandom::fill(&mut idb).ok()?;
    let id: String = idb.iter().map(|b| format!("{b:02x}")).collect();
    let exp = chrono::Utc::now().timestamp_millis() + TTL_MS;
    let plan = json!({ "v": 1, "title": title, "chainId": 0, "vm": "solana", "wallet": wallet, "steps": steps, "exp": exp, "id": id });
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(serde_json::to_string(&plan).ok()?.as_bytes()).ok()?;
    let body = B64.encode(gz.finish().ok()?);
    let sig = mac(&k, &body);
    Some((page_url(&format!("{body}.{sig}")), id))
}

/// Adds signLink to a Solana build result: one step that rebuilds with `tool` and `args` at signing time.
/// Withholds the link if the simulation reverted, matching EVM signing safety.
pub fn with_solana_sign_link(mut r: Value, title: &str, wallet: &str, label: &str, tool: &str, args: Value) -> Value {
    if r["simulation"]["status"].as_str() == Some("reverted") {
        r["signLinkWithheld"] = json!("The dry run reverted, so no sign link was made. Fix the issue shown in simulation first.");
        return r;
    }
    let step = json!({ "label": label, "to": "", "data": "", "value": "0", "solana": { "tool": tool, "args": args } });
    if let Some((url, _)) = seal_solana(title, wallet, vec![step]) {
        r["webLink"] = json!(web_link(&url));
        r["signLink"] = json!(url);
        r["signQrUrl"] = json!(qr_url(token_of(&url)));
        r["signLinkNote"] = json!("For a person: give them this clickable signLink AND show a scannable QR code so they can scan and sign on mobile (render signQrUrl as an image `![Scan to sign](signQrUrl)`, or generate a QR code for signLink if your client blocks external images). It opens BTB's sign page, where they connect a Solana wallet (Phantom, Solflare, Backpack), and it builds a fresh transaction when they sign. Valid 15 minutes, only for this wallet. Afterwards, sign_status with this link tells you whether it confirmed.");
    }
    r
}

pub enum Opened {
    Ok(Value),
    Invalid,
    Unavailable,
}

/// The plan inside a link (expired ones too: sign_status checks what was signed after the fact).
pub fn open(link: &str) -> Opened {
    let Some(k) = key() else { return Opened::Unavailable };
    let token = token_of(link);
    let Some((body, sig)) = token.split_once('.') else { return Opened::Invalid };
    if body.is_empty() || body.len() > 60_000 {
        return Opened::Invalid;
    }
    let mut m = <Hmac<Sha256>>::new_from_slice(&k).expect("hmac key");
    m.update(body.as_bytes());
    let Ok(sig_bytes) = B64.decode(sig) else { return Opened::Invalid };
    if m.verify_slice(&sig_bytes).is_err() {
        return Opened::Invalid;
    }
    let plan = B64.decode(body).ok().and_then(|z| {
        let mut s = String::new();
        GzDecoder::new(&z[..]).read_to_string(&mut s).ok()?;
        serde_json::from_str::<Value>(&s).ok()
    });
    match plan {
        Some(p) if p["v"] == json!(1) && p["steps"].is_array() => Opened::Ok(p),
        _ => Opened::Invalid,
    }
}

/// Adds signLink and signLinkNote to a build result (src/lib/mcp/server.ts withSignLink). `sims` holds each step's dry
/// run, or None; `swap` is attached to the last step so the sign page can refresh the quote.
pub fn with_sign_link(mut r: Value, title: &str, wallet: &str, sims: &[Option<Value>], swap: Option<Value>) -> Value {
    // Every build result says what will change, in one fixed shape (src/preview.rs).
    r["preview"] = crate::preview::build(&r, title);
    let chain_id = r["chainId"].as_i64().unwrap_or(0);
    let txs = r["transactions"].as_array().cloned().unwrap_or_default();
    let n = txs.len();
    let built_at = chrono::Utc::now().timestamp_millis();
    let steps: Vec<Value> = txs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut s = Map::new();
            for k in ["label", "to", "data", "value"] {
                s.insert(k.into(), t[k].clone());
            }
            match sims.get(i).and_then(|x| x.as_ref()) {
                Some(sim) => {
                    let status = sim["status"].as_str().unwrap_or("");
                    // A later step that reverts only because an earlier approval is not on chain yet is expected.
                    let waits = status == "skipped";
                    s.insert("dryRun".into(), json!(if status == "passed" { "passed" } else if waits { "after-previous" } else { status }));
                    if let Some(reason) = sim.get("reason").filter(|x| !x.is_null()) {
                        s.insert("dryRunNote".into(), reason.clone());
                    }
                }
                None => {
                    s.insert("dryRun".into(), json!("none"));
                }
            }
            if let (Some(sw), true) = (&swap, i + 1 == n) {
                s.insert("swap".into(), sw.clone());
                s.insert("builtAt".into(), json!(built_at));
            }
            Value::Object(s)
        })
        .collect();
    // Never hand out a link for a transaction that the dry run says will fail.
    if let Some(bad) = steps.iter().find(|s| s["dryRun"] == "reverted") {
        let why = bad["dryRunNote"].as_str().unwrap_or("no reason given");
        r["signLink"] = Value::Null;
        r["signLinkWithheld"] = json!(format!("No sign link: the dry run of \"{}\" fails ({why}). Fix that first (balance, collateral, debt, amount) and build again.", bad["label"].as_str().unwrap_or("this step")));
        return r;
    }
    // The fee line the sign page shows, from what the builder reported.
    let fee = fee_line(&r);
    // A generic contract call (build_tx) earns no XP: anyone could build any call. Everything else BTB builds does.
    let xp = r.as_object_mut().and_then(|o| o.remove("noXp")).is_none();
    let last = steps.last().map(|s| (s["to"].as_str().unwrap_or("").to_string(), s["data"].as_str().unwrap_or("0x").to_string()));
    if let Some((url, id)) = seal_with_fee(title, chain_id, wallet, steps, fee.as_deref()) {
        if let (true, Some((to, data))) = (xp, &last) {
            crate::rewards::built(&id, chain_id, wallet, to, data, title);
        }
        r["webLink"] = json!(web_link(&url));
        r["signLink"] = json!(url);
        r["signQrUrl"] = json!(qr_url(token_of(&url)));
        r["signLinkNote"] = json!("For a person: give them this clickable signLink AND show a scannable QR code so they can scan and sign on mobile (render signQrUrl as an image `![Scan to sign](signQrUrl)`, or generate a QR code for signLink if your client blocks external images). It opens BTB's sign page with these steps to sign in their own wallet, in order, each dry run again when it opens. Valid 15 minutes, only for this wallet; a Safe (multisig) can queue it in the Safe and sign later. Afterwards, sign_status with this link tells you what they signed; no need to ask them for hashes.");
    }
    r
}

pub type Signed = std::sync::Mutex<std::collections::HashMap<String, Vec<(u32, String, i64)>>>;

pub async fn sign_status(a: &Map<String, Value>, http: &reqwest::Client, catalog: &crate::txstatus::Catalog, signed: &Signed) -> Result<Value, crate::tools::ToolError> {
    use crate::tools::ToolError;
    let link = crate::tools::opt_str(a, "signLink")?.ok_or_else(|| crate::tools::bad("signLink is required"))?;
    let plan = match open(&link) {
        Opened::Ok(p) => p,
        Opened::Invalid => return Err(ToolError("That is not a sign link BTB made (or it was changed).".into())),
        Opened::Unavailable => return Err(ToolError("Sign links are not available on this server.".into())),
    };
    let Some(id) = plan["id"].as_str().map(String::from) else {
        return Err(ToolError("This link was made before sign tracking existed: ask the person for the transaction hash and use tx_status.".into()));
    };
    let reported = signed.lock().ok().and_then(|m| m.get(&id.to_lowercase()).cloned()).unwrap_or_default();
    let wallet = plan["wallet"].as_str().unwrap_or("").to_lowercase();
    let chain_id = plan["chainId"].as_i64().unwrap_or(0);
    let solana = plan["vm"] == json!("solana");
    // A Safe transaction (step 0: the whole link as one batch, or one per step): followed in the Safe's queue.
    let safe_all = reported.iter().find(|r| r.0 == 0 && r.1.starts_with("safe:")).map(|r| r.1.trim_start_matches("safe:").to_string());
    let mut steps = Vec::new();
    for (i, s) in plan["steps"].as_array().cloned().unwrap_or_default().iter().enumerate() {
        let n = (i + 1) as u32;
        let label = s["label"].clone();
        let safe_hash = safe_all.clone().or_else(|| reported.iter().find(|r| r.0 == n && r.1.starts_with("safe:")).map(|r| r.1.trim_start_matches("safe:").to_string()));
        if let Some(h) = safe_hash {
            let st = crate::safe::status(http, chain_id, &h).await;
            let status = match st["status"].as_str() { Some("executed") => "confirmed", Some(x) => x, None => "unknown" };
            steps.push(json!({ "step": n, "label": label, "status": status, "safe": st, "hash": st["transactionHash"], "link": st["link"] }));
            continue;
        }
        let Some(hash) = reported.iter().find(|r| r.0 == n).map(|r| r.1.clone()) else {
            steps.push(json!({ "step": n, "label": label, "status": "not_signed_yet" }));
            continue;
        };
        if solana {
            let wallet_raw = plan["wallet"].as_str().unwrap_or("");
            steps.push(match crate::solana::signature_status(http, &hash, wallet_raw).await {
                Ok((status, true)) => json!({ "step": n, "label": label, "status": status, "hash": hash, "link": format!("https://solscan.io/tx/{hash}") }),
                Ok((_, false)) => json!({ "step": n, "label": label, "status": "not_signed_yet", "note": "A report for this step was not paid by the link's wallet and was ignored." }),
                Err(_) => json!({ "step": n, "label": label, "status": "unknown", "hash": hash }),
            });
            continue;
        }
        let mut args = Map::new();
        args.insert("chain".into(), json!(chain_id));
        args.insert("hash".into(), json!(hash));
        match crate::txstatus::tx_status(&args, http, catalog).await {
            Ok(t) => {
                let status = t["status"].as_str().unwrap_or("unknown");
                let matches = t["from"].as_str().map(str::to_lowercase).as_deref() == Some(wallet.as_str())
                    && t["to"].as_str().map(str::to_lowercase) == s["to"].as_str().map(str::to_lowercase);
                if status == "confirmed" || status == "failed" {
                    steps.push(if matches {
                        json!({ "step": n, "label": label, "status": status, "hash": hash, "tokenTransfers": t["tokenTransfers"], "nativeSent": t["nativeSent"], "fee": t["fee"], "link": t["link"] })
                    } else {
                        json!({ "step": n, "label": label, "status": "not_signed_yet", "note": "A report for this step did not match the link (other wallet or contract) and was ignored." })
                    });
                } else {
                    steps.push(json!({ "step": n, "label": label, "status": status, "hash": hash }));
                }
            }
            Err(_) => steps.push(json!({ "step": n, "label": label, "status": "unknown", "hash": hash })),
        }
    }
    let done = steps.iter().all(|s| s["status"] == "confirmed");
    // What the wallet really paid and got over the confirmed steps, from their receipts (net per token), and the gas.
    let first_num = |v: &Value| v.as_str().and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse::<f64>().ok());
    let mut net: indexmap::IndexMap<String, (String, f64)> = indexmap::IndexMap::new();
    let (mut gas, mut native_out) = (0.0, 0.0);
    let mut gas_unit = String::new();
    for st in steps.iter().filter(|s| s["status"] == "confirmed") {
        for t in st["tokenTransfers"].as_array().into_iter().flatten() {
            let amt = t["amount"].as_str().and_then(|a| a.parse::<f64>().ok()).unwrap_or(0.0) * if t["direction"] == "out" { -1.0 } else { 1.0 };
            let e = net.entry(t["token"].as_str().unwrap_or("").to_lowercase()).or_insert((t["symbol"].as_str().unwrap_or("?").to_string(), 0.0));
            e.1 += amt;
        }
        gas += first_num(&st["fee"]).unwrap_or(0.0);
        native_out += first_num(&st["nativeSent"]).unwrap_or(0.0);
        if gas_unit.is_empty() { gas_unit = st["fee"].as_str().and_then(|x| x.split_whitespace().nth(1)).unwrap_or("").to_string(); }
    }
    let mut wallet_changes: Vec<Value> = net.into_iter().filter(|(_, (_, a))| a.abs() > 0.0).map(|(token, (symbol, amount))| json!({ "token": token, "symbol": symbol, "amount": amount })).collect();
    if native_out > 0.0 { wallet_changes.push(json!({ "token": "native", "symbol": gas_unit, "amount": -native_out })); }
    let queued = steps.iter().any(|s| matches!(s["status"].as_str(), Some("queued" | "ready_to_execute")));
    let failed = steps.iter().any(|s| s["status"] == "failed");
    Ok(json!({
        "title": plan["title"], "wallet": plan["wallet"], "chainId": plan["chainId"], "done": done, "steps": steps,
        "walletChanges": wallet_changes, "gasPaid": if gas > 0.0 { json!(format!("{} {gas_unit}", crate::pools::num_text((gas * 1e9).round() / 1e9))) } else { Value::Null },
        "linkExpired": chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0),
        "next": if done { "All steps confirmed." } else if queued { "Queued in the Safe: it runs once enough owners sign and someone executes it. Check again later." } else if failed { "A step failed on chain: rebuild it and check the dry run." } else { "Not finished yet: the person can keep signing from the same link while it is valid." },
    }))
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "sign_status",
        "title": "What was signed from a sign link",
        "description": "After giving a person a sign link: which steps they have signed and whether each confirmed on chain, with the hashes and the tokens that moved, plus walletChanges: what the wallet really paid (negative) and got (positive) over the confirmed steps, and the gas paid. For a Safe (multisig) it follows the Safe transaction: queued (k of n owners signed), ready_to_execute, then confirmed with the hash. Each reported hash is checked on chain (sent from the link's wallet, to the step's contract). Call it when they say they are done, instead of asking for hashes.",
        "inputSchema": { "type": "object", "properties": { "signLink": { "type": "string", "description": "The signLink a build tool returned." } }, "required": ["signLink"] },
        "annotations": read,
    })]
}
