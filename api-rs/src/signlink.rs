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

/// The sign page for a sign link on this server's web app: /sign/{plan}.{sig} (`public_url`).
pub fn web_link(sign_link: &str) -> Option<String> {
    Some(page_url(token_of(sign_link)))
}

/// Where links in answers open: btb.finance, or PUBLIC_URL on a test server. A setting from before the move to the main
/// domain is not followed.
pub fn public_url() -> String {
    std::env::var("PUBLIC_URL").ok().map(|u| u.trim_end_matches('/').to_string()).filter(|u| !u.is_empty() && !u.contains("mcp.btb.finance") && !u.contains("runonflux")).unwrap_or_else(|| crate::web::SITE.into())
}

/// Where sign links open: this server's sign page.
pub fn page_url(token: &str) -> String {
    format!("{}/sign/{token}", public_url())
}

/// Scannable SVG QR code for a sign link so users on desktop can scan and sign on mobile.
pub fn qr_url(token: &str) -> String {
    format!("{}/sign/{token}/qr.svg", public_url())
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
    seal_vm("solana", 0, title, wallet, steps)
}

/// A link for a chain that is not an EVM one: its steps are built fresh when they are signed.
pub fn seal_vm(vm: &str, chain_id: i64, title: &str, wallet: &str, steps: Vec<Value>) -> Option<(String, String)> {
    let k = key()?;
    let mut idb = [0u8; 12];
    getrandom::fill(&mut idb).ok()?;
    let id: String = idb.iter().map(|b| format!("{b:02x}")).collect();
    let exp = chrono::Utc::now().timestamp_millis() + TTL_MS;
    let plan = json!({ "v": 1, "title": title, "chainId": chain_id, "vm": vm, "wallet": wallet, "steps": steps, "exp": exp, "id": id });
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
    with_solana_steps(r, title, wallet, vec![step])
}

