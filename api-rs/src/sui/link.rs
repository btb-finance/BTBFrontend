//! The answer of a Sui build (its dry run, and a sign link only when that passed), the script of the sign page for Sui
//! wallets, and whether a sent transaction landed.
use crate::sui::{address, call, coin, coin_type, why, Built, CHAIN, CHAIN_ID, EXPLORER};
use crate::sui::pb::{M, W};

use serde_json::{json, Map, Value};

pub fn simulation(b: &Built) -> Value {
    if b.sim.ok {
        json!({ "status": "passed", "feeSui": crate::pools::num(b.sim.fee as f64 / 1e9), "how": "The exact transaction was run on a public Sui node without a signature." })
    } else {
        json!({ "status": "reverted", "reason": b.sim.error })
    }
}

/// Completes a build: preview, transaction bytes and sign link. Without a dry run that passed there are no bytes and no link.
/// `moves` in it (coin, signed amount) is what the preview shows: the caller checked it against the dry run.
pub fn answer(mut r: Value, b: Built, title: &str, wallet: &str, tool: &str, a: &Map<String, Value>) -> Value {
    let moves: Vec<Value> = r.as_object_mut().and_then(|o| o.remove("moves")).and_then(|m| m.as_array().cloned()).unwrap_or_default().iter().filter_map(|m| {
        let (coin, n) = (m[0].as_str()?, m[1].as_str()?);
        let out = n.starts_with('-');
        Some(json!({ "label": if out { "You send" } else { "You get" }, "detail": format!("{coin} on Sui"), "amount": format!("{}{n} {coin}", if out { "" } else { "+" }), "tone": if out { "out" } else { "in" } }))
    }).collect();
    r["simulation"] = simulation(&b);
    if !b.sim.ok || b.tx.is_empty() {
        r["preview"] = crate::preview::build(&r, title);
        r["signLinkWithheld"] = json!(format!("The dry run failed, so no sign link was made: {}.", b.sim.error.as_deref().unwrap_or("no reason given")));
        return r;
    }
    r["transaction"] = json!({
        "encoding": "base64", "format": "bcs", "signer": wallet, "data": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &b.tx),
        "feeBudgetSui": crate::pools::num(b.budget as f64 / 1e9),
        "expires": "Sign within a minute: the coins and prices in it change. The sign page builds it fresh.",
    });
    r["preview"] = crate::preview::build(&r, title);
    r["preview"]["changes"] = json!(moves);
    r["preview"]["scope"] = json!("This signs one transaction, once. There are no approvals on Sui.");
    if let Some(rows) = r["preview"]["rows"].as_array_mut() {
        rows.push(json!({ "label": "Network fee", "value": if b.sim.fee < 0 { "none, a little SUI comes back".to_string() } else { format!("about {} SUI", crate::preview::short(b.sim.fee as f64 / 1e9)) } }));
    }
    if crate::bundle::is_part() {
        return r;
    }
    let mut args = a.clone();
    args.insert("chain".into(), json!("sui"));
    args.insert("wallet".into(), json!(wallet));
    args.remove("fresh");
    let step = json!({ "label": title, "to": "", "data": "", "value": "0", "sui": { "tool": tool, "args": args } });
    match crate::signlink::seal_vm("sui", CHAIN_ID, title, wallet, vec![step]) {
        Some((url, _)) => {
            crate::signlink::put_link(&mut r, &url);
            // One sentence and the one warning, here and on the sign page, said of exactly what the dry run did.
            let mut all = r["warnings"].as_array().cloned().unwrap_or_default();
            if r["range"]["inRangeNow"] == false {
                all.push(json!("The chosen range is not at the current price: it earns nothing until the price moves into it."));
            }
            let (say, warn) = (format!("{title} on Sui."), all.first().cloned().unwrap_or(Value::Null));
            crate::signlink::change(&url, |p| {
                p["summary"] = json!(say);
                p["warning"] = warn.clone();
                p["warnings"] = json!(all);
            });
            r["summary"] = json!(say);
            r["warning"] = warn;
            r["preview"]["warnings"] = json!(all.iter().take(3).collect::<Vec<_>>());
            r["warnings"] = json!(all);
            r["signLinkNote"] = json!("For a person: give them this clickable signLink AND the QR code in signQrUrl. Show the preview first. It opens BTB's sign page, where they connect a Sui wallet (Slush, Phantom and others), and it builds and checks a fresh transaction when they sign. Valid 15 minutes, only for this wallet. Afterwards sign_status with this link tells whether it confirmed.");
        }
        None => r["signLinkWithheld"] = json!("Sign links are not switched on at this server."),
    }
    r
}

