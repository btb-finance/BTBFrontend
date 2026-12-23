//! The Aero votes page (`/allocate`): the connected wallet's staked AERO (sAERO) with its votes, what they earn and what
//! there is to claim, and every pool ranked by what votes would earn there.
//!
//! The page holds no numbers of its own: `aero_positions` reads the wallet, `aero_allocate` ranks pools and values a
//! split, `build_aero_allocate` and `build_aero_claim` build and dry run; the person signs in their own wallet.

use super::*;
use super::portfolio_page::{dollars, sig};

const CHAINS: [(&str, &str); 8] = [("", "All"), ("base", "Base"), ("ethereum", "Ethereum"), ("optimism", "Optimism"), ("arbitrum", "Arbitrum"), ("ink", "Ink"), ("robinhood", "Robinhood"), ("arc", "Arc")];

const STYLE: &str = r#"<style>
.alform{display:flex;gap:8px;margin:8px 0}.alform input{flex:1;min-width:0;height:46px;border-radius:12px;border:1px solid var(--line2);background:var(--card2);color:var(--text);padding:0 16px;font-size:var(--t-head)}.alform .btn{height:46px}
.alchips{display:flex;flex-wrap:wrap;gap:8px;padding:2px 0 8px}.alchips::-webkit-scrollbar{display:none}.alchips a{flex:none;height:34px;padding:0 12px;display:flex;align-items:center;border-radius:99px;border:1px solid var(--line);color:var(--soft);font-weight:600;font-size:var(--t-sub)}.alchips a.on{background:var(--card2);color:var(--text);border-color:var(--blue)}
.alr{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.alr:last-child{border-bottom:0}
.alr .a{font-weight:600;overflow-wrap:anywhere}.alr .v{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600;color:var(--text)}.alr .b{color:var(--mute);font-size:var(--t-foot)}.alr .c{text-align:right;color:var(--mute);font-size:var(--t-foot)}.alr .warn{color:var(--amber)}
.alrows{background:var(--card);border:1px solid var(--line);border-radius:14px;overflow:hidden}.pfh h2{margin:22px 0 8px;font-size:var(--t-title3)}.alsum{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin:12px 0}.alsum>div{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:12px 16px}.alsum .k{color:var(--mute);font-size:var(--t-foot);text-transform:none}.alsum .v{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title3);font-weight:600;margin-top:2px}
.alr .btn{justify-self:end;height:32px;min-height:32px;margin-top:4px}body:not(:has(#aved)) .alr [data-add]{display:none}
.avc{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:18px;margin:0 0 8px}.avc h2{margin:0;font-size:var(--t-title3)}.avc .top{display:flex;justify-content:space-between;align-items:baseline;gap:12px;flex-wrap:wrap}
.avt{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:14px;margin:14px 0}.avt .k{color:var(--mute);font-size:var(--t-foot)}.avt .v{font-size:var(--t-title3);font-weight:600;font-variant-numeric:tabular-nums;margin-top:2px}
.avs{border-top:1px solid var(--line);padding-top:14px;margin-top:14px}.avs>b{font-weight:600}.avs p{margin:4px 0 10px;color:var(--mute);font-size:var(--t-sub)}
.avb{display:grid;grid-template-columns:repeat(auto-fit,minmax(140px,1fr));gap:8px}.avb .btn{min-height:44px;border-radius:12px}
.avr{display:grid;grid-template-columns:minmax(0,1fr) auto 84px 36px;gap:10px;align-items:center;padding:8px 0;border-bottom:1px solid var(--line)}.avr b{display:block;font-weight:600}.avr span{color:var(--mute);font-size:var(--t-foot)}.avr .e{font-variant-numeric:tabular-nums;color:var(--soft);font-size:var(--t-sub)}
.avr label{display:flex;align-items:center;gap:4px;height:40px;border:1px solid var(--line2);border-radius:10px;padding:0 10px;color:var(--mute)}.avr input{width:100%;min-width:0;border:0;outline:0;background:none;color:var(--text);text-align:right;font:inherit;padding:0;height:100%}.avr label:focus-within{border-color:var(--green)}
.avr .btn{width:36px;height:36px;min-height:36px;padding:0;border-radius:50%;justify-content:center}.avsum{display:flex;justify-content:space-between;gap:12px;padding:12px 0;font-size:var(--t-sub)}.avsum .bad{color:var(--red)}
@media (max-width:640px){.avc{margin-left:calc(var(--pad)*-1);margin-right:calc(var(--pad)*-1);border-radius:0;border-left:0;border-right:0;padding:16px var(--pad)}.avt{grid-template-columns:repeat(2,minmax(0,1fr))}.avr{grid-template-columns:minmax(0,1fr) 84px 36px}.avr .e{display:none}.avb{grid-template-columns:1fr 1fr}.avb .go{grid-column:1/-1}}
@media (max-width:640px){.alrows{border-radius:0!important;border-left:0!important;border-right:0!important;margin-left:-6px;margin-right:-6px}}
</style>"#;

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

fn cap(c: &str) -> String {
    let mut ch = c.chars();
    ch.next().map(|f| f.to_uppercase().collect::<String>() + ch.as_str()).unwrap_or_default()
}

fn pc(x: f64) -> String {
    if x >= 100.0 { format!("{:.0}%", x) } else { format!("{x:.1}%") }
}

fn per_day(x: f64) -> String {
    format!("{}/day", if x >= 1.0 { usd(x) } else { format!("${x:.2}") })
}

fn row(r: &Value, split: Option<&Value>) -> String {
    let steady = if r["steady"].as_bool() == Some(true) { "steady" } else { r#"<span class="warn">not steady</span>"# };
    let share = split.map(|x| format!("Put {} sAERO ({}%) · ", amount(&num(&x["allocateSaero"]).to_string()), num(&x["sharePct"]))).unwrap_or_default();
    let steady_rec = format!("{} of {} hours paid", num(&r["steadyRecord"]["held"]), num(&r["steadyRecord"]["of"]));
    // Votes can be put on Base pools from here; the button shows only next to an open editor.
    let add = if s(r, "chain") == "base" { format!(r#"<div></div><button type="button" class="btn" data-add="{}">Vote here</button>"#, esc(s(r, "gauge"))) } else { String::new() };
    format!(
        r#"<div class="alr"><div class="a">{}</div><div class="v">{}</div><div class="b">{share}{} · {} · {} sAERO there now</div><div class="c">{}</div><div class="b">{steady_rec}</div><div class="c">{}</div>{add}</div>"#,
        esc(s(r, "pair")), pc(num(&r["aprPct"])), esc(&cap(s(r, "chain"))), esc(s(r, "kind")), amount(&num(&r["saeroAllocatedNow"]).to_string()), per_day(num(&r["yoursUsdPerDay"])), steady
    )
}

/// The page body for an `aero_allocate` answer.
fn render(v: &Value) -> String {
    let plan = &v["plan"];
    let example = if v["amountIsExample"] == true { r#"<div class="muted" style="font-size:var(--t-sub);margin:4px 0">Shown for an example of 10,000 sAERO. Type your own amount above.</div>"# } else { "" };
    let mut h = format!(
        r#"{example}<div class="alsum"><div><div class="k">Best split earns</div><div class="v">{}</div></div><div><div class="k">APR</div><div class="v">{}</div></div></div>"#,
        per_day(num(&plan["usdPerDay"])), pc(num(&plan["aprPct"]))
    );
    let split = plan["split"].as_array().cloned().unwrap_or_default();
    if !split.is_empty() {
        h.push_str(r#"<div class="pfh"><h2>Best split</h2></div><div class="rows alrows">"#);
        for x in &split {
            h.push_str(&row(x, Some(x)));
        }
        h.push_str("</div>");
    }
    let ranked = v["ranked"].as_array().cloned().unwrap_or_default();
    if !ranked.is_empty() {
        h.push_str(r#"<div class="pfh"><h2>All pools</h2></div><div class="rows alrows">"#);
        for x in &ranked {
            h.push_str(&row(x, None));
        }
        h.push_str("</div>");
    }
    h.push_str(r#"<div class="pad"><a class="btn" href="https://app.aero.xyz/markets/allocate" target="_blank" rel="noopener noreferrer">Other chains: allocate on Aero</a></div>"#);
    if let Some(t) = v["dataAsOf"].as_str() {
        h.push_str(&format!(r#"<div class="pad muted" style="font-size:var(--t-foot)">Data as of {}</div>"#, esc(t)));
    }
    h
}

fn chain_of(qm: &HashMap<String, String>) -> &'static str {
    CHAINS.iter().map(|c| c.0).find(|c| *c == q(qm, "chain")).unwrap_or("")
}

fn amount_of(qm: &HashMap<String, String>) -> Option<f64> {
    q(qm, "amount").replace(',', "").parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0)
}

/// How long until votes can move: "2 days", "11 hours", "20 minutes".
fn wait(sec: f64) -> String {
    let n = |x: f64, w: &str| format!("{} {w}{}", x.ceil(), if x.ceil() == 1.0 { "" } else { "s" });
    if sec > 172_800.0 { n(sec / 86_400.0, "day") } else if sec > 5_400.0 { n(sec / 3_600.0, "hour") } else { n(sec / 60.0, "minute") }
}

/// The rows of the split being edited, with what it would earn. `split` is the answer's `yourSplit`.
fn editor(split: &Value) -> String {
    let rows: String = split["pools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            format!(
                r#"<div class="avr"><div><b>{0}</b><span>Base</span></div><div class="e">{1}</div><label><input data-g="{2}" inputmode="decimal" value="{3}" aria-label="Share for {0}, percent">%</label><button type="button" class="btn" data-del aria-label="Remove {0}">&times;</button></div>"#,
                esc(s(p, "pair")), per_day(num(&p["usdPerDay"])), esc(s(p, "gauge")), sig(num(&p["pct"]))
            )
        })
        .collect();
    let pct = num(&split["pct"]);
    let sum = if rows.is_empty() {
        r#"<span class="muted">No votes on Base. Press Vote here on a pool below, or use the best split.</span>"#.to_string()
    } else if pct > 100.001 {
        format!(r#"<span class="bad">{}% used, take off {}%</span>"#, sig(pct), sig(pct - 100.0))
    } else {
        format!("<span>{}% used{}</span><b>{}</b>", sig(pct), if pct < 99.999 { ", the rest earns nothing" } else { "" }, per_day(num(&split["usdPerDay"])))
    };
    format!(r#"{rows}<div class="avsum">{sum}</div>"#)
}

/// The wallet's card for an `aero_positions` answer.
fn mine_card(v: &Value) -> String {
    let list = v["positions"].as_array().cloned().unwrap_or_default();
    let sel = s(v, "selected");
    let Some(p) = list.iter().find(|p| s(p, "tokenId") == sel) else {
        let loose = num(&v["aeroInWallet"]) + num(&v["oldAeroInWallet"]);
        let have = if loose >= 0.01 { format!(" You hold {} AERO that could be staked.", sig(loose)) } else { String::new() };
        return format!(r#"<div class="avc"><div class="top"><h2>Your votes</h2></div><p class="muted" style="margin:6px 0 12px">This wallet has no staked AERO yet, so there are no votes or rewards.{have} The pools below still show where votes earn the most.</p><a class="btn" href="https://app.aero.xyz" target="_blank" rel="noopener noreferrer">Stake AERO on Aero</a></div>"#);
    };
    let mut h = String::new();
    if list.len() > 1 {
        let chips: String = list.iter().map(|p| format!(r#"<a href="/allocate?id={0}"{1}>#{0}: {2}</a>"#, esc(s(p, "tokenId")), if s(p, "tokenId") == sel { r#" class="on""# } else { "" }, amount(&num(&p["aeroStaked"]).to_string()))).collect();
        h.push_str(&format!(r#"<div class="alchips">{chips}</div>"#));
    }
    let lock = if p["permanent"] == true { "Locked for good".to_string() } else if p["expired"] == true { "Lock ended".into() } else { format!("Until {}", s(p, "lockEnds")) };
    let tile = |k: &str, v: &str| format!(r#"<div><div class="k">{}</div><div class="v">{}</div></div>"#, esc(k), esc(v));
    let rw = &v["rewards"];
    let owed = num(&rw["usd"]);
    h.push_str(&format!(
        r#"<div class="avc" id="avc" data-id="{}"><div class="top"><h2>Your votes</h2><span class="muted" style="font-size:var(--t-sub)">sAERO #{} · {} AERO · {}</span></div><div class="avt">{}{}{}{}</div>"#,
        esc(sel), esc(sel), amount(&num(&p["aeroStaked"]).to_string()), esc(&lock),
        tile("To claim", &dollars(owed)), tile("Earning now", &per_day(num(&p["usdPerDay"]))), tile("Best split", &if v["best"].is_object() { per_day(num(&v["best"]["usdPerDay"])) } else { "None".into() }), tile("Voting power", &amount(&num(&p["power"]).to_string()))
    ));
    // Rewards.
    let toks = rw["tokens"].as_array().cloned().unwrap_or_default();
    h.push_str(r#"<div class="avs"><b>Rewards</b>"#);
    if toks.is_empty() {
        h.push_str(r#"<p>Nothing to claim yet. Fees and incentives add up here while your votes are on a pool.</p>"#);
    } else {
        let worth: Vec<String> = toks.iter().filter(|t| num(&t["usd"]) >= 0.01 || t["usd"].is_null()).take(6).map(|t| { let c = s(t, "chain"); format!("{} {}{}", sig(num(&t["amount"])), s(t, "symbol"), if c == "base" { String::new() } else { format!(" on {}", cap(c)) }) }).collect();
        let far: f64 = rw["messageCosts"].as_array().into_iter().flatten().map(|c| num(&c["usd"])).sum();
        let extra = if far > 0.0 { format!(". Rewards on other chains arrive there a few minutes later; sending them costs about {}", if far < 0.01 { "$0.01".into() } else { dollars(far) }) } else { String::new() };
        h.push_str(&format!("<p>{}{}</p>", esc(&if worth.is_empty() { "Less than a cent so far".to_string() } else { worth.join(", ") }), esc(&extra)));
        let b = |label: &str, sell: &str, cls: &str| format!(r#"<button type="button" class="btn {cls}" data-q="do=claim&amp;sell={sell}">{label}</button>"#);
        let as_one = if num(&rw["sellableUsd"]) >= 0.1 { format!("{}{}", b("Claim as USDC", "USDC", ""), b("Claim as AERO", "AERO", "")) } else { String::new() };
        h.push_str(&format!(r#"<div class="avb">{}{as_one}</div>"#, b("Claim all", "", "go")));
    }
    h.push_str("</div>");
    // Votes.
    let votes = p["votes"].as_array().cloned().unwrap_or_default();
    let far: String = votes.iter().filter(|x| x["movable"] != true).map(|x| format!(r#"<div class="avr"><div><b>{}</b><span>{}</span></div><div class="e">{}</div><span>{} sAERO</span><i></i></div>"#, esc(x["pair"].as_str().unwrap_or("Votes")), esc(&cap(s(x, "chain"))), per_day(num(&x["usdPerDay"])), amount(&num(&x["saero"]).to_string()))).collect();
    let here: Vec<Value> = votes.iter().filter(|x| x["movable"] == true).map(|x| json!({ "gauge": x["gauge"], "pair": x["pair"].as_str().unwrap_or("Pool"), "pct": x["pct"], "usdPerDay": x["usdPerDay"] })).collect();
    let split = json!({ "pct": here.iter().map(|x| num(&x["pct"])).sum::<f64>(), "usdPerDay": p["usdPerDayOnBase"], "pools": here });
    let left = num(&p["canMoveInSeconds"]);
    h.push_str(r#"<div class="avs"><b>Where your votes are</b>"#);
    if p["expired"] == true {
        h.push_str(r#"<p>This lock has ended. Extend it on Aero before voting again.</p>"#);
    } else if left > 0.0 {
        h.push_str(&format!("<p>You can change votes in {}. Aero lets votes move about once every two days.</p>", wait(left)));
    } else {
        h.push_str("<p>Set a share for each pool, then save. After saving, votes stay put for about two days.</p>");
    }
    if left > 0.0 || p["expired"] == true {
        for x in split["pools"].as_array().into_iter().flatten() {
            h.push_str(&format!(r#"<div class="avr"><div><b>{}</b><span>Base</span></div><div class="e">{}</div><span>{}%</span><i></i></div>"#, esc(s(x, "pair")), per_day(num(&x["usdPerDay"])), sig(num(&x["pct"]))));
        }
        h.push_str(&far);
    } else {
        h.push_str(&far);
        let idle = if num(&p["onBase"]) > 0.0 { r#"<button type="button" class="btn" data-q="do=idle">Remove all votes</button>"# } else { "" };
        let best = if v["best"].is_object() { format!(r#"<button type="button" class="btn" data-q="do=best">Use best split, {}</button>"#, per_day(num(&v["best"]["usdPerDay"]))) } else { String::new() };
        h.push_str(&format!(r#"<div id="aved">{}</div><div class="avb"><button type="button" class="btn go" data-save>Save votes</button>{best}{idle}</div>"#, editor(&split)));
    }
    h.push_str("</div></div>");
    h
}

/// "gauge:percent,gauge:percent" from the editor, as the tools take it.
fn split_arg(raw: &str) -> Vec<Value> {
    raw.split(',').filter_map(|x| x.split_once(':')).filter(|(g, _)| is_evm(g)).take(20).map(|(g, p)| json!({ "gauge": g, "pct": p.trim().parse::<f64>().ok().filter(|x| x.is_finite()).unwrap_or(0.0).clamp(0.0, 1000.0) })).collect()
}

fn id_of(qm: &HashMap<String, String>) -> Option<String> {
    Some(q(qm, "id")).filter(|x| !x.is_empty() && x.len() < 30 && x.chars().all(|c| c.is_ascii_digit())).map(String::from)
}

fn wallet_args(h: &HeaderMap, qm: &HashMap<String, String>) -> Option<(String, Map<String, Value>)> {
    let w = cookie_wallet(h).filter(|w| is_evm(w))?;
    let mut a = args(&[("wallet", json!(w))]);
    if let Some(id) = id_of(qm) {
        a.insert("tokenId".into(), json!(id));
    }
    Some((w, a))
}

/// `/allocate/mine`: the wallet's votes and rewards, read live.
pub async fn mine(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some((_, a)) = wallet_args(&h, &qm) else {
        return super::swap_page::fragment(format!(r#"<div class="avc"><div class="top"><h2>Your votes</h2></div><p class="muted" style="margin:6px 0 12px">Connect the wallet that holds your staked AERO to change votes and claim rewards.</p>{}</div>"#, super::swap_page::connect_button("Connect wallet")));
    };
    match api_uncounted(&app, "aero_positions", a).await {
        Ok(v) => super::swap_page::fragment(mine_card(&v)),
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

/// `/allocate/edit?s=gauge:pct,...&add=gauge`: the edited split drawn again with what it would earn.
pub async fn edit(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some((_, mut a)) = wallet_args(&h, &qm) else { return super::swap_page::fragment(note("Connect your wallet first.", true)) };
    let mut list = split_arg(q(&qm, "s"));
    let add = q(&qm, "add").to_lowercase();
    if is_evm(&add) && !list.iter().any(|x| s(x, "gauge").eq_ignore_ascii_case(&add)) {
        // A new pool takes what is free, or an even share when nothing is.
        let free = 100.0 - list.iter().map(|x| num(&x["pct"])).sum::<f64>();
        list.push(json!({ "gauge": add, "pct": free.max(0.0) }));
        if free < 1.0 {
            let n = list.len();
            let each = (1000.0 / n as f64).floor() / 10.0;
            for (i, x) in list.iter_mut().enumerate() {
                x["pct"] = json!(if i == 0 { ((100.0 - each * (n - 1) as f64) * 10.0).round() / 10.0 } else { each });
            }
        }
    }
    if list.is_empty() {
        return super::swap_page::fragment(editor(&Value::Null));
    }
    a.insert("split".into(), json!(list));
    a.insert("limit".into(), json!(1));
    match api_uncounted(&app, "aero_allocate", a).await {
        Ok(v) => super::swap_page::fragment(editor(&v["yourSplit"])),
        Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
    }
}

/// `/allocate/build?do=claim|vote|best|idle`: the steps, ready for the page to send to the wallet.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let fail = |m: &str| (StatusCode::BAD_REQUEST, [("content-type", "application/json"), ("cache-control", "no-store")], json!({ "error": m }).to_string()).into_response();
    let Some((wallet, mut a)) = wallet_args(&h, &qm) else { return fail("Connect your wallet first.") };
    let tool = match q(&qm, "do") {
        "claim" => {
            if !q(&qm, "sell").is_empty() {
                a.insert("sellTo".into(), json!(q(&qm, "sell")));
            }
            "build_aero_claim"
        }
        "vote" => {
            a.insert("split".into(), json!(split_arg(q(&qm, "s"))));
            "build_aero_allocate"
        }
        "idle" => {
            a.insert("returnToIdle".into(), json!(true));
            "build_aero_allocate"
        }
        "best" => "build_aero_allocate",
        _ => return fail("Pick what to do."),
    };
    match api_uncounted(&app, tool, a).await {
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => fail(&e),
    }
}

/// The wallet's card fills in, the split is drawn again by the server as it is edited, and every button builds, then signs.
const VOTE_JS: &str = r##"(function(){var r=document.getElementById('av');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},busy=false,n=0,t=0,opt={credentials:'same-origin',cache:'no-store'};
function say(x,c){var m=$('av-msg');m.textContent=x||'';m.className='swmsg'+(c?' '+c:'')}
function fill(){return fetch('/allocate/mine?id='+encodeURIComponent(r.dataset.id),opt).then(function(x){return x.text()}).then(function(h){if(!busy)r.innerHTML=h}).catch(function(){r.innerHTML='<div class="avc muted">Could not read your votes. Check your connection and reload.</div>'})}
function id(){var c=$('avc');return c?c.dataset.id:''}
function split(){return [].map.call(r.querySelectorAll('#aved input[data-g]'),function(i){return i.dataset.g+':'+(i.value.replace(',','.')||'0')}).join(',')}
function edit(add){var k=++n,e=$('aved');if(!e)return;return fetch('/allocate/edit?id='+id()+'&s='+encodeURIComponent(split())+(add?'&add='+add:''),opt).then(function(x){if(!x.ok)throw 0;return x.text()}).then(function(h){if(k!==n||busy)return;var a=document.activeElement,g=a&&a.dataset?a.dataset.g:'',p=g&&a.selectionStart,v=g&&a.value;$('aved').innerHTML=h;if(g){var i=r.querySelector('input[data-g="'+g+'"]');if(i){i.value=v;i.focus();try{i.setSelectionRange(p,p)}catch(_){}}}}).catch(function(){say('Could not work out the new split. Try again.','err')})}
r.addEventListener('input',function(e){if(e.target.dataset.g){clearTimeout(t);n++;t=setTimeout(edit,400)}});
document.addEventListener('click',function(e){var b=e.target.closest('[data-add]');if(!b||!document.contains(r)||!$('aved'))return;edit(b.dataset.add).then(function(){$('avc').scrollIntoView({behavior:'smooth',block:'start'})})});
r.addEventListener('click',async function(e){var d=e.target.closest('[data-del]');if(d){d.closest('.avr').remove();edit();return}
 var b=e.target.closest('[data-q],[data-save]');if(!b||busy)return;busy=true;clearTimeout(t);var o=b.innerHTML,done=false;say('');
 var lock=function(x){[].forEach.call(r.querySelectorAll('button,input'),function(i){i.disabled=x})},go=function(x){b.textContent=x;lock(true)};
 try{var u=(b.dataset.q||('do=vote&s='+encodeURIComponent(split())))+'&id='+id();go('Preparing...');var x=await fetch('/allocate/build?'+u,opt),P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){location.href=P.fallback;return}if(P.warnings&&P.warnings.length)say(P.warnings.join(' '));
  await window.btbRun(P,{go:go,say:say});done=true;say('Done.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;b.innerHTML=o;lock(false);if(done){fill();setTimeout(fill,5000)}}});
fill()})();"##;
static PAGE_JS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{}{VOTE_JS}", super::swap_page::FILL_JS));

/// `/allocate`: the form answers at once; the ranking fills in.
pub async fn allocate(Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let steady = q(&qm, "steady") == "1";
    let amount_txt = q(&qm, "amount");
    let mut pg = Page::new("Aero votes", "allocate", None);
    pg.tools.extend(["aero_positions", "aero_allocate", "build_aero_allocate", "build_aero_claim"]);
    pg.extra_js = Some(PAGE_JS.as_str());
    let link = |c: &str, l: &str| format!(r#"<a href="/allocate?chain={c}&amp;amount={}&amp;steady={}"{}>{l}</a>"#, esc(&urlenc(amount_txt)), if steady { "1" } else { "" }, if c == chain { r#" class="on""# } else { "" });
    let chips: String = CHAINS.iter().map(|(c, l)| link(c, l)).collect();
    let steady_link = format!(r#"<a href="/allocate?chain={chain}&amp;amount={}&amp;steady={}"{}>Steady only</a>"#, esc(&urlenc(amount_txt)), if steady { "" } else { "1" }, if steady { r#" class="on""# } else { "" });
    let u = format!("/allocate/data?chain={chain}&amount={}&steady={}", urlenc(amount_txt), if steady { "1" } else { "" });
    let body = format!(
        r#"{STYLE}<h1 class="sr">Aero votes</h1><div id="av" data-id="{}"><div class="skel" style="height:220px;margin:0 0 8px"></div></div><div id="av-msg" class="swmsg" role="status"></div><div class="pfh"><h2>Where votes earn the most</h2></div><form class="alform" method="get" action="/allocate"><input name="amount" inputmode="decimal" placeholder="sAERO amount (blank uses your wallet)" value="{}" autocomplete="off"><input type="hidden" name="chain" value="{chain}"><input type="hidden" name="steady" value="{}"><button class="btn go" type="submit">Rank</button></form><div class="alchips">{chips}{steady_link}</div>{}"#,
        id_of(&qm).unwrap_or_default(), esc(amount_txt), if steady { "1" } else { "" }, super::swap_page::pending(&u)
    );
    ok(pg.render(&body), "no-store")
}

/// `/allocate/data`: the ranking as a fragment.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let mut a = args(&[("chain", json!(chain)), ("limit", json!(25))]);
    if q(&qm, "steady") == "1" {
        a.insert("steadyOnly".into(), json!(true));
    }
    if let Some(x) = amount_of(&qm) {
        a.insert("amountSaero".into(), json!(x));
    } else {
        // A wallet with no votes gets the tool's example amount, so the pools always show.
        a.insert("wallet".into(), json!(cookie_wallet(&h).filter(|w| is_evm(w)).unwrap_or_else(|| "0x0000000000000000000000000000000000000001".into())));
    }
    match api(&app, "aero_allocate", a).await {
        Ok(v) => super::swap_page::fragment(format!("{STYLE}{}", render(&v))),
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_split_and_ranking() {
        let r = json!({ "chain": "arbitrum", "pair": "WETH-USDC", "kind": "CL100", "aprPct": 120.76, "yoursUsdPerDay": 10.76, "saeroAllocatedNow": 763001.0, "steady": false, "steadyRecord": { "held": 53, "of": 169 }, "allocateSaero": 10000.0, "sharePct": 100.0 });
        let v = json!({ "plan": { "usdPerDay": 10.76, "aprPct": 120.76, "split": [r.clone()] }, "ranked": [r], "dataAsOf": "2026-12-06T18:47:20Z" });
        let h = render(&v);
        for want in ["Best split earns", "$10.76/day", "121%", "WETH-USDC", "Arbitrum", "not steady", "53 of 169 hours paid", "Put 10,000 sAERO (100%)", "Other chains: allocate on Aero", "Data as of"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("data-add") && !h.contains("example"));
        let mut base = v.clone();
        base["ranked"][0]["chain"] = json!("base");
        base["amountIsExample"] = json!(true);
        assert!(render(&base).contains("Vote here") && render(&base).contains("example of 10,000"));
        assert_eq!(amount_of(&[("amount".to_string(), "1,500.5".to_string())].into_iter().collect()), Some(1500.5));
        assert_eq!(amount_of(&HashMap::new()), None);
        assert_eq!(chain_of(&[("chain".to_string(), "evil".to_string())].into_iter().collect()), "");
    }

    #[test]
    fn a_wallet_with_votes_can_change_and_claim_them() {
        let v = json!({ "selected": "40", "positions": [{ "tokenId": "40", "aeroStaked": 2000.0, "power": 900.0, "permanent": false, "lockEnds": "2028-10-26", "expired": false, "onBase": 2000.0, "canMoveInSeconds": 0, "usdPerDay": 0.38, "usdPerDayOnBase": 0.38,
                "votes": [{ "chain": "base", "gauge": "0xab", "pair": "WETH-cbBTC", "saero": 2000.0, "pct": 100.0, "usdPerDay": 0.38, "movable": true }, { "chain": "ink", "gauge": "0xcd", "pair": "WETH-INK", "saero": 5.0, "pct": null, "usdPerDay": 0.1, "movable": false }] }],
            "best": { "usdPerDay": 0.89 }, "rewards": { "usd": 10.27, "sellableUsd": 10.27, "tokens": [{ "chain": "base", "symbol": "ETH", "amount": 0.0036, "usd": 5.27 }, { "chain": "ink", "symbol": "INK", "amount": 3.0, "usd": 5.0 }], "messageCosts": [{ "chain": "ink", "usd": 0.002 }] } });
        let h = mine_card(&v);
        for want in ["$10.27", "Claim all", "Claim as USDC", "0.0036 ETH, 3 INK on Ink", "costs about $0.01", "WETH-cbBTC", r#"value="100""#, "100% used", "Save votes", "Use best split, $0.89/day", "Remove all votes", "WETH-INK"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        let mut busy = v.clone();
        busy["positions"][0]["canMoveInSeconds"] = json!(39_000);
        let h = mine_card(&busy);
        assert!(h.contains("change votes in 11 hours") && !h.contains("Save votes") && h.contains("Claim all"));
        let none = mine_card(&json!({ "positions": [], "aeroInWallet": 3.0 }));
        assert!(none.contains("no staked AERO") && none.contains("3 AERO"));
        assert_eq!(split_arg("0x940181a94a35a4569e4529a3cdfb74e38fd98631:40.5,evil:5").len(), 1);
    }
}