/// The same for a build of one or more steps; the caller has checked the dry run.
pub fn with_solana_steps(mut r: Value, title: &str, wallet: &str, steps: Vec<Value>) -> Value {
    if let Some((url, _)) = seal_solana(title, wallet, steps) {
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
    let sui = plan["vm"] == json!("sui");
    let solana = sui || plan["vm"] == json!("solana");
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
        if sui {
            steps.push(crate::sui::link::step_status(http, n, &label, &hash, &wallet).await);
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
    // A wallet's batch is one transaction to the wallet itself: the coin its steps carried is in the plan.
    let all_steps = plan["steps"].as_array().cloned().unwrap_or_default();
    let ran: Vec<Value> = all_steps.iter().zip(&steps).filter(|(_, st)| st["status"] == "confirmed").map(|(p, _)| p.clone()).collect();
    native_out += all_steps.iter().zip(&steps).filter(|(_, st)| st["status"] == "confirmed" && st["batch"] == true).map(|(p, _)| crate::outcome::u(&p["value"]) as f64 / 1e18).sum::<f64>();
    // The exact change of the coin, received coins included; read once and kept with the plan, as nodes forget old balances.
    let mut hashes: Vec<String> = steps.iter().filter(|s| s["status"] == "confirmed").filter_map(|s| s["hash"].as_str().map(String::from)).collect();
    hashes.sort();
    hashes.dedup();
    let coin = if solana || hashes.is_empty() { None } else {
        let k = hashes.join(",");
        match plan["coinChange"].get(&k).and_then(|v| v.as_str()?.parse::<i128>().ok()) {
            Some(v) => Some(v),
            None => {
                let v = crate::bundle::coin_change(http, chain_id, &wallet, &hashes).await;
                if let Some(v) = v { change(&link, |p| p["coinChange"] = json!({ k: v.to_string() })); }
                v
            }
        }
    };
    let coin = coin.map_or(-native_out, |v| v as f64 / 1e18);
    if gas_unit.is_empty() && !solana { gas_unit = crate::swap::native_symbol(chain_id).to_string(); }
    let sent = if solana { vec![] } else { sends(http, chain_id, &wallet, &ran).await };
    // Change left over from rounding is listed, but it is not what the person "got": under 1% of what went through.
    let mut through: std::collections::HashMap<String, f64> = Default::default();
    for t in steps.iter().filter(|s| s["status"] == "confirmed").flat_map(|s| s["tokenTransfers"].as_array().into_iter().flatten()) {
        *through.entry(t["token"].as_str().unwrap_or("").to_lowercase()).or_default() += t["amount"].as_str().and_then(|a| a.parse::<f64>().ok()).unwrap_or(0.0);
    }
    for (i, x) in plan["expect"].as_array().into_iter().flatten().enumerate() {
        if !all_steps.iter().zip(&steps).any(|(p, s)| p["part"].as_u64() == Some(i as u64) && s["batch"] == true) { continue; }
        for (t, v) in x.as_object().into_iter().flatten() {
            if let (Some(v), Some(d)) = (v.as_str().and_then(|v| v.parse::<f64>().ok()), plan["names"][t][1].as_i64()) { *through.entry(t.clone()).or_default() += v.abs() / 10f64.powi(d as i32); }
        }
    }
    let mut wallet_changes: Vec<Value> = net.into_iter().filter(|(_, (_, a))| a.abs() > 0.0).map(|(token, (symbol, amount))| json!({ "token": token, "symbol": symbol, "amount": amount })).collect();
    if coin != 0.0 { wallet_changes.push(json!({ "token": "native", "symbol": gas_unit, "amount": coin })); }
    // A lender's debt or deposit token is named for what it is, and never counted as money paid or got.
    let ofs = futures::future::join_all(wallet_changes.iter().map(|c| crate::outcome::of(http, chain_id, c["token"].as_str().unwrap_or(""), c["symbol"].as_str().unwrap_or("")))).await;
    let mut owes = String::new();
    for (c, o) in wallet_changes.iter_mut().zip(ofs) {
        let Some(o) = o else { continue };
        c["kind"] = json!(if o.debt { "debt" } else { "deposit" });
        c["of"] = json!(o.symbol);
        let a = c["amount"].as_f64().unwrap_or(0.0);
        c["label"] = json!(o.label(a > 0.0));
        if o.debt && a > 0.0 && o.symbol.chars().all(|x| x.is_ascii_alphanumeric() || ".-+$".contains(x)) { owes = format!(" You owe {} {}, plus interest.", crate::outcome::say(a), o.symbol); }
    }
    let queued = steps.iter().any(|s| matches!(s["status"].as_str(), Some("queued" | "ready_to_execute")));
    let failed = steps.iter().any(|s| s["status"] == "failed");
    let (mut summary, warning) = said(&steps, &wallet_changes.iter().filter(|c| c["kind"].is_null() && c["amount"].as_f64().unwrap_or(0.0).abs() >= through.get(c["token"].as_str().unwrap_or("")).copied().unwrap_or(0.0) * 0.01).cloned().collect::<Vec<_>>(), done, queued, failed);
    if done && !solana {
        let rows: Vec<(String, String, f64)> = wallet_changes.iter().filter(|c| c["kind"].is_null()).map(|c| (c["token"].as_str().unwrap_or("").to_string(), c["symbol"].as_str().unwrap_or("?").to_string(), c["amount"].as_f64().unwrap_or(0.0))).collect();
        if let Some(t) = result_line(is_sale(&plan), sent.len() == all_steps.len(), &before_sending(&rows, &sent), &sent).or_else(|| if bundle { story(&plan, &by_part(&plan, &steps), &sent) } else { None }) { summary = t; }
        summary.push_str(&owes);
        if wallet_changes.iter().any(|c| c["kind"] == "debt" && c["amount"].as_f64().unwrap_or(0.0) < 0.0) && let Some(t) = repaid_line(&plan, &wallet_changes, crate::lend::owed_usd(http, chain_id, &wallet).await) { summary = t; }
    }
    // A bridge is not done when its source side is: only when the money has arrived.
    let mut delivery = Value::Null;
    let mut done = done;
    if done && let Some(b) = bridge_of(&plan) && let Some(h) = steps.last().and_then(|s| s["hash"].as_str().map(String::from)) {
        delivery = if plan["delivered"].is_object() { plan["delivered"].clone() } else {
            let mut m = Map::new();
            let here = if sui { "sui".to_string() } else if solana { "solana".into() } else { chain_id.to_string() };
            let there = b["toChainId"].as_str().map_or_else(|| b["toChainId"].to_string(), String::from);
            for (k, v) in [("hash", h), ("fromChain", here), ("toChain", there)] { m.insert(k.into(), json!(v)); }
            let v = crate::lite::bridge_status(&m, http).await.unwrap_or(Value::Null);
            if v["status"] == "DONE" { change(&link, |p| p["delivered"] = v.clone()); }
            v
        };
        let (line, stage) = bridge_line(b, &delivery);
        summary = line;
        done = stage == "delivered";
        if !delivery.is_object() { delivery = json!({ "status": "PENDING" }); }
        delivery["stage"] = json!(stage);
        delivery["toChain"] = b["to"].clone();
        delivery["expected"] = b["receive"].clone();
    }
    let on_the_way = !delivery.is_null() && !done;
    Ok(json!({
        "bridge": delivery,
        "title": plan["title"], "wallet": plan["wallet"], "chainId": plan["chainId"], "done": done, "summary": summary, "warning": warning, "steps": steps,
        "walletChanges": wallet_changes, "sent": sent, "gasPaid": if gas > 0.0 { json!(format!("{} {gas_unit}", crate::pools::num_text((gas * 1e9).round() / 1e9))) } else { Value::Null },
        "linkExpired": chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0),
        "next": if on_the_way { "The source side is confirmed. Check again in a minute: done turns true when the money has arrived." } else if done { "All steps confirmed." } else if queued { "Queued in the Safe: it runs once enough owners sign and someone executes it. Check again later." } else if failed { "A step failed on chain: rebuild it and check the dry run." } else { "Not finished yet: the person can keep signing from the same link while it is valid." },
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

/// The money these steps send straight to another address, read from their calldata: (token or "native", raw amount, recipient).
fn raw_sends(steps: &[Value], wallet: &str) -> Vec<(String, u128, String)> {
    steps.iter().filter_map(|s| {
        let to = s["to"].as_str()?.to_lowercase();
        let data = s["data"].as_str().unwrap_or("0x").to_lowercase();
        let (token, amount, who) = if let Some(a) = data.strip_prefix("0xa9059cbb").filter(|a| a.len() >= 128 && a.is_ascii()) {
            (to, u128::from_str_radix(a[64..128].trim_start_matches('0'), 16).ok()?, format!("0x{}", &a[24..64]))
        } else if data.len() <= 2 {
            ("native".into(), crate::outcome::u(&s["value"]), to)
        } else {
            return None;
        };
        (amount > 0 && !who.eq_ignore_ascii_case(wallet)).then_some((token, amount, who))
    }).collect()
}

/// The sends of these steps with their token's name: `{token, symbol, amount, to}`.
pub async fn sends(http: &reqwest::Client, chain: i64, wallet: &str, steps: &[Value]) -> Vec<Value> {
    let raw = raw_sends(steps, wallet);
    let mut toks: Vec<String> = raw.iter().map(|r| r.0.clone()).filter(|t| t != "native").collect();
    toks.sort();
    toks.dedup();
    let meta = if toks.is_empty() { Default::default() } else { crate::positions::token_meta(http, chain, &toks).await };
    raw.into_iter().filter_map(|(t, v, to)| {
        let (sym, dec) = if t == "native" { (crate::swap::native_symbol(chain).to_string(), 18) } else { meta.get(&t).cloned()? };
        let amount: f64 = crate::builders::units(v, dec).parse().ok()?;
        Some(json!({ "token": t, "symbol": sym, "amount": amount, "to": to }))
    }).collect()
}

/// What the other steps did, without the sends: the net change of each token (token, symbol, amount) plus what was sent of it.
pub fn before_sending(net: &[(String, String, f64)], sent: &[Value]) -> Vec<(String, String, f64)> {
    let mut l = net.to_vec();
    for s in sent {
        let (t, a) = (s["token"].as_str().unwrap_or(""), s["amount"].as_f64().unwrap_or(0.0));
        match l.iter_mut().find(|x| x.0 == t) {
            Some(x) => {
                x.2 += a;
                // What is left of a token that was only sent is rounding.
                if x.2.abs() < a * 1e-9 { x.2 = 0.0; }
            }
            None => l.push((t.into(), s["symbol"].as_str().unwrap_or("?").into(), a)),
        }
    }
    l.retain(|x| x.2 != 0.0);
    l
}

/// Whether a plan only swaps, or swaps and sends: then its result can be told as a sale.
fn is_sale(plan: &Value) -> bool {
    const SALES: &[&str] = &["swap", "sell_all", "sell_many"];
    match plan["bundle"].as_array() {
        Some(b) => {
            let act = |x: &Value| x["do"].as_str().unwrap_or("").trim_start_matches("build_").to_string();
            b.iter().any(|x| SALES.contains(&act(x).as_str())) && b.iter().all(|x| SALES.contains(&act(x).as_str()) || act(x) == "send")
        }
        None => plan["steps"].as_array().into_iter().flatten().any(|s| !s["swap"].is_null() && s["swap"]["kind"] != "bridge"),
    }
}

/// Where a link's money goes when it leaves the chain: `{toChainId, to, from, receive}`; None when it stays.
pub fn bridge_of(plan: &Value) -> Option<&Value> {
    Some(&plan["bridge"]).filter(|b| b.is_object()).or_else(|| plan["steps"].as_array()?.iter().map(|s| &s["swap"]).find(|s| s["kind"] == "bridge"))
}

/// "0.000797362028513857 ETH" as a person says it.
pub(crate) fn say_amount(t: &str) -> Option<String> {
    let (n, sym) = t.split_once(' ')?;
    (!sym.is_empty() && sym.len() <= 24 && sym.chars().all(|c| c.is_ascii_alphanumeric() || ".-+$".contains(c))).then_some(())?;
    Some(format!("{} {sym}", crate::outcome::say(n.replace(',', "").parse().ok()?)))
}

/// A bridge after its source side confirmed: the sentence, and "arriving", "failed" or "delivered".
fn bridge_line(b: &Value, st: &Value) -> (String, &'static str) {
    let (from, to) = (b["from"].as_str().unwrap_or("the source chain"), b["to"].as_str().unwrap_or("the other chain"));
    let what = b["receive"].as_str().and_then(|r| r.split_once(' ')).and_then(|r| say_amount(&format!("1 {}", r.1))).and_then(|t| t.split_once(' ').map(|x| x.1.to_string())).unwrap_or_else(|| "money".into());
    match st["status"].as_str() {
        Some("DONE") => {
            let sent = st["sent"].as_str().and_then(say_amount).map(|s| format!("Bridged {s} from {from}.")).unwrap_or_else(|| format!("Bridged from {from}."));
            let got = st["received"].as_str().and_then(say_amount).unwrap_or_else(|| format!("Your {what}"));
            (format!("{sent} {got} arrived on {to}."), "delivered")
        }
        Some("FAILED") => (format!("The bridge did not deliver. The money is usually paid back on {from}."), "failed"),
        _ => (format!("Sent from {from}. Waiting for your {what} on {to}."), "arriving"),
    }
}

/// A repaid loan, told first: "Loan repaid in full (0.25 USDC). 0.000804 WETH withdrawn from Aave. You have no debt left."
fn repaid_line(plan: &Value, moved: &[Value], owed: Option<f64>) -> Option<String> {
    if plan["bundle"].as_array().into_iter().flatten().any(|x| !matches!(x["do"].as_str(), Some("swap" | "sell_all" | "balance" | "repay" | "withdraw" | "loop_withdraw" | "loop_repay"))) { return None; }
    let of = |kind: &str| moved.iter().filter(|c| c["kind"] == kind && c["amount"].as_f64().unwrap_or(0.0) < 0.0).filter_map(|c| say_amount(&format!("{} {}", c["amount"].as_f64()?.abs(), c["of"].as_str()?))).collect::<Vec<_>>().join(" and ");
    let (debt, out) = (of("debt"), of("deposit"));
    if debt.is_empty() { return None; }
    // Under a cent is interest that grew after the last block read.
    let none = owed.is_some_and(|x| x < 0.01);
    let mut t = if none { format!("Loan repaid in full ({debt}).") } else { format!("{debt} of your loan repaid.") };
    if !out.is_empty() { t.push_str(&format!(" {out} withdrawn from Aave.")); }
    if none { t.push_str(" You have no debt left."); } else if let Some(x) = owed { t.push_str(&format!(" You still owe about {} on Aave.", crate::preview::usd(x))); }
    Some(t)
}

/// A finished swap, send, or both in one line; None when the plan did anything else, or a token's name is not safe to say.
fn result_line(sale: bool, only_sends: bool, moved: &[(String, String, f64)], sent: &[Value]) -> Option<String> {
    // Money reads better with two decimals: 0.1 as 0.10.
    let one = |a: f64, sym: &str| -> Option<String> {
        if sym.is_empty() || sym.len() > 24 || !sym.chars().all(|c| c.is_ascii_alphanumeric() || ".-+$".contains(c)) { return None; }
        let n = crate::outcome::say(a);
        Some(format!("{}{} {sym}", n, if n.split_once('.').is_some_and(|(_, d)| d.len() == 1) { "0" } else { "" }))
    };
    let side = |out: bool| -> Option<String> {
        let v: Vec<_> = moved.iter().filter(|m| (m.2 < 0.0) == out).collect();
        if v.len() > 3 { return Some(format!("{} tokens", v.len())); }
        Some(v.iter().map(|m| one(m.2, &m.1)).collect::<Option<Vec<_>>>()?.join(" and "))
    };
    let to = |s: &Value| format!("to the address ending {}", crate::outcome::last4(s["to"].as_str().unwrap_or("")));
    let gone = |s: &Value| Some(format!("{} {}", one(s["amount"].as_f64()?, s["symbol"].as_str()?)?, to(s)));
    if only_sends && !sent.is_empty() {
        return Some(format!("Sent {}.", sent.iter().map(gone).collect::<Option<Vec<_>>>()?.join(" and ")));
    }
    let (paid, got) = (side(true)?, side(false)?);
    if !sale || paid.is_empty() { return None; }
    let sold = if got.is_empty() { format!("Sold {paid}") } else { format!("Sold {paid} for {got}") };
    // "it": everything the sale brought in went to one address.
    let all = |s: &Value| {
        let l: Vec<_> = moved.iter().filter(|m| m.2 > 0.0).collect();
        l.len() == 1 && s["token"] == l[0].0.as_str() && s["amount"].as_f64().is_some_and(|a| (a - l[0].2).abs() <= l[0].2 * 0.01)
    };
    Some(match sent {
        [] => format!("{sold}."),
        [s] if all(s) => format!("{sold} and sent it {}.", to(s)),
        l => format!("{sold} and sent {}.", l.iter().map(gone).collect::<Option<Vec<_>>>()?.join(" and ")),
    })
}

/// One token's change in one action: token, symbol, amount.
type Move = (String, String, f64);

/// What each action of a bundle did: from its own receipts, or from the dry run for a wallet's batch and for the coin, whose
/// movements no receipt splits up.
fn by_part(plan: &Value, steps: &[Value]) -> Vec<Vec<Move>> {
    let n = plan["bundle"].as_array().map_or(0, Vec::len);
    let planned = plan["steps"].as_array().cloned().unwrap_or_default();
    (0..n).map(|i| {
        let mine: Vec<&Value> = planned.iter().zip(steps).filter(|(p, _)| p["part"].as_u64() == Some(i as u64)).map(|x| x.1).collect();
        let batch = mine.iter().any(|s| s["batch"] == true || !s["safe"].is_null());
        let mut l: Vec<Move> = vec![];
        for t in mine.iter().filter(|_| !batch).flat_map(|s| s["tokenTransfers"].as_array().into_iter().flatten()) {
            let a = t["amount"].as_str().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) * if t["direction"] == "out" { -1.0 } else { 1.0 };
            let k = t["token"].as_str().unwrap_or("").to_lowercase();
            match l.iter_mut().find(|x| x.0 == k) { Some(x) => x.2 += a, None => l.push((k, t["symbol"].as_str().unwrap_or("?").into(), a)) }
        }
        for (t, v) in plan["expect"][i].as_object().into_iter().flatten().filter(|(t, _)| !mine.is_empty() && (batch || t.as_str() == crate::outcome::COIN)) {
            if let (Some(v), Some(sym), Some(dec)) = (v.as_str().and_then(|v| v.parse::<f64>().ok()), plan["names"][t][0].as_str(), plan["names"][t][1].as_i64()) {
                l.push((t.clone(), sym.into(), v / 10f64.powi(dec as i32)));
            }
        }
        l
    }).collect()
}

/// A finished bundle told as what happened, in order; None when it holds an action this has no words for.
fn story(plan: &Value, parts: &[Vec<Move>], sent: &[Value]) -> Option<String> {
    let acts = plan["bundle"].as_array()?;
    let safe = |s: &str| !s.is_empty() && s.len() <= 24 && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-+$".contains(c));
    // Up to three tokens of one side; a side that is under 1% of the action's biggest move of that token is change.
    let side = |l: &[Move], out: bool| -> Option<Vec<Move>> {
        let v: Vec<Move> = l.iter().filter(|m| m.2 != 0.0 && (m.2 < 0.0) == out && !plan["names"][&m.0][2].is_string()).cloned().collect();
        v.iter().all(|m| safe(&m.1)).then_some(v)
    };
    let list = |l: &[Move]| if l.len() > 3 { format!("{} tokens", l.len()) } else { l.iter().map(|m| format!("{} {}", crate::outcome::say(m.2), m.1)).collect::<Vec<_>>().join(" and ") };
    let id = |x: &Value| x["args"]["tokenId"].as_str().map(String::from).or_else(|| x["args"]["tokenId"].as_u64().map(|n| n.to_string())).filter(|i| i.chars().all(|c| c.is_ascii_digit()));
    let does = |x: &Value, a: &str| x["do"] == "manage_position" && x["args"]["action"] == a;
    let mut said: Vec<String> = vec![];
    let mut got: Vec<Move> = vec![];
    let mut on_position = false;
    for (i, x) in acts.iter().enumerate() {
        let l = parts.get(i)?;
        let same = |put: &[Move]| got.len() == 1 && put.len() == 1 && got[0].0 == put[0].0 && (got[0].2 + put[0].2).abs() <= got[0].2 * 0.02;
        let which = || id(x).map(|n| format!("position #{n}")).unwrap_or_else(|| "the position".into());
        match x["do"].as_str()? {
            "swap" | "balance" | "sell_all" => {
                let (out, into) = (side(l, true)?, side(l, false)?);
                if out.is_empty() { continue; }
                said.push(if into.is_empty() { format!("swapped {}", list(&out)) } else { format!("swapped {} for {}", list(&out), list(&into)) });
                got = into;
                on_position = false;
            }
            d @ ("add_to_position" | "add_liquidity") => {
                let put = side(l, true)?;
                let what = if same(&put) { "it".to_string() } else { list(&put) };
                if what.is_empty() { return None; }
                said.push(if d == "add_liquidity" { format!("put {what} into a new position") } else { format!("added {what} to {}", which()) });
                on_position = true;
            }
            "send" => {
                let s = sent.iter().find(|s| x["args"]["to"].as_str().is_some_and(|t| s["to"].as_str().is_some_and(|y| y.eq_ignore_ascii_case(t))))?;
                let put = [(s["token"].as_str()?.to_string(), s["symbol"].as_str().filter(|y| safe(y))?.to_string(), -s["amount"].as_f64()?)];
                said.push(format!("sent {} to the address ending {}", if same(&put) { "it".into() } else { list(&put) }, crate::outcome::last4(s["to"].as_str()?)));
                on_position = false;
            }
            "repay" => {
                let v = list(&side(l, true)?);
                said.push(if x["args"]["amount"].as_str().is_none_or(|a| a == "max") { format!("repaid your {v} loan in full") } else { format!("repaid {v} of your loan") });
            }
            d @ ("withdraw" | "borrow") => {
                let into = side(l, false)?;
                if into.is_empty() { return None; }
                said.push(format!("{} {} from Aave", if d == "borrow" { "borrowed" } else { "withdrew" }, list(&into)));
                got = into;
            }
            "lend" => {
                let put = side(l, true)?;
                said.push(format!("supplied {} to Aave", if same(&put) { "it".into() } else { list(&put) }));
            }
            "manage_position" => {
                let into = side(l, false)?;
                let and_got = if into.is_empty() { String::new() } else { format!(" for {}", list(&into)) };
                match x["args"]["action"].as_str()? {
                    // Taken out only to go back in: told by the staking at the end.
                    "unstake" if acts[i..].iter().any(|y| does(y, "stake")) => {}
                    "unstake" => { said.push(format!("unstaked {}", which())); on_position = true; }
                    "stake" => {
                        let again = if acts[..i].iter().any(|y| does(y, "unstake")) { " again" } else { "" };
                        said.push(format!("staked {}{again}", if on_position { "it".into() } else { which() }));
                        on_position = true;
                    }
                    "close" => { said.push(format!("closed {}{and_got}", which())); got = into; on_position = false; }
                    "remove" => { said.push(format!("took liquidity out of {}{and_got}", which())); got = into; on_position = false; }
                    "collect" => { said.push(format!("collected the fees of {}", which())); got = into; on_position = false; }
                    "claim" => { said.push(format!("claimed the rewards of {}", which())); got = into; on_position = false; }
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    let last = said.pop()?;
    let t = if said.is_empty() { last } else if said.len() > 5 { return None } else { format!("{} and {last}", said.join(", ")) };
    Some(format!("{}{}.", t[..1].to_uppercase(), &t[1..]))
}

/// The state of a link in one sentence, and the one thing to act on.
fn said(steps: &[Value], moved: &[Value], done: bool, queued: bool, failed: bool) -> (String, Value) {
    let n = steps.len();
    let ok = steps.iter().filter(|s| s["status"] == "confirmed").count();
    let got: Vec<String> = moved.iter().filter(|m| m["amount"].as_f64().unwrap_or(0.0) > 0.0).take(2).map(|m| format!("{} {}", crate::outcome::say(m["amount"].as_f64().unwrap_or(0.0)), m["symbol"].as_str().unwrap_or("?"))).filter(|x| x.chars().all(|c| c.is_ascii_alphanumeric() || " .,-".contains(c))).collect();
    let got = if got.is_empty() { String::new() } else { format!(" You got {}{}.", if got[0].starts_with("under") { "" } else { "about " }, got.join(" and ")) };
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
        "description": "After giving a person a sign link: which steps they have signed and whether each confirmed on chain, with the hashes and the tokens that moved, plus walletChanges: what the wallet really paid (negative) and got (positive) over the confirmed steps, net per token and including ETH or another gas coin received, sent: what went to another address, with the full recipient, and the gas paid. summary says the result in one line. A bridge link is followed to the other chain: done stays false until the money arrives, and bridge holds the delivery. For a Safe (multisig) it follows the Safe transaction: queued (k of n owners signed), ready_to_execute, then confirmed with the hash. Each reported hash is checked on chain (sent from the link's wallet, to the step's contract). Call it when they say they are done, instead of asking for hashes.",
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
        assert!(matches!(open("https://btb.finance/sign/AAAAAAAAAAAAAAAAAAAAAA"), Opened::Invalid | Opened::Unavailable));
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

    /// The KIBBLE sale of 2026-12-24 paid out in ETH, which leaves no log.
    #[tokio::test]
    #[ignore]
    async fn coins_received_are_read_from_the_balance() {
        let h = ["0x22f898ef9a46dc86bb9c1d050a1cc8f795fab307cd6175ba08ed5a1ae3f09cbd".to_string()];
        let v = crate::bundle::coin_change(&reqwest::Client::new(), 8453, "0x3af1789536d88d3dcf2e200ab0ff1b48f8012e41", &h).await;
        println!("{v:?} wei");
        assert!((0.00041e18..0.00044e18).contains(&(v.expect("a node with that block") as f64)));
    }

    #[test]
    fn a_bridge_is_done_when_it_arrives() {
        let plan = json!({ "steps": [{ "swap": null }, { "swap": { "kind": "bridge", "from": "Base", "to": "Robinhood Chain", "receive": "0.000797362028513857 ETH" } }] });
        let b = bridge_of(&plan).unwrap();
        assert_eq!(bridge_line(b, &json!({ "status": "PENDING" })), ("Sent from Base. Waiting for your ETH on Robinhood Chain.".into(), "arriving"));
        assert_eq!(bridge_line(b, &Value::Null).1, "arriving");
        assert_eq!(bridge_line(b, &json!({ "status": "DONE", "sent": "0.000804 WETH", "received": "0.000797362028513857 ETH" })), ("Bridged 0.000804 WETH from Base. 0.000797 ETH arrived on Robinhood Chain.".into(), "delivered"));
        assert!(!is_sale(&plan) && bridge_of(&json!({ "steps": [{ "swap": { "tokenIn": "ETH" } }] })).is_none());
    }

    #[test]
    fn a_repaid_loan_is_told_first() {
        let plan = json!({ "bundle": [{ "do": "swap" }, { "do": "repay" }, { "do": "withdraw" }] });
        let moved = [json!({ "symbol": "WETH", "amount": 0.000804 }), json!({ "kind": "debt", "of": "USDC", "amount": -0.25 }), json!({ "kind": "deposit", "of": "WETH", "amount": -0.000804 })];
        assert_eq!(repaid_line(&plan, &moved, Some(0.0)).unwrap(), "Loan repaid in full (0.25 USDC). 0.000804 WETH withdrawn from Aave. You have no debt left.");
        assert_eq!(repaid_line(&json!({}), &moved[1..2], Some(3.5)).unwrap(), "0.25 USDC of your loan repaid. You still owe about $3.50 on Aave.");
        assert!(repaid_line(&json!({ "bundle": [{ "do": "repay" }, { "do": "send" }] }), &moved, Some(0.0)).is_none() && repaid_line(&plan, &moved[..1], None).is_none());
    }

    #[test]
    fn a_batch_must_carry_every_call() {
        assert!(carries("0x34fcd5be00095EA7B3ffff00a9059cbb11", &["0x095ea7b3ffff", "0xa9059cbb11", "0x"].map(String::from)));
        assert!(same_call("0xA9059CBB01beef", "0xa9059cbb01") && same_call("0x095ea7b301", "0x095ea7b3ff") && !same_call("0xa9059cbb02", "0xa9059cbb01"));
        assert!(!carries("0x34fcd5be00095ea7b3", &["0x095ea7b3", "0xa9059cbb"].map(String::from)));
    }

    /// The swap and send bundle of 2026-12-24: the net alone said "paid 0.000017 USDC".
    #[test]
    fn a_sale_and_a_send_are_told_apart() {
        const USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        const TO: &str = "0xe479763ac1bfc6de692b5226b67dc1474070732b";
        let me = "0x00000000000000000000000000000000000000aa";
        let pay = |to: &str, n: u128| json!({ "to": USDC, "value": "0x0", "data": format!("0xa9059cbb{:0>64}{n:064x}", &to[2..]) });
        let steps = [json!({ "to": USDC, "data": "0x095ea7b3", "value": "0x0" }), pay(TO, 100_189), pay(me, 5), json!({ "to": TO, "data": "0x", "value": "0x10" }), json!({ "to": USDC, "data": "0xa9059cbb00", "value": "0x0" })];
        assert_eq!(raw_sends(&steps, me), [(USDC.to_string(), 100_189, TO.to_string()), ("native".into(), 16, TO.into())]);

        let sent = [json!({ "token": USDC, "symbol": "USDC", "amount": 0.100189, "to": TO })];
        let net = [("0xa".to_string(), "AERO".to_string(), -0.259522), (USDC.to_string(), "USDC".to_string(), -0.000017)];
        let rest = before_sending(&net, &sent);
        assert!((rest[1].2 - 0.100172).abs() < 1e-9 && rest[0].2 == -0.259522);
        assert_eq!(result_line(true, false, &rest, &sent).unwrap(), "Sold 0.26 AERO for 0.10 USDC and sent it to the address ending 732b.");
        assert_eq!(result_line(true, false, &rest, &[]).unwrap(), "Sold 0.26 AERO for 0.10 USDC.");
        let part = [json!({ "token": USDC, "symbol": "USDC", "amount": 0.05, "to": TO })];
        assert_eq!(result_line(true, false, &rest, &part).unwrap(), "Sold 0.26 AERO for 0.10 USDC and sent 0.05 USDC to the address ending 732b.");
        // Only a send: nothing is left over, and it is not a sale.
        let alone = before_sending(&[(USDC.into(), "USDC".into(), -0.100189)], &sent);
        assert!(alone.is_empty());
        assert_eq!(result_line(false, true, &alone, &sent).unwrap(), "Sent 0.10 USDC to the address ending 732b.");
        // Anything else keeps the plain sentence, and so does a token whose name is an advert.
        assert!(result_line(false, false, &rest, &sent).is_none());
        assert!(result_line(true, false, &[("0xb".into(), "visit x.com".into(), -1.0)], &[]).is_none());
        assert!(is_sale(&json!({ "bundle": [{ "do": "swap" }, { "do": "send" }] })) && !is_sale(&json!({ "bundle": [{ "do": "swap" }, { "do": "lend" }] })) && !is_sale(&json!({ "bundle": [{ "do": "send" }] })));
    }

    /// The unstake, swap, add and restake of 2026-12-24 was told as "You got about under 0.0001 WETH".
    #[test]
    fn a_bundle_is_told_as_what_happened() {
        let act = |a: &str| json!({ "do": "manage_position", "args": { "tokenId": "9709729", "action": a } });
        let plan = json!({ "bundle": [act("unstake"), { "do": "swap", "args": {} }, { "do": "add_to_position", "args": { "tokenId": "9709729" } }, act("stake")],
            "steps": [{ "part": 0 }, { "part": 1 }, { "part": 1 }, { "part": 2 }, { "part": 3 }],
            "expect": [{}, { "0xv": "-33800000000000000", "0xw": "730000000000000" }, { "0xw": "-729000000000000" }, {}], "names": { "0xv": ["VVV", 18], "0xw": ["WETH", 18] } });
        let mv = |d: &str, t: &str, s: &str, a: &str| json!({ "direction": d, "token": t, "symbol": s, "amount": a });
        let one = [json!({}), json!({}), json!({ "tokenTransfers": [mv("out", "0xV", "VVV", "0.0338"), mv("in", "0xW", "WETH", "0.00073")] }), json!({ "tokenTransfers": [mv("out", "0xW", "WETH", "0.000729")] }), json!({})];
        let want = "Swapped 0.0338 VVV for 0.00073 WETH, added it to position #9709729 and staked it again.";
        assert_eq!(story(&plan, &by_part(&plan, &one), &[]).unwrap(), want);
        // As one batch no receipt tells the actions apart: the dry run does.
        let batch = vec![json!({ "batch": true }); 5];
        assert_eq!(story(&plan, &by_part(&plan, &batch), &[]).unwrap(), want);
        let loan = json!({ "bundle": [{ "do": "swap" }, { "do": "repay", "args": { "amount": "max" } }, { "do": "withdraw", "args": { "amount": "max" } }], "steps": [{ "part": 1 }, { "part": 2 }], "names": { "0xd": ["variableDebtBasUSDC", 6, "debt"], "0xa": ["aBasWETH", 18, "deposit"] } });
        let two = [json!({ "tokenTransfers": [mv("out", "0xu", "USDC", "0.25"), mv("out", "0xd", "variableDebtBasUSDC", "0.25")] }), json!({ "tokenTransfers": [mv("in", "0xw", "WETH", "0.000804"), mv("out", "0xa", "aBasWETH", "0.000804")] })];
        assert_eq!(story(&loan, &by_part(&loan, &two), &[]).unwrap(), "Repaid your 0.25 USDC loan in full and withdrew 0.000804 WETH from Aave.");
        let two = json!({ "bundle": [act("close"), { "do": "vault_deposit", "args": {} }] });
        assert!(story(&two, &[vec![], vec![]], &[]).is_none());
        let tiny = [json!({ "symbol": "WETH", "amount": 0.00000004 })];
        assert_eq!(said(&[json!({ "status": "confirmed" })], &tiny, true, false, false).0, "The transaction is confirmed. You got under 0.0001 WETH.");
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
