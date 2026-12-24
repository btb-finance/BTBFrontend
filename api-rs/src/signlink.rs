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

/// Links are short: the plan stays here under a random name (128 bits), in memory and in Postgres, for a day. Links made
/// before, and any made while the store is full, still carry the whole plan sealed in the link itself.
#[derive(Default)]
struct Kept {
    plans: std::collections::HashMap<String, (Vec<u8>, i64)>,
    /// A plan's id (used by step reports) to its name.
    names: std::collections::HashMap<String, String>,
    bytes: usize,
}
static KEPT: std::sync::LazyLock<std::sync::Mutex<Kept>> = std::sync::LazyLock::new(Default::default);
static DB: std::sync::OnceLock<sqlx::PgPool> = std::sync::OnceLock::new();
const KEEP_MS: i64 = 24 * 3_600_000;
const KEPT_BYTES: usize = 40_000_000;

fn pack(plan: &Value) -> Option<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(serde_json::to_string(plan).ok()?.as_bytes()).ok()?;
    gz.finish().ok()
}

fn unpack(z: &[u8]) -> Option<Value> {
    let mut s = String::new();
    GzDecoder::new(z).read_to_string(&mut s).ok()?;
    serde_json::from_str(&s).ok()
}

impl Kept {
    fn put(&mut self, name: &str, plan: &Value) -> bool {
        let (Some(z), Some(exp)) = (pack(plan), plan["exp"].as_i64()) else { return false };
        let now = chrono::Utc::now().timestamp_millis();
        if self.bytes + z.len() > KEPT_BYTES {
            self.plans.retain(|_, p| p.1 > now);
            let plans = &self.plans;
            self.names.retain(|_, n| plans.contains_key(n));
            self.bytes = self.plans.values().map(|p| p.0.len()).sum();
        }
        if self.bytes + z.len() > KEPT_BYTES {
            return false;
        }
        self.bytes += z.len();
        if let Some(id) = plan["id"].as_str() {
            self.names.insert(id.to_lowercase(), name.into());
        }
        if let Some(old) = self.plans.insert(name.into(), (z, exp)) {
            self.bytes -= old.0.len();
        }
        true
    }
    fn get(&self, name: &str) -> Option<Value> {
        self.plans.get(name).filter(|p| p.1 + KEEP_MS > chrono::Utc::now().timestamp_millis()).and_then(|p| unpack(&p.0))
    }
}

/// Reads the links still in use back after a restart, and keeps new ones in the database.
pub async fn init(db: &Option<sqlx::PgPool>) {
    let Some(db) = db else { return };
    if let Err(e) = sqlx::query("CREATE TABLE IF NOT EXISTS sign_links (name text PRIMARY KEY, plan bytea NOT NULL, exp bigint NOT NULL)").execute(db).await {
        tracing::warn!(error = %e, "sign links");
        return;
    }
    let since = chrono::Utc::now().timestamp_millis() - KEEP_MS;
    let rows: Vec<(String, Vec<u8>)> = sqlx::query_as("SELECT name, plan FROM sign_links WHERE exp > $1").bind(since).fetch_all(db).await.unwrap_or_default();
    {
        let mut k = KEPT.lock().unwrap();
        for (name, z) in rows {
            if let Some(p) = unpack(&z) { k.put(&name, &p); }
        }
    }
    let _ = DB.set(db.clone());
}

/// Writes what is held now, not what was held when this was asked: two changes in a row end on the last one.
fn save(name: String) {
    let (Some(db), Ok(rt)) = (DB.get(), tokio::runtime::Handle::try_current()) else { return };
    rt.spawn(async move {
        let Some((z, exp)) = KEPT.lock().unwrap().plans.get(&name).cloned() else { return };
        let old = chrono::Utc::now().timestamp_millis() - KEEP_MS;
        let r = sqlx::query("INSERT INTO sign_links (name, plan, exp) VALUES ($1, $2, $3) ON CONFLICT (name) DO UPDATE SET plan = $2, exp = $3").bind(&name).bind(z).bind(exp).execute(db).await;
        if let Err(e) = r { tracing::warn!(error = %e, "sign link not saved"); }
        let _ = sqlx::query("DELETE FROM sign_links WHERE exp < $1").bind(old).execute(db).await;
    });
}

/// A new link for a plan.
fn link_of(plan: &Value, k: &[u8; 32]) -> Option<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).ok()?;
    let name = B64.encode(b);
    if KEPT.lock().unwrap().put(&name, plan) {
        save(name.clone());
        return Some(page_url(&name));
    }
    let body = B64.encode(pack(plan)?);
    let sig = mac(k, &body);
    Some(page_url(&format!("{body}.{sig}")))
}

