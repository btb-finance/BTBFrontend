//! Auto rebalance (`/portfolio/auto`): the positions BTB looks after for the connected wallet, the BTB balance that pays
//! for it, and the way in and out. `/portfolio/auto/start` puts one position under it.
//!
//! The pages hold no logic: `auto_manage_status` says how everything stands, `auto_manage_setup` what it costs,
//! `build_auto_manage` builds and dry runs the steps, and the person signs them in their own wallet (`window.btbRun`).

use super::portfolio_page::{dollars, num, sig};
use super::*;

fn owner(h: &HeaderMap) -> Option<String> {
    cookie_wallet(h).filter(|w| is_evm(w))
}

fn big(x: f64) -> String {
    thousands(x.max(0.0).floor() as u64)
}

/// The end of the chain names the tools use, as the word links use: "Robinhood Chain" is robinhood.
fn slug(p: &Value) -> String {
    s(p, "chain").split_whitespace().next().unwrap_or("").to_lowercase()
}

/// "Every hour", "Every 5 minutes": whole words, not "Every 1 h".
fn every(min: i64) -> String {
    match min {
        60 => "Every hour".into(),
        1440 => "Every day".into(),
        m if m % 60 == 0 => format!("Every {} hours", m / 60),
        m => format!("Every {m} minutes"),
    }
}

/// How long ago, or until, a time is: "3 min", "5 h", "2 days".
fn span(iso: &Value) -> Option<(bool, String)> {
    let at = chrono::DateTime::parse_from_rfc3339(iso.as_str()?).ok()?.timestamp();
    let d = at - chrono::Utc::now().timestamp();
    let (n, past) = (d.abs(), d < 0);
    let t = if n < 60 { "under a minute".into() } else if n < 5400 { format!("{} min", (n + 30) / 60) } else if n < 172_800 { format!("{} h", (n + 1800) / 3600) } else { format!("{} days", (n + 43_200) / 86_400) };
    Some((past, t))
}
fn ago(v: &Value) -> String {
    match span(v) { Some((true, t)) if t.starts_with("under") => "Just now".into(), Some((true, t)) => format!("{t} ago"), Some(_) => "Just now".into(), None => "Not yet".into() }
}
fn soon(v: &Value) -> String {
    match span(v) { Some((false, t)) => format!("In {t}"), Some((true, _)) => "Now".into(), None => "Paused".into() }
}

fn fact(name: &str, value: &str) -> String {
    format!("<div><dt>{name}</dt><dd>{}</dd></div>", esc(value))
}