// ---- sent transactions ----

#[derive(Debug, PartialEq)]
pub struct Sent {
    pub ok: bool,
    pub error: Option<String>,
    pub sender: String,
    pub time_ms: Option<i64>,
    pub fee: i64,
    pub changes: Vec<(String, String, i128)>,
}

/// A digest: base58 of 32 bytes.
pub fn is_digest(s: &str) -> bool {
    bs58::decode(s).into_vec().is_ok_and(|b| b.len() == 32)
}

fn read_sent(b: &[u8]) -> Option<Sent> {
    let t = M::read(b)?.msg(1)?;
    let e = t.msg(4)?;
    let status = e.msg(4)?;
    let gas = e.msg(6).unwrap_or_default();
    let ok = status.u64(1) == Some(1);
    Some(Sent {
        ok,
        error: (!ok).then(|| status.msg(2).map_or_else(|| "no reason given".into(), |e| why(&e))),
        sender: address(t.msg(2)?.str(5)?)?,
        time_ms: t.msg(7).and_then(|m| m.u64(1)).map(|s| s as i64 * 1000),
        fee: (gas.u64(1).unwrap_or(0) + gas.u64(2).unwrap_or(0)) as i64 - gas.u64(3).unwrap_or(0) as i64,
        changes: t.msgs(8).iter().filter_map(|c| Some((address(c.str(1)?)?, coin_type(c.str(2)?)?, c.str(3)?.parse().ok()?))).collect(),
    })
}

/// A transaction by its digest. None: the nodes do not know it (yet).
pub async fn sent(http: &reqwest::Client, digest: &str) -> Result<Option<Sent>, String> {
    if !is_digest(digest) {
        return Err("hash must be a Sui transaction digest (base58, about 44 letters and digits)".into());
    }
    let w = W::default().str(1, digest).mask(2, &["digest", "transaction.sender", "effects.status", "effects.gas_used", "timestamp", "balance_changes"]);
    match call(http, "LedgerService/GetTransaction", w).await {
        Ok(b) => read_sent(&b).map(Some).ok_or_else(|| "The node gave an answer that cannot be read.".into()),
        Err(e) if e.to_lowercase().contains("not found") => Ok(None),
        Err(e) => Err(e),
    }
}

pub async fn tx_status(http: &reqwest::Client, digest: &str) -> Result<Value, String> {
    let link = format!("{EXPLORER}/tx/{digest}");
    let Some(t) = sent(http, digest).await? else {
        return Ok(json!({ "chain": CHAIN, "chainId": CHAIN_ID, "hash": digest, "status": "not_found", "note": "Not found (yet): if it was just sent, check again in a few seconds.", "link": link }));
    };
    let mut moved = Vec::new();
    for (_, kind, v) in t.changes.iter().filter(|c| c.0 == t.sender) {
        let c = coin(http, kind).await.ok().flatten();
        moved.push(json!({ "token": kind, "symbol": c.as_ref().map(|c| c.symbol.clone()), "amount": c.as_ref().map(|c| crate::pools::num(*v as f64 / 10f64.powi(c.decimals as i32))), "raw": v.to_string() }));
    }
    Ok(json!({
        "chain": CHAIN, "chainId": CHAIN_ID, "hash": digest, "status": if t.ok { "confirmed" } else { "failed" }, "error": t.error, "from": t.sender,
        "time": t.time_ms.and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.to_rfc3339()), "fee": format!("{} SUI", t.fee as f64 / 1e9), "walletChanges": moved, "link": link,
    }))
}

/// One step of a sign link, as sign_status answers it. A report of a transaction another wallet sent counts for nothing.
pub async fn step_status(http: &reqwest::Client, n: u32, label: &Value, digest: &str, wallet: &str) -> Value {
    match sent(http, digest).await {
        Ok(Some(t)) if !t.sender.eq_ignore_ascii_case(wallet) => json!({ "step": n, "label": label, "status": "not_signed_yet", "note": "A report for this step was not sent by the link's wallet and was ignored." }),
        Ok(Some(t)) => json!({ "step": n, "label": label, "status": if t.ok { "confirmed" } else { "failed" }, "error": t.error, "hash": digest, "link": format!("{EXPLORER}/tx/{digest}") }),
        Ok(None) => json!({ "step": n, "label": label, "status": "pending", "hash": digest }),
        Err(_) => json!({ "step": n, "label": label, "status": "unknown", "hash": digest }),
    }
}