/// Changes a kept plan (by its link, or by its id): false for a link that carries its own plan.
pub fn change(link_or_id: &str, f: impl FnOnce(&mut Value)) -> bool {
    let mut k = KEPT.lock().unwrap();
    let t = token_of(link_or_id);
    let name = k.names.get(&t.to_lowercase()).cloned().unwrap_or_else(|| t.to_string());
    let Some(mut p) = k.get(&name) else { return false };
    f(&mut p);
    let ok = k.put(&name, &p);
    drop(k);
    if ok { save(name); }
    ok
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

/// A bundle's link: `extra` holds its actions, so the page can build it again. Only as a kept plan: it must be changeable.
pub fn seal_plan(title: &str, chain_id: i64, wallet: &str, steps: Vec<Value>, extra: Value) -> Option<(String, String)> {
    let (url, id) = seal_with_fee(title, chain_id, wallet, steps, None)?;
    change(&url, |p| for (k, v) in extra.as_object().into_iter().flatten() { p[k] = v.clone(); }).then_some((url, id))
}

/// The link fields every build result has.
pub fn put_link(r: &mut Value, url: &str) {
    r["webLink"] = json!(web_link(url));
    r["signLink"] = json!(url);
    r["signQrUrl"] = json!(qr_url(token_of(url)));
    r["signLinkNote"] = json!("For a person: give them this clickable signLink AND the QR code in signQrUrl so they can sign on mobile. Show the preview first. The link works for 15 minutes; prices are read again when it is signed.");
    one_expiry(r);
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
    Some((link_of(&plan, &k)?, id))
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
    Some((link_of(&plan, &k)?, id))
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
        one_expiry(&mut r);
        r["signLinkNote"] = json!("For a person: give them this clickable signLink AND show a scannable QR code so they can scan and sign on mobile (render signQrUrl as an image `![Scan to sign](signQrUrl)`, or generate a QR code for signLink if your client blocks external images). It opens BTB's sign page, where they connect a Solana wallet (Phantom, Solflare, Backpack), and it builds a fresh transaction when they sign. Valid 15 minutes, only for this wallet. Afterwards, sign_status with this link tells you whether it confirmed.");
    }
    r
}