/// The page around either view: it answers at once and `src` fills it.
fn shell(title: &'static str, src: &str, back: Option<(&str, &str)>) -> Response {
    let mut pg = Page::new(title, "auto", None);
    pg.noindex = true;
    pg.tools.extend(["auto_manage_status", "auto_manage_setup", "build_auto_manage"]);
    static J: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    pg.extra_js = Some(J.get_or_init(|| format!("{SIGN_JS}{JS}")));
    let back = back.map(|(href, label)| format!(r#"<a class="muted noembed" href="{href}">&larr; {label}</a>"#)).unwrap_or_default();
    let body = format!(
        r#"{}{STYLE}{back}<h1 class="sr emh">{title}</h1><div id="au" data-src="{}"><div class="skel" style="height:120px;margin:12px 0"></div><div class="skel" style="height:190px;margin:12px 0"></div></div><div id="au-msg" class="swmsg" role="status"></div>"#,
        super::portfolio_page::STYLE, esc(src)
    );
    ok(pg.render(&body), "no-store")
}

pub async fn page(h: HeaderMap) -> Response {
    if owner(&h).is_none() {
        let mut pg = Page::new("Auto rebalance", "auto", None);
        pg.noindex = true;
        return ok(pg.render(&format!(r#"{STYLE}<h1 class="sr">Auto rebalance</h1><section class="au-in"><b>Keep your pools in range</b><p>When the price leaves your range, we move the range to the price.</p>{}</section>"#, super::swap_page::connect_button("Connect wallet"))), "no-store");
    }
    shell("Auto rebalance", "/portfolio/auto/view", Some(("/portfolio", "Portfolio")))
}

/// `/portfolio/auto/start?chain=&id=&pm=`.
pub async fn start(h: HeaderMap, Query(qm): Q) -> Response {
    if owner(&h).is_none() {
        return page(h).await;
    }
    shell("Start auto rebalance", &format!("/portfolio/auto/start/view?chain={}&id={}&pm={}", urlenc(q(&qm, "chain")), urlenc(q(&qm, "id")), urlenc(q(&qm, "pm"))), Some(("/portfolio/auto", "Auto rebalance")))
}

/// One managed position: its state is always seen, the numbers and settings open.
fn job(p: &Value, chains: &Value, open: bool) -> String {
    let id = esc(s(p, "id"));
    let (active, staked) = (p["active"] == true, p["staked"] == true);
    let (name, chain) = s(p, "label").rsplit_once(" on ").unwrap_or((s(p, "label"), ""));
    let every: String = chains["checks"]["intervals"].as_array().into_iter().flatten().zip([5, 15, 30, 60, 240, 1440]).map(|(_, m)| format!(r#"<option value="{m}"{}>{}</option>"#, if p["intervalMin"] == m { " selected" } else { "" }, every(m))).collect();
    let spent = num(&p["spentBtb"]);
    let place = format!("chain={}&tokenId={}&positionManager={}", p["chainId"], urlenc(s(p, "tokenId")), urlenc(s(p, "positionManager")));
    let mut facts = vec![fact("Last check", &ago(&p["lastCheckedAt"])), fact("Next check", &if active { soon(&p["nextCheckAt"]) } else { "Paused".into() }), fact("Times moved", &big(num(&p["rebalances"])))];
    if p["compound"] == true || num(&p["compounds"]) > 0.0 {
        facts.push(fact("Compounded", &big(num(&p["compounds"]))));
    }
    facts.push(fact("Cost so far", &if spent > 0.0 { format!("{} BTB ({})", big(spent), dollars(num(&p["spentUsd"]))) } else { "Nothing".into() }));
    facts.push(fact("Each move", &format!("{} BTB", big(num(&p["rebalanceBtb"])))));
    let warn = p["costWarning"].as_str().map(|w| format!(r#"<p class="au-w">{}</p>"#, esc(w))).unwrap_or_default();
    format!(
        r#"<details class="au-j" data-id="{id}"{}><summary><span class="a"><b>{}</b><small>{} · #{}</small></span><span class="r">{}</span><span class="st {}">{}</span></summary><div class="au-b">{warn}<dl>{}</dl><div class="au-s"><div><b>Check</b><select data-set="every" data-row aria-label="Check how often">{every}</select></div><label><b>{}</b><input class="sw" type="checkbox" role="switch" data-set="compound" data-place="{}" data-staked="{staked}"{}></label></div><div class="au-c"><button type="button" class="btn" data-set="active" data-to="{}">{}</button><a class="btn" href="/lp/{}/{}?pm={}">{}</a><button type="button" class="btn" data-run="action=take_out&{}" data-then="left">Take out</button></div></div></details>"#,
        if open { " open" } else { "" }, esc(name), esc(chain), esc(s(p, "tokenId")), p["valueUsd"].as_f64().map(dollars).unwrap_or_default(), esc(s(p, "tone")), esc(s(p, "state")), facts.concat(),
        if staked { "Compound rewards" } else { "Compound fees" }, esc(&place), if p["compound"] == true { " checked" } else { "" },
        !active, if active { "Pause" } else { "Resume" },
        esc(&chain.split_whitespace().next().unwrap_or("").to_lowercase()), esc(&urlenc(s(p, "tokenId"))), esc(&urlenc(s(p, "positionManager"))), if staked { "Claim or unstake" } else { "Collect or stake" }, esc(&place)
    )
}

/// The BTB balance and the form that adds to it.
fn balance(r: &Value) -> String {
    let free = num(&r["freeActionsLeft"]);
    let known = r["btbBalance"].is_number();
    let chains = r["topUp"]["chains"].as_array().cloned().unwrap_or_default();
    // One list, "USDC on Base", dollars first: a network and a coin are one choice for the person who pays.
    let usd = |t: &str| t.starts_with("USD");
    let mut ways: Vec<(&Value, &str)> = chains.iter().flat_map(|c| c["tokens"].as_array().into_iter().flatten().filter_map(Value::as_str).map(move |t| (c, t))).collect();
    ways.sort_by_key(|(c, t)| (*t != "USDC", !usd(t), c["chainId"] != 8453));
    let opts: String = ways.iter().map(|(c, t)| format!(r#"<option value="{}:{}"{}>{} on {}</option>"#, c["chainId"], esc(t), if usd(t) { " data-usd" } else { "" }, esc(t), esc(s(c, "chain")))).collect();
    let picks: String = [5, 10, 25, 50].map(|n| format!(r#"<button type="button" class="btn" data-amt="{n}">${n}</button>"#)).concat();
    format!(
        r#"<div class="pf-tray au-bal"><div class="au-h"><div><small>BTB balance</small><b{}>{}</b><small>{}</small></div><button type="button" class="btn" data-open="au-pay" aria-expanded="false">Top up</button></div>
<form id="au-pay" hidden><div class="au-am"><input name="amount" inputmode="decimal" autocomplete="off" placeholder="0" aria-label="Amount to pay"><select name="way" aria-label="Pay with">{opts}</select></div><div class="au-q">{picks}</div><div class="au-tx" hidden><input name="tx" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="Transaction from your Safe" aria-label="Transaction from your Safe"><button type="button" class="btn" data-credit>Add</button></div><button type="submit" class="btn go">Pay</button><p id="au-get">${} or more. It is added by itself.</p></form></div>"#,
        if known { "" } else { r#" class="unk""# }, if known { big(num(&r["btbBalance"])) } else { "Not available now".into() },
        if free > 0.0 { format!("{} free move{} left", big(free), if free == 1.0 { "" } else { "s" }) } else { "Pays for checks and moves".into() },
        sig(num(&r["topUp"]["minUsd"]))
    )
}

/// What the owner's BTB smart wallets need from them, one line each.
fn upkeep(w: &Value) -> String {
    let row = |title: String, sub: &str, action: &str, label: &str| format!(r#"<div class="au-r"><span><b>{}</b><small>{}</small></span><button type="button" class="btn" data-run="action={action}&chain={}">{label}</button></div>"#, esc(&title), esc(sub), w["chainId"]);
    let mut out = String::new();
    if w["needsUpdate"] == true {
        out.push_str(&row(format!("Update on {}", s(w, "chain")), "Same address, same positions", "upgrade", "Update"));
    }
    if w["nearLimit"] == true {
        out.push_str(&row(format!("Daily limit on {}", s(w, "chain")), &format!("{} of {} actions used today", w["actionsToday"], w["actionsPerDay"]), "raise_limit", "Raise"));
    }
    out.push_str(&row(format!("Spare tokens on {}", s(w, "chain")), "Fees and rewards left in the BTB smart wallet", "send_leftovers", "Send to me"));
    out
}

fn view_html(r: &Value, setup: &Value) -> String {
    let jobs = r["positions"].as_array().cloned().unwrap_or_default();
    let list: String = jobs.iter().map(|p| job(p, setup, jobs.len() == 1)).collect();
    let mut h = balance(r);
    if !jobs.is_empty() {
        h.push_str(&format!(r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Looked after</h2></div><div class="pf-in">{list}</div></div>"#));
    }
    h.push_str(r#"<div id="au-more" data-src="/portfolio/auto/more"><div class="skel" style="height:96px;margin:14px 0"></div></div>"#);
    let care: String = r["smartWallets"].as_array().into_iter().flatten().map(upkeep).collect();
    if !care.is_empty() {
        h.push_str(&format!(r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Your BTB smart wallet</h2></div><div class="pf-in">{care}</div></div>"#));
    }
    h
}

/// `/portfolio/auto/view`: the balance and the positions, read live.
pub async fn view(State(app): State<App>, h: HeaderMap) -> Response {
    let Some(w) = owner(&h) else { return super::swap_page::fragment(note("Connect your wallet first.", true)) };
    let (r, setup) = futures::join!(api_uncounted(&app, "auto_manage_status", args(&[("address", json!(w)), ("live", json!(true))])), api_uncounted(&app, "auto_manage_setup", Map::new()));
    super::swap_page::fragment(match r {
        Ok(r) => view_html(&r, &setup.unwrap_or_default()),
        Err(e) => format!(r#"<div data-err>{}</div>"#, note(&e, true)),
    })
}

fn more_html(r: &Value) -> String {
    let rows: String = r["canStart"].as_array().into_iter().flatten().map(|p| {
        let inside = p["inSmartWallet"] == true;
        let st = if inside { ("wait", "In your BTB smart wallet, not looked after") } else if p["inRange"] == true { ("good", "In range") } else { ("wait", "Out of range") };
        format!(
            r#"<div class="au-r"><span><b>{}{}</b><small>{} · {} · #{}</small><span class="st {}">{}</span></span><a class="btn" href="/portfolio/auto/start?chain={}&id={}&pm={}">Start</a></div>"#,
            esc(s(p, "pair")), p["valueUsd"].as_f64().map(|v| format!(" <i>{}</i>", dollars(v))).unwrap_or_default(), esc(&shown_dex(s(p, "dex"))), esc(s(p, "chain")), esc(s(p, "tokenId")), st.0, st.1, slug(p), esc(&urlenc(s(p, "tokenId"))), esc(&urlenc(s(p, "positionManager")))
        )
    }).collect();
    if rows.is_empty() {
        let none = if r["positions"].as_array().is_some_and(|l| !l.is_empty()) { return String::new() } else { "No position on Base or Robinhood Chain that can be looked after." };
        return format!(r#"<div class="pf-tray"><div class="au-r"><span>{none}</span><a class="btn" href="/pools">Pools</a></div></div>"#);
    }
    format!(r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Can be looked after</h2></div><div class="pf-in">{rows}</div></div>"#)
}

/// `/portfolio/auto/more`: the positions that could be started. Slower, so on its own.
pub async fn more(State(app): State<App>, h: HeaderMap) -> Response {
    let Some(w) = owner(&h) else { return super::swap_page::fragment(String::new()) };
    super::swap_page::fragment(match api_uncounted(&app, "auto_manage_status", args(&[("address", json!(w)), ("canStart", json!(true))])).await {
        Ok(r) => more_html(&r),
        Err(e) => note(&e, true),
    })
}

/// Everything under auto rebalance at once, for the few who need it.
const ALL: &str = r#"<p class="au-t"><a href="/portfolio/auto">All auto rebalance positions</a></p>"#;

fn start_html(p: &Value, setup: &Value, status: &Value) -> String {
    let c = &setup["chains"][0];
    let pm = s(p, "positionManager").to_lowercase();
    let card = format!(r#"<div class="rows">{}</div>"#, super::portfolio_page::lp_card(p, false));
    if !c["positionManagers"].as_array().is_some_and(|l| l.iter().any(|x| *x == pm)) {
        return format!("{card}{}", note("Auto rebalance does not work with this DEX yet.", true));
    }
    if p["autoManaged"]["active"] == true {
        // Its settings, here: how often, compounding, pause, take out, and the BTB that pays for it.
        let job = status["positions"].as_array().into_iter().flatten().find(|j| j["chainId"] == p["chainId"] && s(j, "tokenId") == s(p, "tokenId") && s(j, "positionManager").to_lowercase() == pm);
        return match job {
            Some(j) => format!(r#"{card}<div class="pf-tray"><div class="pf-in">{}</div></div>{}{ALL}"#, self::job(j, setup, true), balance(status)),
            None => format!("{card}{ALL}"),
        };
    }
    let staked = p["staked"].is_object();
    let inside = s(p, "heldBy") != "wallet";
    let move_btb = num(&c["rebalanceBtb"]);
    let free = num(&status["freeActionsLeft"]);
    let every: String = setup["checks"]["intervals"].as_array().into_iter().flatten().zip([5, 15, 30, 60, 240, 1440]).map(|(i, m)| format!(r#"<option value="{m}" data-b="{} BTB a day"{}>{}</option>"#, big(num(&i["btbPerDay"])), if m == 60 { " selected" } else { "" }, every(m))).collect();
    let short = free <= 0.0 && status["btbBalance"].is_number() && num(&status["btbBalance"]) < move_btb;
    format!(
        r#"{card}<form id="au-start" class="pf-tray" data-chain="{}" data-id="{}" data-pm="{}"><div class="au-r"><span><b>Check</b><small id="au-day"></small></span><select name="every" data-row aria-label="Check how often">{every}</select></div>{}<div class="au-r"><span><b>Each move</b><small>Only when it happens</small></span><span class="n">{} BTB<small>{}</small></span></div></form>{}<p class="au-t">It sits in a smart wallet only you can withdraw from. After 10 minutes out of range it is moved next to the price, with the same width. Nothing is swapped.</p>{}<button type="submit" form="au-start" class="btn go au-go">Start</button>{}"#,
        p["chainId"], esc(s(p, "tokenId")), esc(&pm),
        if staked { String::new() } else { format!(r#"<div class="au-r"><span><b>Compound fees</b><small>From {}, at most every 6 hours</small></span><input class="sw" type="checkbox" role="switch" name="compound" aria-label="Compound fees"></div>"#, dollars(num(&c["compoundMinUsd"]))) },
        big(move_btb), dollars(num(&c["rebalanceUsd"])),
        balance(status),
        if short { r#"<p class="au-w">A move costs more than you have. It is checked, and moved once you top up.</p>"# } else { "" },
        if inside { r#"<details class="au-p"><summary>Using a Safe?</summary><div class="au-f two"><input name="tx" form="au-start" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="Transaction that moved it in" aria-label="Transaction that moved it in"></div></details>"# } else { "" }
    )
}

/// `/portfolio/auto/start/view`: the position, the settings and what it costs.
pub async fn start_view(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some(w) = owner(&h) else { return super::swap_page::fragment(note("Connect your wallet first.", true)) };
    let (p, setup, status) = futures::join!(
        api_uncounted(&app, "position_details", args(&[("chain", json!(q(&qm, "chain"))), ("wallet", json!(w)), ("tokenId", json!(q(&qm, "id"))), ("positionManager", json!(q(&qm, "pm")))])),
        api_uncounted(&app, "auto_manage_setup", args(&[("chain", json!(q(&qm, "chain")))])),
        api_uncounted(&app, "auto_manage_status", args(&[("address", json!(w)), ("live", json!(true))]))
    );
    super::swap_page::fragment(match p {
        Ok(p) => start_html(&p, &setup.unwrap_or_default(), &status.unwrap_or_default()),
        Err(e) => format!(r#"<div data-err>{}</div><a class="btn" href="/portfolio/auto">Back</a>"#, note(&e, true)),
    })
}

/// `/portfolio/auto/build`: the steps of one action, ready for the page to send to the wallet.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let reply = |st: StatusCode, v: Value| (st, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    let Some(w) = owner(&h) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect your wallet first." })) };
    let mut a = args(&["action", "chain", "tokenId", "positionManager", "token", "amount"].map(|k| (k, json!(q(&qm, k)))));
    a.insert("wallet".into(), json!(w));
    match api_uncounted(&app, "build_auto_manage", a).await {
        Ok(r) if r["ready"] == true => reply(StatusCode::OK, json!({ "ready": true, "wallet": w })),
        Ok(r) => super::swap_page::plan_response(&app, &w, &r).await,
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

const STYLE: &str = r#"<style>
.au-in{max-width:440px;margin:clamp(8px,3vh,28px) auto 0;text-align:center}.au-in b{font-size:var(--t-title2);font-weight:600}.au-in p{color:var(--mute);margin:8px 0 20px}.au-in .btn{width:100%;height:var(--ctl-l);font-size:var(--t-head)}
#au [hidden]{display:none!important}#au>.rows:first-child{margin-top:12px}#au-pay>.btn.go{background:var(--text);color:var(--bg);border:0;font-weight:600}
.au-h,.au-r{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:14px 16px}.au-h>div{display:grid;gap:2px;min-width:0}.au-h b{font-size:var(--t-title);font-weight:600;font-variant-numeric:tabular-nums;line-height:1.15;overflow-wrap:anywhere}
#au small{display:block;font-size:var(--t-foot);color:var(--mute);font-weight:400}.au-r+.au-r,.au-j+.au-j{border-top:1px solid var(--line)}.au-r>span:first-child{min-width:0;overflow-wrap:anywhere}.au-r b,.au-j b{font-weight:600}.au-r i{font-style:normal;font-weight:400;color:var(--soft)}.au-r .btn,.au-h .btn{flex:none}.au-r .n{text-align:right;font-variant-numeric:tabular-nums;font-weight:600}
.st{display:block;font-size:var(--t-sub);color:var(--mute);margin-top:2px}.st.good{color:var(--green)}.st.wait,.st.off{color:var(--amber)}
.au-j summary{display:grid;grid-template-columns:minmax(0,1fr) auto 14px;gap:2px 12px;align-items:center;padding:14px 16px;cursor:pointer;list-style:none}.au-j summary::-webkit-details-marker{display:none}.au-j summary:after{content:"";grid-area:1/3;width:7px;height:7px;border:solid var(--mute);border-width:0 2px 2px 0;transform:rotate(45deg);margin:-4px 0 0 2px}.au-j[open] summary:after{transform:rotate(-135deg);margin-top:4px}.au-j .r{font-variant-numeric:tabular-nums}.au-j .st{grid-column:1/-1}
.au-b{padding:0 16px 16px;display:grid;gap:12px}.au-b dl{display:grid;grid-template-columns:repeat(auto-fit,minmax(130px,1fr));gap:12px;margin:4px 0}.au-b dt{font-size:var(--t-foot);color:var(--mute)}.au-b dd{margin:2px 0 0;font-variant-numeric:tabular-nums}
.sw{appearance:none;-webkit-appearance:none;position:relative;flex:none;width:51px;height:31px;margin:0;border:0;border-radius:999px;background:var(--line2);cursor:pointer;transition:background .2s}.sw::after{content:"";position:absolute;top:2px;left:2px;width:27px;height:27px;border-radius:50%;background:#fff;box-shadow:0 2px 6px rgba(0,0,0,.2);transition:transform .2s}.sw:checked{background:var(--green)}.sw:checked::after{transform:translateX(20px)}.sw:focus-visible{outline:2px solid var(--blue);outline-offset:2px}
.au-c{display:flex;flex-wrap:wrap;gap:8px}.au-c .btn{flex:1 1 130px;height:var(--ctl)}.au-c select,.au-c .tbp{flex:1 1 150px;min-width:0;justify-content:center}
#au-pay{display:grid;gap:12px;padding:0 16px 16px}.au-f{display:grid;grid-template-columns:minmax(0,1.3fr) minmax(0,.8fr) minmax(0,1.2fr);gap:8px}.au-f.two{grid-template-columns:minmax(0,1fr) auto}.au-f input,.au-f select{width:100%;min-width:0;height:44px;box-sizing:border-box}.au-f .btn{height:44px}#au-get{margin:0;color:var(--mute);font-size:var(--t-sub)}.au-am{display:flex;align-items:center;gap:10px;padding:10px 10px 10px 16px;border-radius:var(--r);background:var(--fill)}.au-am input,.au-am input:focus{flex:1;min-width:0;width:100%;height:var(--ctl);padding:0;border:0;outline:0;box-shadow:none;background:none;font-size:var(--t-title)!important;font-weight:600;font-variant-numeric:tabular-nums}.au-am .tbf{flex:none;max-width:62%}.au-am .tbf>.tbp{background:var(--card)}.au-q{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:8px}.au-q .btn{padding:0}.au-tx{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:8px}#au-get{text-align:center}#au b.unk{font-size:var(--t-body);color:var(--soft);line-height:1.5}#au:has(#au-pay:not([hidden])) :is(.au-go,.au-t,.au-w){display:none!important}.au-s{border-radius:var(--r-in);background:var(--fill)}.au-s>*{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:52px;padding:0 14px}.au-s>*+*{border-top:1px solid var(--line)}.au-s b{font-weight:400}
#au-pay>.btn,.au-go{width:100%;height:var(--ctl-l);font-size:var(--t-head)}.au-p summary{cursor:pointer;color:var(--mute);font-size:var(--t-sub);padding:8px 0}
.au-w{margin:0;color:var(--amber);font-size:var(--t-sub)}.au-t{margin:0 0 14px;color:var(--mute);font-size:var(--t-sub)}.au-t+.au-w{margin-bottom:14px}#au-start{margin-bottom:14px}#au .rng{max-width:none}
</style>"#;

/// Signs the connected wallet in, for what only an owner may see or change.
pub(super) const SIGN_JS: &str = r##"if(!window.btbSignIn)window.btbSignIn=async function(say){var e=window.ethereum,me=((document.cookie.match(/btb_wallet=(\w+)/)||[])[1]||'').toLowerCase();if(!e)throw new Error('No wallet found in this browser. Open this page in your wallet app.');
var J=function(u,b){return fetch(u,b?{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify(b)}:{cache:'no-store'}).then(function(x){return x.json().catch(function(){return{}}).then(function(j){j.status=x.status;return j})})},bad=function(j){return new Error((typeof j.error==='string'&&j.error)||'Could not sign in. Try again.')};
var a=((await e.request({method:'eth_requestAccounts'}))[0]||'').toLowerCase();
if(a===me){say('Sign in once with your wallet. It is free.');var m=await J('/api/v1/auth/message?wallet='+a),s=await e.request({method:'personal_sign',params:[m.message,a]}),x=await J('/api/v1/auth/verify',{wallet:a,signature:s});if(!x.ok)throw bad(x);say('');return}
/* The wallet of the site is a Safe and an owner of it is connected. The secret stays here; the signed text holds only its hash. */
var K='btb-safe:'+me,p=null;try{p=JSON.parse(localStorage.getItem(K))}catch(_){}if(p&&Date.now()-p.issuedAt>828e5)p=null;
var done=function(){try{localStorage.removeItem(K)}catch(_){}say('')},hex=function(b){return Array.from(new Uint8Array(b),function(n){return('0'+n.toString(16)).slice(-2)}).join('')};
var r=null;if(p){say('Looking for the other signatures...');r=await J('/api/v1/auth/safe',p);if(r.ok){done();return}if(r.status===410)p=null;else if(!r.waiting)throw bad(r)}
if(!p){say('Checking your Safe...');var secret=hex(crypto.getRandomValues(new Uint8Array(32))),code=hex(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(secret))),q=await J('/api/v1/auth/safe?wallet='+me+'&code='+code);
 if(q.error)throw bad(q);if(!q.safe)throw new Error('Switch your wallet to '+me.slice(0,6)+'...'+me.slice(-4)+' and try again.');
 if(!q.owners.some(function(o){return o.toLowerCase()===a}))throw new Error('Connect the wallet of an owner of this Safe and try again.');
 var id='0x'+q.chainId.toString(16);if(String(await e.request({method:'eth_chainId'})).toLowerCase()!==id)try{await e.request({method:'wallet_switchEthereumChain',params:[{chainId:id}]})}catch(x2){if(x2.code===4001)throw x2;throw new Error('Change the network in your wallet to '+q.chainName+' and try again.')}
 say('Sign in once as an owner of your Safe. It is free.');var sg=await e.request({method:'eth_signTypedData_v4',params:[a,JSON.stringify(q.typedData)]});
 p={wallet:me,chainId:q.chainId,issuedAt:q.issuedAt,secret:secret};r=await J('/api/v1/auth/safe',Object.assign({signature:sg},p));if(r.ok){done();return}if(!r.waiting)throw bad(r);try{localStorage.setItem(K,JSON.stringify(p))}catch(_){}}
for(var i=0;i<100;i++){say(r.signed+' of '+r.needed+' owners signed on '+r.chainName+'. The others confirm it in the Safe app, under Messages.','',r.link);await new Promise(function(f){setTimeout(f,6000)});var n=await J('/api/v1/auth/safe',p).catch(function(){return null});if(!n)continue;if(n.ok){done();return}if(n.waiting)r=n;else if(n.status<500&&n.status!==409)throw bad(n)}
throw new Error('Still waiting for the other owners. Once they confirmed, press the button again. You do not sign twice.')};
"##;

/// The owner's own names for their positions, on every card under `el` that carries `data-nm`. Without the endpoint, or
/// signed out, nothing shows. Answers with the server's status, so a page knows whether names can be set.
pub(super) const NAMES_JS: &str = r##"if(!window.btbNames)window.btbNames=async function(el,fresh){var U='/api/v1/positions/labels',c=window.__btbNm;if(!c||fresh||Date.now()-c.at>30000)c=window.__btbNm={at:Date.now(),p:fetch(U,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.ok?x.json().then(function(j){return{s:200,j:j}}):{s:x.status}}).catch(function(){return{s:0}})};
var r=await c.p,mine=r.j&&document.cookie.toLowerCase().indexOf('btb_wallet='+String(r.j.address).toLowerCase())>=0,l=mine&&r.j.labels||[];
el.querySelectorAll('[data-nm]').forEach(function(x){var k=x.dataset.nm.split(':'),h=l.filter(function(n){return String(n.chainId)===k[0]&&String(n.tokenId)===k[1]&&(!n.positionManager||n.positionManager.toLowerCase()===k[2])}).sort(function(a,b){return(b.positionManager?1:0)-(a.positionManager?1:0)})[0],s=x.querySelector('.nm');if(s){s.dataset.v=h?h.label:'';s.textContent=h?h.label+' · ':''}});return r.s};
"##;

/// Settings are saved with the wallet's sign-in; a payment or a move that was sent is kept in the browser until the server
/// has it, so closing the page loses nothing.
const JS: &str = r##"(function(){var r=document.getElementById('au');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},K='btb-auto',busy=false;
function say(t,c,link){var m=$('au-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'');if(link){var a=document.createElement('a');a.href=link;a.textContent=' Open';m.appendChild(a)}}
function sleep(t){return new Promise(function(f){setTimeout(f,t)})}
function me(){return ((document.cookie.match(/btb_wallet=(\w+)/)||[])[1]||'').toLowerCase()}
function kept(){try{return(JSON.parse(localStorage.getItem(K))||[]).filter(function(x){return Date.now()-x.at<1728e5})}catch(e){return[]}}
function save(l){try{localStorage.setItem(K,JSON.stringify(l.slice(-20)))}catch(e){}}
function keep(x){x.at=x.at||Date.now();save(kept().filter(function(y){return y.key!==x.key}).concat([x]))}
function drop(k){save(kept().filter(function(y){return y.key!==k}))}
async function post(u,b,sign){var x,j;try{x=await fetch(u,{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify(b)});j=await x.json().catch(function(){return{}})}catch(e){var n=new Error('No connection. Try again.');n.later=true;throw n}
 if(x.ok)return j;if(x.status===401&&sign){await window.btbSignIn(say);return post(u,b,false)}
 var e2=new Error((j.error&&j.error.message)||j.error||'That did not work');e2.later=x.status===409||x.status===429||x.status>=500;e2.auth=x.status===401;throw e2}
/* The chain a server reads can be a moment behind the wallet. */
async function again(f,n){for(var i=0;;i++){try{return await f()}catch(e){if(!e.later||i>=n)throw e;await sleep(1500)}}}
function fill(){return fetch(r.dataset.src,{credentials:'same-origin',cache:'no-store'}).then(function(x){if(!x.ok)throw 0;return x.text()}).then(function(h){
 var open=[].map.call(r.querySelectorAll('details[open][data-id]'),function(d){return d.dataset.id});r.innerHTML=h;open.forEach(function(i){var d=r.querySelector('details[data-id="'+i+'"]');if(d)d.open=true});
 day();var m=$('au-more');if(m)fetch(m.dataset.src,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.text()}).then(function(t){m.innerHTML=t}).catch(function(){m.innerHTML=''})
 }).catch(function(){r.innerHTML='<div class="pad muted">Could not load this. Check your connection and reload.</div>'})}
function day(){var f=$('au-start');if(f)$('au-day').textContent=f.every.selectedOptions[0].dataset.b}
/* The button says what is paid; the dollar amounts only where the coin is a dollar. */
function pay(){var f=$('au-pay');if(!f)return;var o=f.way.selectedOptions[0],n=f.amount.value.trim();f.querySelector('.au-q').hidden=!('usd' in o.dataset);f.querySelectorAll('[data-amt]').forEach(function(x){x.classList.toggle('on',x.dataset.amt===n)});f.querySelector('[type=submit]').textContent=+n.replace(',','.')>0?'Pay '+n+' '+f.way.value.split(':')[1]:'Pay'}
r.addEventListener('input',function(e){if(e.target.name==='amount')pay()});
async function plan(q){var x=await fetch('/portfolio/auto/build?'+q,{credentials:'same-origin',cache:'no-store'}),j=await x.json();if(!x.ok)throw new Error(j.error||'Could not build it');return j}
/* Builds, signs and sends. False when a Safe has to sign on its own page. */
async function run(q,b,sent){var go=function(t){b.textContent=t};go('Preparing...');var P=await plan(q);if(P.ready)return true;
 if(P.fallback){say('Your Safe signs on its own page. Come back here after.','',P.fallback);return false}
 if(P.warnings&&P.warnings.length)say(P.warnings.join(' '));await window.btbRun(P,{go:go,say:say,sent:sent});fetch('/swap/done',{credentials:'same-origin'});try{window.parent.__drDirty=1}catch(_){}return true}
async function act(b,f){if(busy)return;busy=true;var o=b.innerHTML;b.disabled=true;say('');try{await f()}catch(e){say(e&&e.code===4001?'Cancelled in your wallet.':((e&&(e.shortMessage||e.message))||'Stopped'),'err')}finally{busy=false;b.innerHTML=o;b.disabled=false}}
/* Asked again only while the chain catches up; what can never be credited is not kept. */
var never=/already credited|failed on chain|day old|was sent to the BTB Safe|Pay at least|Pay straight|not a transaction hash|accepted on/i;
async function credit(x){for(var i=0;i<40;i++){try{var d=await post('/api/v1/btb-balance/topup',{chainId:x.chain,tx:x.tx});drop(x.key);return d}catch(e){if(never.test(e.message)){drop(x.key);if(/already credited/i.test(e.message))return{};throw e}if(i===39)throw e;await sleep(3000)}}}
function added(d){say(d.creditedBtb?d.creditedBtb.toLocaleString('en-US')+' BTB added.':'That payment is in your balance.','ok');return fill()}
async function begin(x,sign){var d=await again(function(){return post('/api/v1/auto-manage/start',x.body,sign)},14);drop(x.key);return d}
r.addEventListener('click',function(e){var b=e.target.closest('button');if(!b)return;
 if(b.dataset.open){var f=$(b.dataset.open);f.hidden=!f.hidden;b.setAttribute('aria-expanded',!f.hidden);b.textContent=f.hidden?'Top up':'Cancel';if(!f.hidden){pay();f.amount.focus({preventScroll:true});f.parentNode.scrollIntoView({behavior:'smooth',block:'center'})}return}
 if(b.dataset.amt){var a=$('au-pay').amount;a.value=b.dataset.amt;pay();return}
 var card=b.closest('[data-id]');
 if(b.dataset.set==='active')act(b,async function(){await post('/api/v1/auto-manage/'+card.dataset.id,{active:b.dataset.to==='true'},true);await fill();say('Saved.','ok')});
 else if(b.dataset.run)act(b,async function(){if(!await run(b.dataset.run,b))return;if(b.dataset.then==='left'){b.textContent='Finishing...';await again(function(){return post('/api/v1/auto-manage/'+card.dataset.id+'/left',{})},14).catch(function(){})}await fill();say('Done.','ok')});
 else if('credit' in b.dataset)act(b,async function(){var f=$('au-pay'),t=f.tx.value.trim();if(!/^0x[0-9a-fA-F]{64}$/.test(t)){f.tx.setAttribute('aria-invalid','true');throw new Error('Paste the whole transaction hash.')}f.tx.removeAttribute('aria-invalid');var x={key:'p'+t,kind:'pay',chain:+f.way.value.split(':')[0],tx:t};keep(x);b.textContent='Checking...';await added(await credit(x))})});
r.addEventListener('change',function(e){var t=e.target;
 if(t.name==='way'){t.form.amount.value='';pay();return}
 if(t.name==='every'&&t.form){day();return}
 var card=t.closest('[data-id]');if(!card||!t.dataset.set||busy)return;
 act(t,async function(){var b={};try{if(t.dataset.set==='every')b.every=+t.value;else{b.compound=t.checked;
  if(t.checked&&t.dataset.staked==='true'){var ghost={};if(!await run('action=allow_reward_sales&'+t.dataset.place,ghost)){t.checked=false;return}}}
  await post('/api/v1/auto-manage/'+card.dataset.id,b,true)}catch(x){await fill();throw x}await fill();say('Saved.','ok')})});
r.addEventListener('submit',function(e){e.preventDefault();var f=e.target,b=f.id==='au-pay'?f.querySelector('[type=submit]'):r.querySelector('.au-go');
 if(f.id==='au-pay')act(b,async function(){var n=f.amount.value.trim().replace(',','.');if(!(+n>0)){f.amount.setAttribute('aria-invalid','true');throw new Error('Enter an amount.')}f.amount.removeAttribute('aria-invalid');
   var x=null,w=f.way.value.split(':'),chain=+w[0];var sent=await run('action=top_up&chain='+chain+'&token='+encodeURIComponent(w[1])+'&amount='+encodeURIComponent(n),b,function(h){x={key:'p'+h,kind:'pay',chain:chain,tx:h};keep(x)});if(!sent)f.querySelector('.au-tx').hidden=false;
   if(x){b.textContent='Adding BTB...';say('Paid. Adding your BTB.');await added(await credit(x))}});
 if(f.id==='au-start')act(b,async function(){var d=f.dataset,body={wallet:me(),chainId:+d.chain,positionManager:d.pm,tokenId:d.id,every:+f.every.value,compound:!!(f.compound&&f.compound.checked),tx:[]},x={key:'s'+d.chain+d.pm+d.id,kind:'start',body:body};
   if(f.tx&&f.tx.value.trim())body.tx.push(f.tx.value.trim());
   if(!await run('action=start&chain='+d.chain+'&tokenId='+d.id+'&positionManager='+d.pm,b,function(h){body.tx.push(h);body.tx=body.tx.slice(-8);keep(x)}))return;
   b.textContent='Starting...';say('');await begin(x,true);try{window.parent.__drDirty=1}catch(_){}await fill();say('Auto rebalance is on.','ok')})});
fill().then(async function(){var l=kept().filter(function(x){return x.kind==='pay'||x.body.wallet===me()});if(!l.length||busy)return;
 for(var i=0;i<l.length;i++){var x=l[i];try{if(x.kind==='pay'){say('Adding your payment...');await added(await credit(x))}else{await begin(x,false);await fill();say('Auto rebalance is on.','ok')}}catch(e){if(x.kind==='start'){if(e.later){say('');continue}drop(x.key)}say(e.message,'err')}}})
})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> Value {
        json!({ "btbBalance": 12345.6, "freeActionsLeft": 0, "topUp": crate::btbbal::accepted(), "smartWallets": [{ "chainId": 8453, "chain": "Base", "needsUpdate": true, "nearLimit": true, "actionsToday": 120, "actionsPerDay": 150 }],
            "positions": [{ "id": "btb_1", "label": "WETH / USDC on Base", "chainId": 8453, "tokenId": "7", "positionManager": "0xab", "staked": true, "active": true, "state": "In range, earning.", "tone": "good", "intervalMin": 60,
                "nextCheckAt": "2099-01-01T00:00:00.000Z", "rebalances": 5, "compound": true, "compounds": 2, "spentBtb": 3400, "spentUsd": 0.1, "rebalanceBtb": 3333, "valueUsd": 214.5 }] })
    }

    #[test]
    fn shows_the_jobs_and_the_way_out() {
        let setup = crate::autotools::setup(&Map::new()).ok().unwrap();
        let h = view_html(&status(), &setup);
        for want in ["12,345", "Pays for checks and moves", "WETH / USDC", "In range, earning.", r#"<option value="60" selected>Every hour<"#, "3,400 BTB ($0.10)", "action=take_out&chain=8453&amp;tokenId=7", ">Pause<", "Compound rewards", "Update on Base", "120 of 150", r#"value="8453:USDC" data-usd>USDC on Base"#, r#"href="/lp/base/7?pm=0xab""#] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        let mut off = status();
        off["positions"][0]["active"] = json!(false);
        off["freeActionsLeft"] = json!(1);
        let h = view_html(&off, &setup);
        assert!(h.contains(">Resume<") && h.contains("1 free move left"));
    }

    #[test]
    fn a_start_shows_its_price_or_why_not() {
        let setup = crate::autotools::setup(&args(&[("chain", json!("base"))])).ok().unwrap();
        let p = json!({ "tokenId": "7", "chainId": 8453, "chain": "Base", "positionManager": crate::autolp::plan::AERO_PM, "pair": "WETH-USDC", "dex": "Aero", "heldBy": "wallet", "valueUsd": 5.0, "inRange": true });
        let h = start_html(&p, &setup, &json!({ "btbBalance": 5, "freeActionsLeft": 0 }));
        for want in ["3,333 BTB", "$0.10", "24 BTB a day", "Compound fees", "From $0.50", "A move costs more than you have", r#"data-chain="8453""#] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("Using a Safe"));
        let mut q = p.clone();
        q["positionManager"] = json!("0x1111111111111111111111111111111111111111");
        assert!(start_html(&q, &setup, &json!({})).contains("does not work with this DEX"));
        q = p.clone();
        q["autoManaged"] = json!({ "active": true });
        let on = json!({ "btbBalance": 900, "freeActionsLeft": 0, "topUp": crate::btbbal::accepted(), "positions": [{ "id": "btb_9", "label": "WETH / USDC on Base", "chainId": 8453, "tokenId": "7", "positionManager": crate::autolp::plan::AERO_PM.to_uppercase(), "active": true, "state": "In range, earning.", "tone": "good", "intervalMin": 60 }] });
        let h = start_html(&q, &setup, &on);
        for want in [r#"data-id="btb_9""#, ">Pause<", "action=take_out", "Top up", r#"href="/portfolio/auto""#] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("au-start"));
        assert!(more_html(&json!({ "positions": [], "canStart": [] })).contains("/pools"));
        assert!(more_html(&json!({ "positions": [{}], "canStart": [] })).is_empty());
        assert!(more_html(&json!({ "canStart": [{ "chain": "Robinhood Chain", "tokenId": "9", "positionManager": "0xcd", "pair": "A-B", "dex": "UP", "inSmartWallet": true }] })).contains("start?chain=robinhood&id=9&pm=0xcd"));
    }
}