// ---- the sign page ----

pub fn sign_bar(plan: &Value, wallet: &str, short: &str, steps: &[Value]) -> String {
    let routes = json!({ "build_lend": "/api/v1/build/lend", "build_withdraw": "/api/v1/build/withdraw", "build_borrow": "/api/v1/build/borrow", "build_repay": "/api/v1/build/repay", "build_add_liquidity": "/api/v1/build/add-liquidity", "build_manage_position": "/api/v1/build/manage-position", "build_bridge": "/api/v1/build/bridge" });
    let data = json!({ "id": plan["id"], "wallet": wallet, "steps": steps, "routes": routes }).to_string().replace('<', "\\u003c");
    format!(r#"<div class="signbar"><div id="wallets" style="display:flex;flex-wrap:wrap;gap:8px"></div><div><button id="sign" class="go big" style="display:none">Sign</button></div><span id="msg" class="muted" role="status" aria-live="polite">Connect the Sui wallet {} to sign. The transaction is built fresh and checked when you sign.</span></div><script type="application/json" id="plan">{data}</script>"#, short)
}

/// Signing with a Sui wallet over the Wallet Standard (Slush, Phantom, Suiet, OKX...). The bytes come from our own
/// build at the moment of signing, and only when its dry run passed; the wallet shows them, signs and sends.
pub const SIGN_JS: &str = r#"(()=>{const P=JSON.parse(document.getElementById('plan').textContent),$=id=>document.getElementById(id),say=t=>{$('msg').textContent=t};
const CH='sui:mainnet',SEND='sui:signAndExecuteTransaction',CON='standard:connect',W=[];let wallet=null,acct=null,busy=false;
const sh=a=>a.slice(0,6)+'...'+a.slice(-4),same=(a,b)=>String(a).toLowerCase()===String(b).toLowerCase();
const add=(...ws)=>{for(const w of ws){try{if(w.chains&&w.chains.includes(CH)&&w.features&&w.features[SEND]&&w.features[CON]&&!W.some(x=>x.name===w.name))W.push(w)}catch(_){}}draw();return()=>{}};
function draw(){const box=$('wallets');if(!box||acct)return;box.textContent='';if(!W.length){box.textContent='No Sui wallet found in this browser. Open this page where Slush, Phantom or another Sui wallet is installed, then reload.';return}
for(const w of W){const b=document.createElement('button');b.className='btn';b.textContent=w.name;b.onclick=()=>connect(w);box.appendChild(b)}}
const api={register:add};window.addEventListener('wallet-standard:register-wallet',e=>{try{e.detail(api)}catch(_){}});try{window.dispatchEvent(new CustomEvent('wallet-standard:app-ready',{detail:api}))}catch(_){}
async function connect(w){try{const r=await w.features[CON].connect();const l=(r&&r.accounts)||w.accounts||[];const a=l.find(x=>same(x.address,P.wallet));
if(!a){say(l.length?'Connected '+sh(l[0].address)+', but this is for '+sh(P.wallet)+'. Switch account in '+w.name+'.':'No account came from '+w.name+'.');return}
if(a.chains&&a.chains.length&&!a.chains.includes(CH)){say('Switch '+w.name+' to Sui mainnet, then connect again.');return}
acct=a;wallet=w;$('wallets').textContent='';$('sign').style.display='';say('Connected '+w.name+'. Press Sign.')}catch(_){say('Not connected.')}}
const json=async r=>{try{return await r.json()}catch(_){return{}}};
async function settled(d){for(let k=0;k<40;k++){await new Promise(f=>setTimeout(f,1500));try{const t=await json(await fetch('/api/v1/tools/tx_status?chain=sui&hash='+encodeURIComponent(d),{cache:'no-store'}));if(t.status==='failed'||t.status==='confirmed')return t.status}catch(_){}}return''}
async function go(){for(const s of P.steps){if(s.done)continue;let sent=false;try{say('Building it fresh and checking it...');
const u=P.routes[s.tool];if(!u){say('This step cannot be signed here.');return}
const r=await fetch(u,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(s.args)}),j=await json(r);
if(!r.ok){say((j.error&&j.error.message)||'BTB could not build this.');return}
if(!j.simulation||j.simulation.status!=='passed'||!j.transaction||!j.transaction.data){say(j.signLinkWithheld||(j.simulation&&j.simulation.reason)||'The dry run did not pass, so nothing was sent.');return}
if(j.changed){s.args.minReceived=j.quote.minReceived;say(j.changed+' Press Sign again to accept it.');return}
if(!same(j.transaction.signer,P.wallet)){say('This was built for another wallet, so nothing was sent.');return}
say('Confirm in '+wallet.name+'.');const data=j.transaction.data;
const o=await wallet.features[SEND].signAndExecuteTransaction({account:acct,chain:CH,transaction:{toJSON:async()=>data}});sent=true;
if(!o||!o.digest){say('The wallet gave no transaction number. Look in the wallet before you sign again.');return}
s.done=true;await fetch('/api/v1/sign-status',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({id:P.id,step:s.n,hash:o.digest})}).catch(()=>{});
say('Sent. Checking on chain...');const t=await settled(o.digest);if(t==='failed'){say('It failed on Sui. Only the network fee was paid.');return}
if(!t&&P.steps.some(x=>!x.done)){say('Not confirmed yet. Press Sign again in a moment to continue.');return}}
catch(e){const m=(e&&e.message)||'';say(sent?'Sent, but the check did not finish. Look in the wallet before you sign again.':/reject|cancel|denied|declin/i.test(m)?'Declined in your wallet. Nothing was sent.':'The wallet stopped it'+(m?' ('+m+')':'')+'. Look in the wallet before you try again.');return}}
location.reload()}
$('sign').onclick=async()=>{if(busy||!wallet)return;busy=true;$('sign').disabled=true;try{await go()}finally{busy=false;$('sign').disabled=false}};draw()})();"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sui::Sim;

    #[test]
    fn a_failed_dry_run_has_no_bytes_and_no_link() {
        let b = Built { tx: vec![1, 2, 3], budget: 5, sim: Sim { ok: false, error: Some("no coins".into()), ..Default::default() } };
        let r = answer(json!({ "chainId": CHAIN_ID }), b, "Lend 1 SUI", &format!("0x{}", "a".repeat(64)), "build_lend", &Map::new());
        assert!(r["signLink"].is_null() && r["transaction"].is_null());
        assert!(r["signLinkWithheld"].as_str().unwrap().contains("no coins"));
        assert_eq!(r["simulation"]["status"], "reverted");
        // Passed but empty bytes: nothing either.
        let b = Built { tx: vec![], budget: 5, sim: Sim { ok: true, ..Default::default() } };
        assert!(answer(json!({ "chainId": CHAIN_ID }), b, "x", "0x1", "build_lend", &Map::new())["signLink"].is_null());
    }

    #[test]
    fn a_loan_is_said_as_money_that_comes_in() {
        let b = Built { tx: vec![1], budget: 5, sim: Sim { ok: true, ..Default::default() } };
        let r = answer(json!({ "chainId": CHAIN_ID, "moves": [["SUI", "-20"], ["USDC", "3"]] }), b, "Lend 20 SUI and borrow 3 USDC on NAVI", "0x1", "build_borrow", &Map::new());
        let c = &r["preview"]["changes"];
        assert_eq!((c[0]["label"].as_str(), c[0]["amount"].as_str(), c[1]["label"].as_str(), c[1]["amount"].as_str()), (Some("You send"), Some("-20 SUI"), Some("You get"), Some("+3 USDC")));
        assert!(r["moves"].is_null());
    }

    #[test]
    fn a_digest_is_not_an_evm_hash_or_a_solana_signature() {
        assert!(is_digest(&bs58::encode([7u8; 32]).into_string()));
        assert!(!is_digest(&bs58::encode([7u8; 64]).into_string()));
        assert!(!is_digest(&format!("0x{}", "a".repeat(64))) && !is_digest(""));
    }

    #[test]
    fn a_plan_cannot_close_the_script() {
        let h = sign_bar(&json!({ "id": "a</script><script>x" }), "0x1", "0x1", &[]);
        assert_eq!(h.matches("</script>").count(), 1);
    }
}