/// One time limit everywhere: the link's. A swap's price is read again when it is signed, so the quote sets no second one.
fn one_expiry(r: &mut Value) {
    r["expiresInSeconds"] = json!(TTL_MS / 1000);
    r["expiresAt"] = json!((chrono::Utc::now() + chrono::Duration::milliseconds(TTL_MS)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
}

pub enum Opened {
    Ok(Value),
    Invalid,
    Unavailable,
}

/// The plan inside a link (expired ones too: sign_status checks what was signed after the fact).
pub fn open(link: &str) -> Opened {
    let token = token_of(link);
    let Some((body, sig)) = token.split_once('.') else {
        return KEPT.lock().unwrap().get(token).map_or(Opened::Invalid, Opened::Ok);
    };
    let Some(k) = key() else { return Opened::Unavailable };
    if body.is_empty() || body.len() > 60_000 {
        return Opened::Invalid;
    }
    let mut m = <Hmac<Sha256>>::new_from_slice(&k).expect("hmac key");
    m.update(body.as_bytes());
    let Ok(sig_bytes) = B64.decode(sig) else { return Opened::Invalid };
    if m.verify_slice(&sig_bytes).is_err() {
        return Opened::Invalid;
    }
    let plan = B64.decode(body).ok().and_then(|z| unpack(&z));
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
    // One action of a bundle: the bundle dry runs and links the whole list itself.
    if crate::bundle::is_part() {
        return r;
    }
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
        one_expiry(&mut r);
        r["signLinkNote"] = json!("For a person: give them this clickable signLink AND show a scannable QR code so they can scan and sign on mobile (render signQrUrl as an image `![Scan to sign](signQrUrl)`, or generate a QR code for signLink if your client blocks external images). It opens BTB's sign page with these steps to sign in their own wallet, in order, each dry run again when it opens. Valid 15 minutes, only for this wallet; a Safe (multisig) can queue it in the Safe and sign later. Afterwards, sign_status with this link tells you what they signed; no need to ask them for hashes.");
    }
    r
}

pub type Signed = std::sync::Mutex<std::collections::HashMap<String, Vec<(u32, String, i64)>>>;

pub async fn sign_status(a: &Map<String, Value>, http: &reqwest::Client, catalog: &crate::txstatus::Catalog, signed: &Signed) -> Result<Value, crate::tools::ToolError> {
    use crate::tools::ToolError;
    let link = crate::tools::opt_str(a, "signLink")?.or(crate::tools::opt_str(a, "link")?).ok_or_else(|| crate::tools::bad("signLink is required: the link a build action returned (link works too)"))?;
    let plan = match open(&link) {
        Opened::Ok(p) => p,
        Opened::Invalid => return Err(ToolError("That is not a sign link BTB made (or it was changed).".into())),
        Opened::Unavailable => return Err(ToolError("Sign links are not available on this server.".into())),
    };
    let Some(id) = plan["id"].as_str().map(String::from) else {
        return Err(ToolError("This link was made before sign tracking existed: ask the person for the transaction hash and use tx_status.".into()));
    };
    let mut reported = signed.lock().ok().and_then(|m| m.get(&id.to_lowercase()).cloned()).unwrap_or_default();
    // Reports are kept with the plan too, so a restart does not forget what was already signed.
    for r in plan["reports"].as_array().into_iter().flatten() {
        if let (Some(n), Some(h)) = (r["step"].as_u64(), r["hash"].as_str()) && !reported.iter().any(|x| x.0 == n as u32) {
            reported.push((n as u32, h.to_string(), 0));
        }
    }
    let bundle = plan["bundle"].is_array();
    let wallet = plan["wallet"].as_str().unwrap_or("").to_lowercase();
    let chain_id = plan["chainId"].as_i64().unwrap_or(0);
    let solana = plan["vm"] == json!("solana");
    // A Safe transaction (step 0: the whole link as one batch, or one per step): followed in the Safe's queue.
    let safe_all = reported.iter().find(|r| r.0 == 0 && r.1.starts_with("safe:")).map(|r| r.1.trim_start_matches("safe:").to_string());
    let mut steps = Vec::new();
    // Steps a wallet sent as one batch share its hash: each batch is read once.
    let mut batches: std::collections::HashMap<String, Value> = Default::default();
    for h in reported.iter().filter_map(|r| r.1.strip_prefix("batch:")) {
        if !batches.contains_key(h) {
            let own = |n: usize| reported.iter().any(|r| r.0 as usize == n && r.1.strip_prefix("batch:") == Some(h));
            // A swap outside a bundle is priced again at the signature, so its calldata is not the plan's: the rest must match.
            let calls: Vec<String> = plan["steps"].as_array().into_iter().flatten().enumerate().filter(|(i, s)| own(i + 1) && s["swap"].is_null()).filter_map(|(_, s)| s["data"].as_str().map(String::from)).collect();
            batches.insert(h.to_string(), batch_status(http, chain_id, &wallet, h, &calls).await);
        }
    }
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
        if let Some(b) = hash.strip_prefix("batch:").and_then(|h| batches.get_mut(h)) {
            let mut st = b.clone();
            st["step"] = json!(n);
            st["label"] = label;
            steps.push(st);
            // One transaction carried all of them: what it moved and cost is told once.
            for k in ["tokenTransfers", "fee"] { b[k] = Value::Null; }
            continue;
        }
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
        // A bundle decides from this what is left to do, so there the calldata must be the step's own too.
        let (told, same) = futures::join!(crate::txstatus::tx_status(&args, http, catalog), async { !bundle || input_of(http, chain_id, &hash).await.is_none_or(|d| same_call(&d, s["data"].as_str().unwrap_or("0x"))) });
        match told {
            Ok(t) => {
                let status = t["status"].as_str().unwrap_or("unknown");
                let matches = same && t["from"].as_str().map(str::to_lowercase).as_deref() == Some(wallet.as_str())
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
    let (summary, warning) = said(&steps, &wallet_changes, done, queued, failed);
    Ok(json!({
        "title": plan["title"], "wallet": plan["wallet"], "chainId": plan["chainId"], "done": done, "summary": summary, "warning": warning, "steps": steps,
        "walletChanges": wallet_changes, "gasPaid": if gas > 0.0 { json!(format!("{} {gas_unit}", crate::pools::num_text((gas * 1e9).round() / 1e9))) } else { Value::Null },
        "linkExpired": chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0),
        "next": if done { "All steps confirmed." } else if queued { "Queued in the Safe: it runs once enough owners sign and someone executes it. Check again later." } else if failed { "A step failed on chain: rebuild it and check the dry run." } else { "Not finished yet: the person can keep signing from the same link while it is valid." },
    }))
}

/// The calldata of a transaction, or None while no node knows it.
async fn input_of(http: &reqwest::Client, chain: i64, hash: &str) -> Option<String> {
    let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getTransactionByHash", "params": [hash] }), std::time::Duration::from_secs(10)).await.ok()?;
    v["result"]["input"].as_str().map(String::from)
}

/// Whether a transaction's calldata is the step's: wallets may add a tag at the end, and people may lower an approval.
fn same_call(input: &str, step: &str) -> bool {
    const APPROVE: &str = "0x095ea7b3";
    let (i, s) = (input.to_lowercase(), step.to_lowercase());
    i.starts_with(&s) || (i.starts_with(APPROVE) && s.starts_with(APPROVE))
}

/// Whether a batch transaction carries every one of these calls: wallets wrap them, but the calldata stays in it whole.
fn carries(input: &str, calls: &[String]) -> bool {
    let input = input.to_lowercase();
    calls.iter().all(|c| { let c = c.trim_start_matches("0x").to_lowercase(); c.len() < 8 || input.contains(&c) })
}

/// The state of a wallet's batch (EIP-5792) that should have carried these calls.
async fn batch_status(http: &reqwest::Client, chain: i64, wallet: &str, hash: &str, calls: &[String]) -> Value {
    let link = json!(crate::txstatus::tx_link(chain, hash));
    let Some(input) = input_of(http, chain, hash).await else { return json!({ "status": "pending", "hash": hash, "batch": true }) };
    if !carries(&input, calls) {
        return json!({ "status": "not_signed_yet", "note": "A report for this link did not match its steps and was ignored." });
    }
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getTransactionReceipt", "params": [hash] }), std::time::Duration::from_secs(10)).await.map(|v| v["result"].clone()).unwrap_or(Value::Null);
    if r.is_null() { return json!({ "status": "pending", "hash": hash, "batch": true }); }
    let Some(m) = (if r["status"] == "0x1" { crate::bundle::receipt(http, chain, wallet, hash, false).await.map(|r| r.0) } else { None }) else {
        return json!({ "status": if r["status"] == "0x1" { "unknown" } else { "failed" }, "hash": hash, "link": link, "batch": true });
    };
    let toks: Vec<String> = m.net.keys().cloned().collect();
    let meta = crate::positions::token_meta(http, chain, &toks).await;
    let moves: Vec<Value> = m.net.iter().map(|(t, v)| {
        let (s, d) = meta.get(t).cloned().unwrap_or(("?".into(), 18));
        json!({ "direction": if *v < 0 { "out" } else { "in" }, "token": t, "symbol": s, "amount": crate::builders::units(v.unsigned_abs(), d) })
    }).collect();
    let fee = (crate::outcome::u(&r["gasUsed"]) * crate::outcome::u(&r["effectiveGasPrice"]) + crate::outcome::u(&r["l1Fee"])) as f64 / 1e18;
    let own = r["from"].as_str().is_some_and(|f| f.eq_ignore_ascii_case(wallet));
    json!({ "status": "confirmed", "hash": hash, "link": link, "batch": true, "tokenTransfers": moves, "fee": if own { json!(format!("{fee} {}", crate::swap::native_symbol(chain))) } else { Value::Null } })
}

/// The state of a link in one sentence, and the one thing to act on.
fn said(steps: &[Value], moved: &[Value], done: bool, queued: bool, failed: bool) -> (String, Value) {
    let n = steps.len();
    let ok = steps.iter().filter(|s| s["status"] == "confirmed").count();
    let got: Vec<String> = moved.iter().filter(|m| m["amount"].as_f64().unwrap_or(0.0) > 0.0).take(2).map(|m| format!("{} {}", crate::outcome::say(m["amount"].as_f64().unwrap_or(0.0)), m["symbol"].as_str().unwrap_or("?"))).filter(|x| x.chars().all(|c| c.is_ascii_alphanumeric() || " .,-".contains(c))).collect();
    let got = if got.is_empty() { String::new() } else { format!(" You got about {}.", got.join(" and ")) };
    if done { return (format!("{} confirmed.{got}", if n == 1 { "The transaction is".to_string() } else { format!("All {n} steps are") }), Value::Null); }
    if queued { return ("It waits in the Safe for the other owners to sign.".into(), Value::Null); }
    if failed { return (format!("{ok} of {n} steps are done, and one failed."), json!("A step failed on chain. Open the link again to see where your money is and continue.")); }
    if steps.iter().any(|s| s["status"] == "pending") { return ("It was sent and is confirming now.".into(), Value::Null); }
    if ok == 0 { return ("Nothing has been signed yet.".into(), Value::Null); }
    (format!("{ok} of {n} steps are done."), json!("It is not finished. Open the link again to continue with the remaining steps."))
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "sign_status",
        "title": "What was signed from a sign link",
        "description": "After giving a person a sign link: which steps they have signed and whether each confirmed on chain, with the hashes and the tokens that moved, plus walletChanges: what the wallet really paid (negative) and got (positive) over the confirmed steps, and the gas paid. For a Safe (multisig) it follows the Safe transaction: queued (k of n owners signed), ready_to_execute, then confirmed with the hash. Each reported hash is checked on chain (sent from the link's wallet, to the step's contract). Call it when they say they are done, instead of asking for hashes.",
        "inputSchema": { "type": "object", "properties": { "signLink": { "type": "string", "description": "The signLink a build tool returned." }, "link": { "type": "string", "description": "Same as signLink." } } },
        "annotations": read,
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(id: &str) -> Value {
        json!({ "v": 1, "id": id, "title": "T", "steps": [{ "data": "0xabcdef12".repeat(400) }], "exp": chrono::Utc::now().timestamp_millis() + TTL_MS })
    }

    #[test]
    fn links_are_short_and_old_long_ones_still_open() {
        let url = link_of(&plan("aa01"), &[7; 32]).unwrap();
        assert!(url.len() < 70, "{url}");
        let Opened::Ok(p) = open(&url) else { panic!("not found") };
        assert_eq!(p["title"], "T");
        assert!(matches!(open("https://mcp.btb.finance/sign/AAAAAAAAAAAAAAAAAAAAAA"), Opened::Invalid | Opened::Unavailable));
        // Changed by link or by the plan's id.
        assert!(change(&url, |p| p["title"] = json!("U")) && change("AA01", |p| p["n"] = json!(1)));
        let Opened::Ok(p) = open(token_of(&url)) else { panic!("not found") };
        assert_eq!((&p["title"], &p["n"]), (&json!("U"), &json!(1)));
        assert!(!change("nope", |_| ()));
    }

    #[test]
    fn a_full_store_refuses_and_forgets_only_expired_links() {
        let mut k = Kept { bytes: KEPT_BYTES, ..Default::default() };
        assert!(k.put("a", &plan("1")), "the count is made again when it looks full");
        k.bytes = KEPT_BYTES;
        k.plans.insert("big".into(), (vec![0; KEPT_BYTES], i64::MAX));
        assert!(!k.put("b", &plan("2")) && k.get("a").is_some());
        let mut old = plan("3");
        old["exp"] = json!(chrono::Utc::now().timestamp_millis() - KEEP_MS - 1);
        let mut k = Kept::default();
        k.put("c", &old);
        assert!(k.get("c").is_none());
    }

    #[test]
    fn a_batch_must_carry_every_call() {
        assert!(carries("0x34fcd5be00095EA7B3ffff00a9059cbb11", &["0x095ea7b3ffff", "0xa9059cbb11", "0x"].map(String::from)));
        assert!(same_call("0xA9059CBB01beef", "0xa9059cbb01") && same_call("0x095ea7b301", "0x095ea7b3ff") && !same_call("0xa9059cbb02", "0xa9059cbb01"));
        assert!(!carries("0x34fcd5be00095ea7b3", &["0x095ea7b3", "0xa9059cbb"].map(String::from)));
    }

    #[test]
    fn the_state_in_one_sentence() {
        let s = |l: &[&str]| l.iter().map(|x| json!({ "status": x })).collect::<Vec<_>>();
        let usdc = [json!({ "symbol": "USDC", "amount": 14.2041 }), json!({ "symbol": "AERO", "amount": -30.0 })];
        assert_eq!(said(&s(&["confirmed", "confirmed"]), &usdc, true, false, false).0, "All 2 steps are confirmed. You got about 14.2 USDC.");
        let (a, w) = said(&s(&["confirmed", "failed", "not_signed_yet"]), &[], false, false, true);
        assert!(a.starts_with("1 of 3") && w.is_string());
        assert_eq!(said(&s(&["not_signed_yet"]), &[], false, false, false), ("Nothing has been signed yet.".into(), Value::Null));
    }
}
