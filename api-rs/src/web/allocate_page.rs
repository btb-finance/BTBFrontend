//! The Aero votes page (`/allocate`): the connected wallet's staked AERO (sAERO) with its votes, what they earn and what
//! there is to claim, and every pool ranked by what votes would earn there.
//!
//! The page holds no numbers of its own: `aero_positions` reads the wallet, `aero_allocate` ranks pools and values a
//! split, `build_aero_allocate` and `build_aero_claim` build and dry run; the person signs in their own wallet.

use super::*;
use super::portfolio_page::{dollars, sig};

const CHAINS: [(&str, &str); 8] = [("base", "Base"), ("all", "All chains"), ("ethereum", "Ethereum"), ("optimism", "Optimism"), ("arbitrum", "Arbitrum"), ("ink", "Ink"), ("robinhood", "Robinhood"), ("arc", "Arc")];

const SORTS: [(&str, &str); 4] = [("apr", "You earn"), ("now", "APR now"), ("pays", "Pool pays"), ("saero", "sAERO there")];
const MINS: [(&str, &str); 4] = [("0", "Any size"), ("10000", "10K+ sAERO"), ("100000", "100K+ sAERO"), ("1000000", "1M+ sAERO")];
const PER_PAGE: usize = 50;

const STYLE: &str = r#"<style>
.alamt{display:flex;align-items:center;gap:8px;height:var(--ctl);padding:0 14px;border:0;border-radius:999px;background:var(--fill);color:var(--mute);font-size:var(--t-sub);font-weight:600;white-space:nowrap}.alamt:focus-within{box-shadow:0 0 0 2px var(--blue)}.alamt input{width:96px;border:0!important;outline:0;background:none!important;box-shadow:none!important;padding:0!important;height:100%;color:var(--text);font:inherit;text-align:right}
.alchips{display:flex;flex-wrap:wrap;gap:8px;padding:2px 0 8px}.alchips a{height:34px;padding:0 12px;display:flex;align-items:center;border-radius:99px;border:1px solid var(--line);color:var(--soft);font-weight:600;font-size:var(--t-sub)}.alchips a.on{background:var(--card2);color:var(--text);border-color:var(--blue)}
.alsp{padding:0 0 4px}.alsp .pc{position:relative;min-height:60px;padding:10px 18px;box-sizing:border-box}.alsp .pc+.pc::before{content:"";position:absolute;top:0;left:18px;right:0;border-top:.5px solid var(--sep)}.alsp .pc>b{margin-left:auto;font-size:var(--t-head);font-variant-numeric:tabular-nums}
#av-msg:empty{display:none}table.votes .warn{color:var(--amber)}body:not(:has(#aved)) table.votes :is(th,td):last-child{display:none}
.avc.slim{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;padding:12px 16px;margin:0 0 12px}.avc.slim p{margin:0;flex:1 1 260px;color:var(--mute);font-size:var(--t-sub)}
.avc.slim{border-radius:var(--r);background:var(--card)}#avc{margin:0 0 12px}#avc.avcl{max-width:520px;margin:0 auto}.avtop{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));border-radius:var(--r);background:var(--card)}.avtop .avr{display:flex;align-items:center;gap:12px;min-height:68px;padding:10px 14px 10px 18px;box-sizing:border-box}.avtop .avr+.avr{border-left:.5px solid var(--sep)}.avtop .avr b{font-size:var(--t-head)}.avtop .avr small{display:block;color:var(--mute);font-size:var(--t-foot)}#avc .avtop .btn{display:inline-flex;align-items:center;width:auto;height:36px!important;min-height:36px;margin:0;padding:0 16px;border-radius:999px;color:var(--text)}@media (max-width:640px){.avtop{grid-template-columns:minmax(0,1fr)}.avtop .avr+.avr{margin-left:18px;padding-left:0;border-left:0;border-top:.5px solid var(--sep)}}#avc h2{margin:0;font-size:var(--t-title2)}#avc .avh{padding:18px 4px 14px;text-align:center}#avc .avh .k{color:var(--mute);font-size:var(--t-body)}#avc .avh .v{margin:4px 0;font-size:clamp(44px,8vw,64px);font-weight:600;letter-spacing:var(--tight);line-height:1.05;font-variant-numeric:tabular-nums}#avc .avh p{margin:0;color:var(--mute);font-size:var(--t-sub)}
#avc h3{margin:28px 0 8px;padding:0 18px;font-size:var(--t-foot);font-weight:400;color:var(--mute)}#avc .note1{margin:10px 0 0;padding:0 18px;color:var(--mute);font-size:var(--t-foot);line-height:1.45}
.avb{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:8px;margin-top:12px}.avb .btn{height:var(--ctl);border-radius:999px}.avb .go{grid-column:1/-1;height:var(--ctl-l);font-size:var(--t-head)}
#avc .glist .avr{display:flex;align-items:center;justify-content:flex-start;gap:12px;min-height:62px}.avr>.w{flex:1;min-width:0}.avr b{display:block;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.avr small{margin-top:1px}.avr .e{flex:none;text-align:right;font-variant-numeric:tabular-nums}.avr :is(.pl,.pf-ico){flex:none}
.avr label{display:flex;align-items:center;flex:none;gap:2px;width:76px;height:38px;padding:0 12px;box-sizing:border-box;border-radius:999px;background:var(--fill);color:var(--mute)}.avr input{width:100%;min-width:0;height:100%!important;padding:0!important;border:0!important;outline:0;background:none!important;box-shadow:none!important;color:var(--text);text-align:right;font:inherit;font-weight:600}.avr label:focus-within{box-shadow:0 0 0 2px var(--blue)}
.avr .btn{flex:none;display:grid;place-items:center;width:28px;height:28px!important;min-height:0;margin-left:-2px;padding:0;border-radius:50%;background:var(--fill);color:var(--mute)}.avr .btn svg{width:12px;height:12px}.glist>.avsum{font-size:var(--t-sub)}.avsum .bad{color:var(--red)}
.pf-ico{position:relative;display:inline-grid;place-items:center;width:32px;height:32px;border-radius:50%;background:var(--fill);font-size:var(--t-cap);font-weight:600}.pf-ico em{font-style:normal}.pf-ico>img:not(.pf-chb){position:absolute;inset:0;width:100%;height:100%;border-radius:50%;object-fit:cover}.pf-ico .pf-chb{position:absolute;right:-3px;bottom:-3px;width:14px;height:14px;border-radius:50%;border:1.5px solid var(--card);background:var(--card)}
.avsh{display:none}#avbar{position:fixed;z-index:59;left:50%;bottom:calc(20px + env(safe-area-inset-bottom));transform:translateX(-50%);display:flex;align-items:center;justify-content:space-between;gap:16px;width:min(420px,calc(100vw - 24px));box-sizing:border-box;padding:8px 8px 8px 20px;border-radius:999px;background:var(--mat);-webkit-backdrop-filter:blur(24px) saturate(180%);backdrop-filter:blur(24px) saturate(180%);box-shadow:0 8px 30px rgba(0,0,0,.28);font-size:var(--t-sub);font-weight:600}#avbar[hidden]{display:none}#avbar small{display:block;color:var(--mute);font-size:var(--t-foot);font-weight:400}#avbar .btn{height:40px;padding:0 20px}@media (min-width:1001px){#avbar{left:calc(50% + 116px)}}@media (max-width:1000px){#avbar{bottom:calc(74px + env(safe-area-inset-bottom))}}
html.avup{overflow:hidden}html.avup .shell{z-index:99}html.avup #avbar{display:none}html.avup #avbox::before{content:"";position:fixed;inset:0;z-index:-1;background:rgba(0,0,0,.45)}html.avup #avbox{position:fixed;inset:0;z-index:97;display:flex;flex-direction:column;justify-content:flex-end;align-items:center;padding-top:60px;box-sizing:border-box}html.avup #avbox>*{width:100%;max-width:520px;box-sizing:border-box;margin:0;padding:0 16px;background:var(--sh)}html.avup #avbox .avsh{display:flex;align-items:center;justify-content:space-between;flex:none;height:60px;border-radius:var(--r) var(--r) 0 0;font-size:var(--t-head)}.avsh b{font-weight:600}.avsh button{display:grid;place-items:center;width:30px;height:30px;padding:0;border:0;border-radius:50%;background:var(--fill);color:var(--mute);cursor:pointer}.avsh svg{width:12px;height:12px}html.avup #avbox>.avl{width:calc(100% - 32px);max-width:488px;margin:0 16px;padding:0;overflow-y:auto;background:var(--cell);box-shadow:0 -20px 0 16px var(--sh),0 20px 0 16px var(--sh)}html.avup #avbox>:not(.avl){position:relative;z-index:1}table.votes :is(th,td):last-child{text-align:right}#avbox{display:none}body:has(#avc) .bsp{display:none}.avsh button{height:30px!important;min-height:0!important}html.avup #avbox .avend{padding:0}html.avup #avbox .note1{padding:12px 20px 0}html.avup #avbox .note1:last-child{padding-bottom:calc(20px + env(safe-area-inset-bottom))}html.avup #avbox .avb{padding:14px 16px calc(20px + env(safe-area-inset-bottom))}@media (min-width:641px){html.avup #avbox{justify-content:center}html.avup #avbox .avend{border-radius:0 0 var(--r) var(--r)}}
.vbase{display:none}body:has(#aved) .vbase{display:inline}table.votes [data-add].in{background:var(--blue-soft);color:var(--blue)}
@media (max-width:640px){.avc.slim{padding:16px 18px}}
@media (max-width:820px){table.votes.votes tr{padding:10px 14px!important;gap:6px 12px}table.votes td:first-child{grid-column:1/3!important}table.votes td:nth-child(2){grid-column:1}table.votes.votes td.acts{grid-column:3;grid-row:1;justify-self:end;align-self:center;margin:0}table.votes.votes td.acts .btn{flex:none;height:34px;min-height:0;padding:0 13px;border-radius:999px;font-size:var(--t-sub)}table.votes td[data-label=Steady]{grid-column:1/-1}table.votes td[data-label=Steady]:not(:has(.warn)),table.votes td[data-label=Steady]::before,table.votes td.hide{display:none!important}}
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

/// The pool as every table shows it: both logos, the pair, the chain and the kind.
fn pool_cell(r: &Value, extra: &str) -> String {
    let pair = esc(s(r, "pair"));
    let name = match r["poolKey"].as_str() { Some(k) => format!(r#"<a href="{}"><b>{pair}</b></a>"#, pool_href(k)), None => format!("<b>{pair}</b>") };
    let chain = s(r, "chain");
    format!(
        r#"<div class="pc">{}<div>{name}<div class="muted sub2" style="font-size:var(--t-foot)">{} {} <span class="sep">·</span> {}</div></div>{extra}</div>"#,
        pair_logos(r), mini(Some(&crate::logos::chain_logo_path(chain))), esc(&cap(chain)), esc(s(r, "kind"))
    )
}

fn row(r: &Value) -> String {
    let (held, of) = (num(&r["steadyRecord"]["held"]), num(&r["steadyRecord"]["of"]));
    let steady = format!(r#"<span class="{}" title="Paid in {held} of the last {of} hours">{}</span>"#, if r["steady"] == true { "" } else { "warn" }, if r["steady"] == true { "Steady" } else { "Not steady" });
    // Votes can be put on Base pools from here; the button shows only next to an open editor.
    let add = if s(r, "chain") == "base" { format!(r#"<button type="button" class="btn" data-add="{}">Vote here</button>"#, esc(s(r, "gauge"))) } else { String::new() };
    format!(
        r#"<tr><td>{}</td><td class="n up">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n hide">{}</td><td class="n hide">{}</td><td>{steady}</td><td class="acts">{add}</td></tr>"#,
        pool_cell(r, ""), pc(num(&r["lastingAprPct"])), pc(num(&r["aprPct"])), per_day(num(&r["lastingUsdPerDay"])), per_day(num(&r["poolPaysUsdPerDay"])), amount(&num(&r["saeroAllocatedNow"]).to_string())
    )
}

fn panel(rows: &str, count: usize, span: &str) -> String {
    format!(r#"<section class="panel"><div class="ph"><h2>{} paying votes</h2><span class="muted" style="font-size:var(--t-foot)">{span}<span class="vbase">. You can vote for pools on Base here</span></span></div><div class="scroll"><table class="pools votes"><thead><tr><th>Pool</th><th class="n">APR that lasted</th><th class="n">APR now</th><th class="n">You earn</th><th class="n hide">Pool pays</th><th class="n hide">sAERO there</th><th>Steady</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, ui::count(count, "pool"))
}

/// The page body for an `aero_allocate` answer: the best split, then every pool. `link` makes the address of a page.
fn render(v: &Value, page: usize, link: impl Fn(usize) -> String) -> String {
    let plan = &v["plan"];
    let split: String = plan["split"].as_array().into_iter().flatten().map(|x| pool_cell(x, &format!("<b>{}%</b>", num(&x["sharePct"])))).collect();
    let mut h = String::new();
    if !split.is_empty() {
        h.push_str(&format!(
            r#"<section class="panel bsp"><div class="ph"><h2>Best split for {} sAERO</h2><span class="muted" style="font-size:var(--t-foot)">{} · {} APR</span></div><div class="alsp">{split}</div></section>"#,
            amount(&num(&v["amountSaero"]).to_string()), per_day(num(&plan["lastingUsdPerDay"])), pc(num(&plan["lastingAprPct"]))
        ));
    }
    let ranked = v["ranked"].as_array().cloned().unwrap_or_default();
    let count = v["matches"].as_u64().unwrap_or(ranked.len() as u64) as usize;
    let when = v["dataAsOf"].as_str().map(|t| format!("Updated {}", nice_time(t))).unwrap_or_default();
    h.push_str(&panel(&ranked.iter().map(row).collect::<String>(), count, &esc(&when)));
    let pages = count.div_ceil(PER_PAGE);
    if page < pages {
        let next = link(page + 1);
        h.push_str(&ui::more_part(&next, &next.replacen("/allocate?", "/allocate/data?", 1)));
    }
    let example = if v["amountIsExample"] == true { "Shown for an example of 10,000 sAERO; type your own amount above. " } else { "" };
    h.push_str(&format!(r#"<p class="muted" style="font-size:var(--t-foot)">{example}"APR that lasted" is the lower of the last 4 days and the average of the last week, so a few good days do not win votes. "You earn" uses it and already counts your votes diluting the pool. Votes on Base are placed here; for other chains <a href="https://app.aero.xyz/markets/allocate" target="_blank" rel="noopener noreferrer">allocate on Aero</a>.</p>"#));
    h
}

/// Base when nothing is picked: votes can be cast here on Base only, so those pools come first.
fn chain_of(qm: &HashMap<String, String>) -> &'static str {
    CHAINS.iter().map(|c| c.0).find(|c| *c == q(qm, "chain")).unwrap_or(CHAINS[0].0)
}

fn sort_of(qm: &HashMap<String, String>) -> &'static str {
    SORTS.iter().map(|c| c.0).find(|c| *c == q(qm, "sort")).unwrap_or(SORTS[0].0)
}

fn min_of(qm: &HashMap<String, String>) -> &'static str {
    MINS.iter().map(|c| c.0).find(|c| *c == q(qm, "min")).unwrap_or(MINS[2].0)
}

fn page_of(qm: &HashMap<String, String>) -> usize {
    q(qm, "page").parse().unwrap_or(1).clamp(1, 1000)
}

/// The filters as an address, with a page.
fn query(qm: &HashMap<String, String>, page: usize) -> String {
    qs(&[("chain", if chain_of(qm) == CHAINS[0].0 { String::new() } else { chain_of(qm).into() }), ("min", q(qm, "min").into()), ("sort", q(qm, "sort").into()), ("steady", if q(qm, "steady") == "1" { "1".into() } else { String::new() }), ("amount", q(qm, "amount").into()), ("page", if page > 1 { page.to_string() } else { String::new() })])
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
                r#"<div class="avr">{4}<div class="w"><b>{0}</b><small>{1}</small></div><label><input data-g="{2}" inputmode="decimal" value="{3}" aria-label="Share for {0}, percent">%</label><button type="button" class="btn" data-del aria-label="Remove {0}"><svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="m2 2 8 8M10 2l-8 8"/></svg></button></div>"#,
                esc(s(p, "pair")), per_day(num(&p["lastingUsdPerDay"])), esc(s(p, "gauge")), sig(num(&p["pct"])), pair_logos(p)
            )
        })
        .collect();
    let pct = num(&split["pct"]);
    let sum = if rows.is_empty() {
        r#"<span class="muted">No votes on Base. Press Vote here on a pool below, or use the best split.</span>"#.to_string()
    } else if pct > 100.001 {
        format!(r#"<span class="bad">{}% used, take off {}%</span>"#, sig(pct), sig(pct - 100.0))
    } else {
        format!("<span>{}% used{}</span><b>{}</b>", sig(pct), if pct < 99.999 { ", the rest earns nothing" } else { "" }, per_day(num(&split["lastingUsdPerDay"])))
    };
    let n = split["pools"].as_array().map_or(0, |l| l.len());
    let bar = format!("{}<small>{}% used, {}</small>", ui::count(n, "pool"), sig(pct), per_day(num(&split["lastingUsdPerDay"])));
    format!(r#"{rows}<div class="avsum" data-bar="{}">{sum}</div>"#, esc(&bar))
}

/// The wallet's card for an `aero_positions` answer.
fn mine_card(v: &Value) -> String {
    let list = v["positions"].as_array().cloned().unwrap_or_default();
    let sel = s(v, "selected");
    let Some(p) = list.iter().find(|p| s(p, "tokenId") == sel) else {
        let loose = num(&v["aeroInWallet"]) + num(&v["oldAeroInWallet"]);
        let have = if loose >= 0.01 { format!(" You hold {} AERO that could be staked.", sig(loose)) } else { String::new() };
        return format!(r#"<div class="avc slim"><p>No staked AERO in this wallet, so no votes or rewards yet.{have}</p><a class="btn" href="https://app.aero.xyz" target="_blank" rel="noopener noreferrer">Stake AERO on Aero</a></div>"#);
    };
    let mut h = String::new();
    if list.len() > 1 {
        let chips: String = list.iter().map(|p| format!(r#"<a href="/allocate?id={0}"{1}>#{0}: {2}</a>"#, esc(s(p, "tokenId")), if s(p, "tokenId") == sel { r#" class="on""# } else { "" }, amount(&num(&p["aeroStaked"]).to_string()))).collect();
        h.push_str(&format!(r#"<div class="alchips">{chips}</div>"#));
    }
    let lock = if p["permanent"] == true { "Locked for good".to_string() } else if p["expired"] == true { "Lock ended".into() } else { format!("Until {}", s(p, "lockEnds")) };
    let id = esc(sel);
    let owed = num(&v["rewards"]["usd"]);
    let votes = p["votes"].as_array().cloned().unwrap_or_default();
    let here: Vec<Value> = votes.iter().filter(|x| x["movable"] == true).map(|x| json!({ "gauge": x["gauge"], "chain": x["chain"], "tokenLogos": x["tokenLogos"], "pair": x["pair"].as_str().unwrap_or("Pool"), "pct": x["pct"], "lastingUsdPerDay": x["lastingUsdPerDay"] })).collect();
    let split = json!({ "pct": here.iter().map(|x| num(&x["pct"])).sum::<f64>(), "lastingUsdPerDay": p["lastingUsdPerDayOnBase"], "pools": here });
    let left = num(&p["canMoveInSeconds"]);
    let locked = left > 0.0 || p["expired"] == true;
    // Two short rows on top, so the pools to vote for are the next thing on the page.
    let claim = if owed >= 0.01 { format!(r#"<a class="btn" href="/allocate/claim?id={id}">Claim</a>"#) } else { String::new() };
    h.push_str(&format!(
        r#"<div class="avc" id="avc" data-id="{id}"><h2 class="sr">Your votes</h2><div class="avtop"><div class="avr"><div class="w"><small>To claim</small><b>{}</b></div>{claim}</div><div class="avr"><div class="w"><small>{} AERO, {}</small><b>{}</b></div><button type="button" class="btn" data-review>{}</button></div></div>"#,
        esc(&dollars(owed)), amount(&num(&p["aeroStaked"]).to_string()), esc(&lock.to_lowercase()),
        if votes.is_empty() { "No votes yet".to_string() } else { format!("{}, {}", ui::count(votes.len(), "pool"), per_day(num(&p["lastingUsdPerDay"]))) }, if locked { "See votes" } else { "Change votes" }
    ));
    let far: Vec<String> = votes.iter().filter(|x| x["movable"] != true).map(|x| format!("{} sAERO on {}", amount(&num(&x["saero"]).to_string()), cap(s(x, "chain")))).collect();
    let far = if far.is_empty() { String::new() } else { format!(" Votes on other chains stay where they are: {}.", far.join(", ")) };
    let head = r#"<div class="avsh"><b>Your votes</b><button type="button" data-close aria-label="Close"><svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="m2 2 8 8M10 2l-8 8"/></svg></button></div>"#;
    if locked {
        let say = if p["expired"] == true { "This lock has ended. Extend it on Aero before voting again.".to_string() } else { format!("You can change votes in {}. Aero lets votes move about once every two days.", wait(left)) };
        let mine: String = here.iter().map(|x| format!(r#"<div class="avr">{}<div class="w"><b>{}</b><small>{}</small></div><b class="e">{}%</b></div>"#, pair_logos(x), esc(s(x, "pair")), per_day(num(&x["lastingUsdPerDay"])), sig(num(&x["pct"])))).collect();
        h.push_str(&format!(r#"<div id="avbox">{head}<div class="glist avl">{mine}</div><div class="avend"><p class="note1">{say}{}</p></div></div>"#, esc(&far)));
    } else {
        let idle = if num(&p["onBase"]) > 0.0 { r#"<button type="button" class="btn" data-q="do=idle">Remove all votes</button>"# } else { "" };
        let best = if v["best"].is_object() { format!(r#"<button type="button" class="btn" data-q="do=best">Best split, {}</button>"#, per_day(num(&v["best"]["lastingUsdPerDay"]))) } else { String::new() };
        h.push_str(&format!(r#"<div id="avbox">{head}<div id="aved" class="glist avl">{}</div><div class="avend"><p class="note1">Set a share for each pool, then save. After saving, votes stay put for about two days.{}</p><div class="avb"><button type="button" class="btn go" data-save>Save votes</button>{best}{idle}</div></div></div><div id="avbar" hidden><span id="avbt" role="status"></span><button type="button" class="btn go" data-review>Review</button></div>"#, editor(&split), esc(&far)));
    }
    h.push_str("</div>");
    h
}

/// The claim panel for an `aero_positions` answer: the total, the ways to take it, and every coin.
fn claim_card(v: &Value) -> String {
    let (id, rw) = (s(v, "selected"), &v["rewards"]);
    let toks = rw["tokens"].as_array().cloned().unwrap_or_default();
    let mut h = format!(r#"<div id="avc" class="avcl" data-id="{}"><div class="avh"><div class="k">To claim</div><div class="v">{}</div></div>"#, esc(id), esc(&dollars(num(&rw["usd"]))));
    if toks.is_empty() {
        h.push_str(r#"<p class="note1" style="text-align:center">Nothing to claim now. Fees and incentives add up here while your votes are on a pool.</p></div>"#);
        return h;
    }
    let b = |label: &str, sell: &str, cls: &str| format!(r#"<button type="button" class="btn {cls}" data-q="do=claim&amp;sell={sell}">{label}</button>"#);
    let as_one = if num(&rw["sellableUsd"]) >= 0.1 { format!("{}{}", b("Claim as USDC", "USDC", ""), b("Claim as AERO", "AERO", "")) } else { String::new() };
    let rows: String = toks.iter().filter(|t| num(&t["usd"]) >= 0.01 || t["usd"].is_null()).map(|t| {
        let (c, sym) = (s(t, "chain"), s(t, "symbol"));
        let worth = t["usd"].as_f64().map(dollars).unwrap_or_else(|| "Not known".into());
        format!(r#"<div class="avr">{}<div class="w"><b>{}</b><small>{} on {}</small></div><b class="e">{worth}</b></div>"#, super::portfolio_page::token_ico(t["chainId"].as_i64().unwrap_or(0), c, s(t, "token"), sym, false), esc(sym), sig(num(&t["amount"])), esc(&cap(c)))
    }).collect();
    let far: f64 = rw["messageCosts"].as_array().into_iter().flatten().map(|c| num(&c["usd"])).sum();
    h.push_str(&format!(r#"<div class="avb">{}{as_one}</div>{}{}</div>"#, b("Claim all", "", "go"),
        if rows.is_empty() { r#"<p class="note1">Less than a cent so far.</p>"#.to_string() } else { format!(r#"<div class="glist" style="margin-top:16px">{rows}</div>"#) },
        if far > 0.0 { format!(r#"<p class="note1">Rewards on other chains arrive there a few minutes later. Sending them costs about {}.</p>"#, if far < 0.01 { "$0.01".into() } else { dollars(far) }) } else { String::new() }
    ));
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
        return super::swap_page::fragment(format!(r#"<div class="avc slim"><p>Connect the wallet that holds your staked AERO to change votes and claim rewards.</p>{}</div>"#, super::swap_page::connect_button("Connect wallet")));
    };
    match api_uncounted(&app, "aero_positions", a).await {
        Ok(v) if q(&qm, "view") == "claim" && !s(&v, "selected").is_empty() => super::swap_page::fragment(claim_card(&v)),
        Ok(v) => super::swap_page::fragment(mine_card(&v)),
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

/// `/allocate/edit?s=gauge:pct,...&add=gauge`: the edited split drawn again with what it would earn.
pub async fn edit(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some((_, mut a)) = wallet_args(&h, &qm) else { return super::swap_page::fragment(note("Connect your wallet first.", true)) };
    let mut list = split_arg(q(&qm, "s"));
    let adds = q(&qm, "add").to_lowercase();
    // Several pools at once when the person taps faster than the answer comes back.
    for add in adds.split(',').filter(|x| is_evm(x)).take(30) {
        if list.iter().any(|x| s(x, "gauge").eq_ignore_ascii_case(add)) { continue; }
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
function say(x,c){var m=$('av-msg');m.textContent=x||'';m.className='swmsg'+(c?' '+c:'');if(x&&window.toast&&document.documentElement.classList.contains('avup'))window.toast(x,c)}
function fill(){return fetch('/allocate/mine?id='+encodeURIComponent(r.dataset.id)+(r.dataset.view?'&view='+r.dataset.view:''),opt).then(function(x){return x.text()}).then(function(h){if(!busy){r.innerHTML=h;saved=null;paint()}}).catch(function(){r.innerHTML='<div class="avc muted">Could not read your votes. Check your connection and reload.</div>'})}
function shut(){document.documentElement.classList.remove('avup')}
/* Buttons in the list say which pools are in the split; the bar shows once the split differs from the saved one. */
var saved=null,adds=[],live=null;function paint(){var on={};adds.forEach(function(g){on[g]=1});r.querySelectorAll('#aved input[data-g]').forEach(function(i){on[i.dataset.g.toLowerCase()]=1});document.querySelectorAll('table.votes [data-add]').forEach(function(b){var y=!!on[b.dataset.add.toLowerCase()];if(b.classList.contains('in')!==y){b.classList.toggle('in',y);b.textContent=y?'Added':'Vote here'}b.setAttribute('aria-pressed',y)});
 var bar=$('avbar'),s=r.querySelector('.avsum');if(!bar||!s)return;if(saved===null)saved=split();bar.hidden=!adds.length&&split()===saved;var c=r.querySelectorAll('#aved input[data-g]').length+adds.length;$('avbt').innerHTML=adds.length?c+(c===1?' pool':' pools')+'<small>Working out the split...</small>':s.dataset.bar}
new MutationObserver(function(){if(document.contains(r))paint();else shut()}).observe(document.getElementById('qf')||r,{childList:true,subtree:true});
document.addEventListener('keydown',function(e){if(e.key==='Escape')shut()});
function id(){var c=$('avc');return c?c.dataset.id:''}
function split(){return [].map.call(r.querySelectorAll('#aved input[data-g]'),function(i){return i.dataset.g+':'+(i.value.replace(',','.')||'0')}).join(',')}
function edit(){var k=++n,e=$('aved');if(!e)return;paint();return live=fetch('/allocate/edit?id='+id()+'&s='+encodeURIComponent(split())+(adds.length?'&add='+adds.join(','):''),opt).then(function(x){if(!x.ok)throw 0;return x.text()}).then(function(h){if(k!==n||busy)return;var a=document.activeElement,g=a&&a.dataset?a.dataset.g:'',p=g&&a.selectionStart,v=g&&a.value;adds=[];$('aved').innerHTML=h;paint();if(g){var i=r.querySelector('input[data-g="'+g+'"]');if(i){i.value=v;i.focus();try{i.setSelectionRange(p,p)}catch(_){}}}}).catch(function(){if(k!==n)return;adds=[];paint();say('Could not work out the new split. Try again.','err');if(window.toast)window.toast('Could not add it. Try again.','err')})}
r.addEventListener('input',function(e){if(e.target.dataset.g){clearTimeout(t);n++;t=setTimeout(edit,400)}});
document.addEventListener('click',function(e){var b=e.target.closest('[data-add]');if(!b||!document.contains(r)||!$('aved')||busy)return;var g=b.dataset.add.toLowerCase(),have=[].filter.call(r.querySelectorAll('#aved input[data-g]'),function(i){return i.dataset.g.toLowerCase()===g})[0],at=adds.indexOf(g);if(have)have.closest('.avr').remove();else if(at>=0)adds.splice(at,1);else adds.push(g);edit()});
r.addEventListener('click',async function(e){if(e.target.closest('[data-review]')){document.documentElement.classList.add('avup');return}if(e.target.closest('[data-close]')||e.target.id==='avbox'){shut();return}
 var d=e.target.closest('[data-del]');if(d){d.closest('.avr').remove();edit();return}
 var b=e.target.closest('[data-q],[data-save]');if(!b||busy)return;/* A pool still being added is part of what is saved. */if(b.hasAttribute('data-save')&&adds.length){b.disabled=true;while(adds.length)await live;b.disabled=false;if(!document.contains(b)||busy)return}busy=true;clearTimeout(t);var o=b.innerHTML,done=false;say('');
 var lock=function(x){[].forEach.call(r.querySelectorAll('button,input'),function(i){i.disabled=x})},go=function(x){b.textContent=x;lock(true)};
 try{var u=(b.dataset.q||('do=vote&s='+encodeURIComponent(split())))+'&id='+id();go('Preparing...');var x=await fetch('/allocate/build?'+u,opt),P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){window.__leave(P.fallback);return}if(P.warnings&&P.warnings.length)say(P.warnings.join(' '));
  await window.btbRun(P,{go:go,say:say});done=true;say('Done.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;b.innerHTML=o;lock(false);if(done){shut();fill();setTimeout(fill,5000)}}});
window.__avFill=fill;fill()})();"##;
static PAGE_JS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{}{VOTE_JS}", super::swap_page::FILL_JS));

/// `/allocate`: the filters answer at once; the ranking fills in.
pub async fn allocate(app: State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Aero votes: which pools pay the most for sAERO votes", "allocate", None);
    pg.desc = Some("Every Aero pool that pays for votes: what it pays a day, the APR that lasted, how steady it is and the best split for your sAERO.");
    pg.tools.extend(["aero_positions", "aero_allocate", "build_aero_allocate", "build_aero_claim"]);
    pg.extra_js = Some(PAGE_JS.as_str());
    let opts = |l: &[(&str, &str)]| -> Vec<(String, String)> { l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() };
    let (chains, mins, sorts) = (opts(&CHAINS), opts(&MINS), opts(&SORTS));
    let logos: Vec<String> = CHAINS.iter().map(|c| if c.0 == "all" { String::new() } else { crate::logos::chain_logo_path(c.0) }).collect();
    let bar = ui::Bar {
        action: "/allocate",
        filters: vec![ui::Pick { name: "chain", title: "Chain", cur: chain_of(&qm), none: CHAINS[0].0, opts: &chains, logos: &logos }, ui::Pick { name: "min", title: "Pool size", cur: min_of(&qm), none: MINS[2].0, opts: &mins, logos: &[] }],
        toggles: vec![("steady", "Steady", q(&qm, "steady") == "1")],
        settings: vec![ui::Pick { name: "sort", title: "Sort", cur: sort_of(&qm), none: SORTS[0].0, opts: &sorts, logos: &[] }],
        extra: format!(r#"<label class="alamt"><input name="amount" inputmode="decimal" enterkeyhint="go" placeholder="Amount" aria-label="sAERO amount to rank for" value="{}" autocomplete="off">sAERO</label>"#, esc(q(&qm, "amount"))),
        ..Default::default()
    }
    .html();
    // Who does not run scripts gets the ranking in the page.
    let list = if super::ai_md::is_person(&h) {
        format!(r#"<div id="qf" data-u="/allocate/data?{}"><div class="skel" style="height:420px;margin:8px 0"></div></div>"#, esc(&query(&qm, page_of(&qm))))
    } else {
        ranking(&app, &h, &qm).await
    };
    let body = format!(
        r#"{STYLE}<h1 class="sr">Aero votes</h1><div class="lean-top">{}{bar}</div><div id="av" data-id="{}"><div class="skel" style="height:64px;margin:0 0 12px"></div></div><div id="av-msg" class="swmsg" role="status"></div>{list}"#,
        super::nav::pills("allocate"), id_of(&qm).unwrap_or_default()
    );
    ok(pg.render(&body), "no-store")
}

/// `/allocate/claim?id=`: claim voting rewards, opened in the side panel from the portfolio and from the votes page.
pub async fn claim(Query(qm): Q) -> Response {
    let mut pg = Page::new("Claim rewards", "allocate", None);
    pg.noindex = true;
    pg.tools.extend(["aero_positions", "build_aero_claim"]);
    pg.extra_js = Some(PAGE_JS.as_str());
    let body = format!(r#"{STYLE}<h1 class="sr emh">Claim rewards</h1><div id="av" data-view="claim" data-id="{}"><div class="skel" style="height:220px;margin:12px 0"></div></div><div id="av-msg" class="swmsg" role="status"></div>"#, id_of(&qm).unwrap_or_default());
    ok(pg.render(&body), "no-store")
}

/// `/allocate/data`: the ranking as a fragment.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    super::swap_page::fragment(ranking(&app, &h, &qm).await)
}

async fn ranking(app: &App, h: &HeaderMap, qm: &HashMap<String, String>) -> String {
    let page = page_of(qm);
    let mut a = args(&[("chain", json!(if chain_of(qm) == "all" { "" } else { chain_of(qm) })), ("limit", json!(PER_PAGE)), ("offset", json!((page - 1) * PER_PAGE)), ("sortBy", json!(sort_of(qm))), ("minPoolSaero", json!(min_of(qm).parse::<f64>().unwrap_or(100_000.0)))]);
    if q(qm, "steady") == "1" {
        a.insert("steadyOnly".into(), json!(true));
    }
    if let Some(x) = amount_of(qm) {
        a.insert("amountSaero".into(), json!(x));
    } else {
        // A wallet with no votes gets the tool's example amount, so the pools always show.
        a.insert("wallet".into(), json!(cookie_wallet(h).filter(|w| is_evm(w)).unwrap_or_else(|| "0x0000000000000000000000000000000000000001".into())));
    }
    match api(app, "aero_allocate", a).await {
        Ok(v) => render(&v, page, |p| format!("/allocate?{}", query(qm, p))) + &ui::answers("About these votes", &if page > 1 { vec![] } else { answers::votes(&v) }),
        Err(e) if e.contains("No pools pass") => panel(r#"<tr><td colspan="8" class="muted">No pools match. Try fewer filters.</td></tr>"#, 0, ""),
        Err(e) => note(&e, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_split_and_ranking() {
        let r = json!({ "chain": "arbitrum", "pair": "WETH-USDC", "poolPaysUsdPerDay": 830.0, "kind": "CL100", "aprPct": 150.5, "lastingAprPct": 120.76, "yoursUsdPerDay": 13.4, "lastingUsdPerDay": 10.76, "saeroAllocatedNow": 763001.0, "steady": false, "steadyRecord": { "held": 53, "of": 169 }, "allocateSaero": 10000.0, "sharePct": 100.0 });
        let v = json!({ "amountSaero": 10000.0, "plan": { "lastingUsdPerDay": 10.76, "lastingAprPct": 120.76, "split": [r.clone()] }, "ranked": [r], "dataAsOf": "2026-12-06T18:47:20Z" });
        let link = |p: usize| format!("/allocate?page={p}");
        let h = render(&v, 1, link);
        for want in ["Best split for 10,000 sAERO", "$10.76/day", "121%", "WETH-USDC", "Arbitrum", "Not steady", "53 of the last 169 hours", "<b>100%</b>", "allocate on Aero", "Updated 6 Dec", "1 pool paying votes"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("data-add") && !h.contains("example") && !h.contains("pager"));
        let mut base = v.clone();
        base["ranked"][0]["chain"] = json!("base");
        base["ranked"][0]["poolKey"] = json!("base:0xabc");
        base["amountIsExample"] = json!(true);
        base["matches"] = json!(120);
        let h = render(&base, 2, link);
        for want in ["Vote here", "example of 10,000", "/pools/base/0xabc", "Show more", "/allocate/data?", "page=3"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert_eq!(amount_of(&[("amount".to_string(), "1,500.5".to_string())].into_iter().collect()), Some(1500.5));
        assert_eq!(amount_of(&HashMap::new()), None);
        assert_eq!(chain_of(&[("chain".to_string(), "evil".to_string())].into_iter().collect()), "base");
    }

    #[test]
    fn a_wallet_with_votes_can_change_and_claim_them() {
        let v = json!({ "selected": "40", "positions": [{ "tokenId": "40", "aeroStaked": 2000.0, "power": 900.0, "permanent": false, "lockEnds": "2028-10-26", "expired": false, "onBase": 2000.0, "canMoveInSeconds": 0, "lastingUsdPerDay": 0.38, "lastingUsdPerDayOnBase": 0.38,
                "votes": [{ "chain": "base", "gauge": "0xab", "pair": "WETH-cbBTC", "saero": 2000.0, "pct": 100.0, "lastingUsdPerDay": 0.38, "movable": true }, { "chain": "ink", "gauge": "0xcd", "pair": "WETH-INK", "saero": 5.0, "pct": null, "lastingUsdPerDay": 0.1, "movable": false }] }],
            "best": { "lastingUsdPerDay": 0.89 }, "rewards": { "usd": 10.27, "sellableUsd": 10.27, "tokens": [{ "chain": "base", "symbol": "ETH", "amount": 0.0036, "usd": 5.27 }, { "chain": "ink", "symbol": "INK", "amount": 3.0, "usd": 5.0 }], "messageCosts": [{ "chain": "ink", "usd": 0.002 }] } });
        let h = mine_card(&v);
        for want in ["$10.27", r#"href="/allocate/claim?id=40""#, "2 pools", "Change votes", "WETH-cbBTC", r#"value="100""#, "100% used", "Save votes", "Best split, $0.89/day", "Remove all votes", "5 sAERO on Ink"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        let c = claim_card(&v);
        for want in ["$10.27", "Claim all", "Claim as USDC", "<b>ETH</b><small>0.0036 on Base</small>", "<small>3 on Ink</small>", "costs about $0.01"] {
            assert!(c.contains(want), "missing {want}: {c}");
        }
        let mut busy = v.clone();
        busy["positions"][0]["canMoveInSeconds"] = json!(39_000);
        let h = mine_card(&busy);
        assert!(h.contains("change votes in 11 hours") && !h.contains("Save votes") && h.contains("See votes") && h.contains(">Claim</a>"));
        let none = mine_card(&json!({ "positions": [], "aeroInWallet": 3.0 }));
        assert!(none.contains("No staked AERO") && none.contains("3 AERO"));
        assert_eq!(split_arg("0x940181a94a35a4569e4529a3cdfb74e38fd98631:40.5,evil:5").len(), 1);
    }
}
