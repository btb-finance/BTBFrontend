//! `/loop`: a loop on Aave or Compound looked at before it is opened. Every number and sentence is the `loop_preview`
//! answer; the button leads to the sign page. `block` is the whole tool as HTML, so another page can hold it too.

use super::*;

const NETS: [(&str, &str); 4] = [("ethereum", "Ethereum"), ("base", "Base"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism")];

/// The two choices: its name in the address, on the switch, the token to lend and the shares to borrow each round.
struct Kind { id: &'static str, name: &'static str, coll: &'static str, debt: &'static str, shares: &'static [u8] }
const KINDS: [Kind; 2] = [
    Kind { id: "staked", name: "Staked ETH loop", coll: "wstETH", debt: "WETH", shares: &[40, 50, 60, 70, 80] },
    Kind { id: "short", name: "Short ETH", coll: "USDC", debt: "WETH", shares: &[30, 40, 50, 60, 70] },
];
fn kind_of(id: &str) -> &'static Kind { KINDS.iter().find(|k| k.id == id).unwrap_or(&KINDS[0]) }
fn chain_of(id: &str) -> &'static str { NETS.iter().find(|n| n.0.eq_ignore_ascii_case(id)).map_or("ethereum", |n| n.0) }

/// `/loop?kind=short`.
pub async fn page(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Loops", "loop", None);
    pg.canonical = Some("/loop");
    pg.desc = Some("Loop staked ETH or short ETH on Aave and Compound: see the liquidation price, every fee and the yearly result before you sign.");
    pg.tools.push("loop_preview");
    pg.extra_js = Some(JS);
    let body = format!(r#"<h1 class="sr">Loops</h1>{}"#, block("/loop", q(&qm, "kind"), q(&qm, "chain"), cookie_wallet(&h).is_some_and(|w| is_evm(&w))));
    // Who cannot type an amount gets an example.
    let body = if ai_md::is_person(&h) { body } else {
        let k = kind_of(q(&qm, "kind"));
        let amount = if k.id == "short" { 2000 } else { 1 };
        let mut a = ask(&h, &qm);
        for (key, v) in [("amount", json!(amount.to_string())), ("rounds", json!(1)), ("ltvPct", json!(50.0))] { a.insert(key.into(), v); }
        match tokio::time::timeout(std::time::Duration::from_secs(8), api_uncounted(&app, "loop_preview", a)).await {
            Ok(Ok(v)) => body.replace(EMPTY, &format!("<p>Example with {amount} {}, one round, borrowing half of it.</p>{}", esc(k.coll), result(&v))) + &ui::answers("About loops", &answers::looped(&v, &amount.to_string())),
            _ => body,
        }
    };
    ok(pg.render(&body), "no-store")
}

/// The tool itself. `at`: the address of the page it is on, for the switch. That page also needs `JS`.
pub(super) fn block(at: &str, kind: &str, chain: &str, wallet: bool) -> String {
    let (k, chain) = (kind_of(kind), chain_of(chain));
    let tabs: String = KINDS.iter().map(|x| format!(r#"<a href="{at}{}kind={}"{}>{}</a>"#, if at.contains('?') { '&' } else { '?' }, x.id, if x.id == k.id { r#" class="on" aria-current="true""# } else { "" }, x.name)).collect();
    let nets: String = NETS.iter().map(|(v, n)| format!(r#"<option value="{v}"{}>{n}</option>"#, if *v == chain { " selected" } else { "" })).collect();
    let pills = |name: &str, label: &str, list: &[u8], on: u8, unit: &str| {
        let b: String = list.iter().map(|x| format!(r#"<button type="button" class="tr-preset{}" data-v="{x}" aria-pressed="{}">{x}{unit}</button>"#, if *x == on { " on" } else { "" }, *x == on)).collect();
        format!(r#"<div class="lpf"><span>{label}</span><div class="picks" data-pick="{name}" role="group" aria-label="{label}">{b}</div></div>"#)
    };
    format!(
        r#"<style>{CSS}</style><div class="lpw" id="loop" data-kind="{}"><div class="picks">{tabs}</div><div class="lpg"><section class="panel"><div class="pad lpi">
<label class="lpf"><span>Network</span><select id="lp-chain" aria-label="Network">{nets}</select></label>
<label class="lpf"><span>Amount in {}</span><input class="input" id="lp-amt" inputmode="decimal" placeholder="0" autocomplete="off"></label>
{}{}{}</div></section>
<section class="panel"><div class="pad" id="lp-out" aria-live="polite">{EMPTY}</div></section></div></div>"#,
        k.id, k.coll, pills("rounds", "Rounds", &[1, 2, 3], 1, ""), pills("ltv", "Borrow each round", k.shares, 50, "%"),
        if wallet { r#"<div id="lp-mine"><button type="button" class="btn" id="lp-check">Find my open loops</button></div>"# } else { "" }
    )
}

const EMPTY: &str = r#"<p class="muted lpe">Enter an amount to see what you could make or lose.</p>"#;

fn ask(h: &HeaderMap, qm: &HashMap<String, String>) -> Map<String, Value> {
    let k = kind_of(q(qm, "kind"));
    args(&[("chain", json!(chain_of(q(qm, "chain")))), ("collateral", json!(k.coll)), ("debt", json!(k.debt)), ("wallet", json!(cookie_wallet(h).filter(|w| is_evm(w))))])
}

/// `/loop/data`: the answer for what was typed, as a fragment.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut a = ask(&h, &qm);
    let amount = q(&qm, "amount");
    if !swap_page::valid_amount(amount) { return swap_page::fragment(EMPTY.into()); }
    a.insert("amount".into(), json!(amount));
    a.insert("rounds".into(), json!(q(&qm, "rounds").parse::<u8>().unwrap_or(1)));
    a.insert("ltvPct".into(), json!(q(&qm, "ltv").parse::<f64>().unwrap_or(50.0)));
    a.insert("allNetworks".into(), json!(true));
    swap_page::fragment(match api(&app, "loop_preview", a).await { Ok(v) => result(&v), Err(e) => note(&e, true) })
}

/// `/loop/mine`: the open loops of the connected wallet on one network, each with a button that closes it.
pub async fn mine(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let a = ask(&h, &qm);
    if !a.contains_key("wallet") { return swap_page::fragment(note("Connect your wallet first.", true)); }
    swap_page::fragment(match api_uncounted(&app, "loop_preview", a).await { Ok(v) => loops(&v), Err(e) => note(&e, true) })
}

/// A step of `build_bundle`.
fn step(v: &Value, recipe: &str, args: &Value) -> Value {
    json!({ "chain": v["chain"], "recipe": recipe, "args": args })
}

fn close_button(v: &Value, l: &Value) -> String {
    direct::button("Close loop", "btn", &step(v, "loop_close", &l["closeArgs"]))
}

fn loops(v: &Value) -> String {
    let w = &v["wallet"];
    let rows: String = w["loops"].as_array().into_iter().flatten().map(|l| format!(
        r#"<div class="lpm"><span>{} {} lent, {} {} owed on {}</span>{}</div>"#,
        num(&l["supplied"]), esc(s(&v["args"], "collateral")), num(&l["owed"]), esc(s(&v["args"], "debt")), esc(s(l, "protocol")), close_button(v, l)
    )).collect();
    let gaps: String = w["notRead"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|x| format!(r#"<p class="muted">{}</p>"#, esc(x))).collect();
    if rows.is_empty() && gaps.is_empty() { format!(r#"<p class="muted">No open loop on {}.</p>"#, esc(s(v, "chainName"))) } else { rows + &gaps }
}

/// A number as people write it: 2,176, 0.7298.
fn num(v: &Value) -> String {
    let Some(x) = v.as_f64() else { return "not known".into() };
    if x.abs() >= 1000.0 { crate::swap::locale_frac(x, 0) } else { crate::swap::locale_sig(x, 4) }
}
fn cash(v: &Value) -> String { v.as_f64().map_or("not known".into(), |x| if x != 0.0 && x.abs() < 0.01 { "under $0.01".into() } else if x.abs() < 1000.0 { format!("${:.2}", x.abs()) } else { usd(x.abs()) }) }
/// With its sign and what it means in color.
fn signed(v: &Value) -> String {
    let Some(x) = v.as_f64() else { return "not known".into() };
    format!(r#"<span class="{}">{}{}</span>"#, if x < 0.0 { "bad" } else { "ok" }, if x < 0.0 { "-" } else { "+" }, cash(v))
}
fn percent(v: &Value) -> String { v.as_f64().map_or("not known".into(), |x| format!("{}%", pct_plain(x))) }

fn result(v: &Value) -> String {
    // The networks where this amount can be opened; the script offers only those.
    let open: Vec<&Value> = v["networks"].as_array().into_iter().flatten().filter(|n| n["possible"] == true).collect();
    let nets = format!(r#"<div hidden id="lp-nets" data-on="{}"{}></div>"#, esc(&open.iter().map(|n| s(n, "chain")).collect::<Vec<_>>().join(",")), if v["possible"] == true && v["fees"]["totalUsd"].is_null() { " data-again" } else { "" });
    if v["possible"] != true {
        return format!(r#"{nets}<h2 class="lph">Not possible{}</h2><p class="lpp">{}</p>"#, if open.is_empty() { " right now".into() } else { format!(" on {}", esc(s(v, "chainName"))) }, esc(s(v, "reason")));
    }
    let (staked, a, liq) = (s(v, "kind") == "staked", &v["args"], &v["liquidation"]);
    let stat = |k: String, x: String, sub: String| format!(r#"<div><span>{k}<small>{sub}</small></span><b>{x}</b></div>"#);
    let coin = s(&v["ifUp10"], "coin");
    let usd_price = s(liq, "unit").starts_with("USD");
    let price = |x: &Value| if usd_price { usd(x.as_f64().unwrap_or(0.0)) } else { num(x) };
    let line = stat(
        if usd_price { format!("Liquidated if {} is", esc(coin)) } else { format!("Liquidated if 1 {} is", esc(s(a, "collateral"))) },
        if usd_price { price(&liq["price"]) } else { format!("{} {}", price(&liq["price"]), esc(s(a, "debt"))) },
        format!("{} {} today's {}", percent(&liq["distancePct"]), if liq["when"] == "rises" { "above" } else { "below" }, price(&liq["priceNow"])),
    );
    let moved = |k: &str, way: &str| stat(format!("{} {way} 10%", esc(coin)), signed(&v[k]["resultUsd"]), if v[k]["liquidated"] == true { "and it is liquidated".into() } else { "from the price alone".into() });
    let stats = if staked { stat("First year, after fees".into(), signed(&v["year"]["firstYearAfterFeesUsd"]), format!("against just holding {}", esc(s(a, "collateral")))) + &line } else { moved("ifUp10", "up") + &moved("ifDown10", "down") + &line };

    let dot = |c: &str, t: &str| format!(r#"<li class="{c}">{}</li>"#, esc(t));
    let mut lines = String::new();
    if !staked && let Some(t) = v["verdict"].as_str() { lines += &dot(if v["year"]["firstYearAfterFeesUsd"].as_f64().unwrap_or(0.0) < 0.0 { "warn" } else { "ok" }, t); }
    lines += &v["warnings"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|x| dot("warn", x)).collect::<String>();
    lines += &dot("", s(v, "risk"));

    let rounds = a["rounds"].as_u64().unwrap_or(1);
    let close: String = v["wallet"]["loops"].as_array().into_iter().flatten().map(|l| close_button(v, l)).collect();
    format!(
        r#"{nets}<h2 class="lph">{}</h2><p class="muted lpp">{} on {}</p><div class="glist lps">{stats}</div><ul class="lpl">{lines}</ul><div class="lpb">{}{close}{}</div>"#,
        esc(s(v, "headline")), esc(s(v, "protocol")), esc(s(v, "chainName")), direct::button("Open loop", "btn go", &step(v, "loop_open", a)), more(v, staked, rounds)
    )
}

/// Everything else, behind one button.
fn more(v: &Value, staked: bool, rounds: u64) -> String {
    let row = |k: &str, x: String| format!(r#"<div class="lpr"><span>{k}</span><b>{x}</b></div>"#);
    let (f, r, a) = (&v["fees"], &v["rates"], &v["args"]);
    let both = |x: &Value| format!("{} {}, {}", num(&x["amount"]), esc(s(x, "token")), cash(&x["usd"]));
    let mut h = row("You lend", both(&v["supplied"])) + &row("You owe", both(&v["owed"])) + &row("Health factor, sold under 1", num(&v["healthFactor"]));
    h += &row(&format!("Interest on {}", esc(s(a, "collateral"))), if r["supplyNote"].is_string() { "None, Compound pays nothing for collateral".into() } else { percent(&r["supplyApyPct"]) });
    if staked { h += &row("Staking", percent(&r["stakingApyPct"])); } else { h += &row(&format!("Interest you pay on {}", esc(s(a, "debt"))), percent(&r["borrowApyAfterPct"])); }
    h += &row("A year on your money, before fees", percent(&v["netApyPct"]));
    if staked {
        let coin = esc(s(&v["ifUp10"], "coin"));
        h += &row(&format!("{coin} up 10%"), signed(&v["ifUp10"]["resultUsd"]));
        h += &row(&format!("{coin} down 10%"), signed(&v["ifDown10"]["resultUsd"]));
    }
    h += &row(&format!("BTB fee, {} of each swap", percent(&f["btbFeePct"])), cash(&f["btbFeeUsd"]));
    h += &row("Price impact", cash(&f["priceImpactUsd"]));
    h += &row("Network", cash(&f["networkUsd"]));
    h += &row("All fees, opening and closing", cash(&f["totalUsd"]));
    h += &row("Fees earned back", esc(s(&v["earnsBack"], "words")));
    if let Some(m) = v["limits"]["eMode"].as_str() { h += &row("Aave E-mode", esc(m)); }
    let others: String = v["byRounds"].as_array().into_iter().flatten().filter(|x| x["rounds"].as_u64() != Some(rounds)).map(|x| {
        let name = ui::count(x["rounds"].as_u64().unwrap_or(0) as usize, "round");
        if x["possible"] == true { format!(r#"<tr><td>{name}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#, percent(&x["liquidationDistancePct"]), cash(&x["feesUsd"]), signed(&x["firstYearAfterFeesUsd"])) }
        else { format!(r#"<tr><td>{name}</td><td class="n" colspan="3">Not possible with this amount</td></tr>"#) }
    }).collect();
    format!(r#"<details class="lpd"><summary>Show all numbers</summary><div class="glist">{h}</div><table class="lpt"><thead><tr><th>Instead</th><th class="n">Liquidated after</th><th class="n">Fees</th><th class="n">First year</th></tr></thead><tbody>{others}</tbody></table><p class="muted lpn">Rates change all the time. Not financial advice.</p></details>"#)
}

const CSS: &str = "
.lpg{display:grid;grid-template-columns:minmax(0,5fr) minmax(0,8fr);gap:12px;align-items:stretch}.lpw .panel{margin:0}.lpw .pad{padding:16px 18px}
.lpi{display:grid;gap:12px;align-content:start}.lpf{display:grid;gap:8px;min-width:0}.lpf>span:first-child{color:var(--mute);font-size:var(--t-foot)}.lpf .input{width:100%;height:var(--ctl);box-sizing:border-box}.lpw .lpf .picks{margin:0}
.lpw .panel{border:0;border-radius:var(--r);background:var(--card)}.lpe{margin:0}.lph{font-size:var(--t-title2);letter-spacing:-.02em;margin:0;line-height:1.2;text-wrap:balance}.lpp{margin:4px 0 0;font-size:var(--t-sub)}
.lpw .glist{background:var(--fill)}.lpw .glist>div{margin:0 16px;min-height:46px}.lps{margin:18px 0 14px}.lpw .glist b{text-align:right}.lpw .glist b span{font-size:inherit}
.lpw :is(.lps,.lpr,.lpt) .ok{color:var(--green)}.lpw :is(.lps,.lpr,.lpt) .bad{color:var(--red)}
.lpl{list-style:none;margin:0 0 20px;padding:0 2px;display:grid;gap:8px}.lpl li{position:relative;padding-left:16px;color:var(--mute);font-size:var(--t-foot);line-height:1.45}.lpl li::before{content:'';position:absolute;left:0;top:.5em;width:7px;height:7px;border-radius:50%;background:var(--line2)}.lpl .warn{color:var(--text)}.lpl .warn::before{background:var(--amber)}.lpl .ok::before{background:var(--green)}
.lpb{display:flex;flex-wrap:wrap;gap:8px}.lpb .btn{height:var(--ctl-l);flex:1 1 220px;justify-content:center}.lpd{flex:1 1 100%}.lpd summary{display:flex;align-items:center;justify-content:center;height:44px;list-style:none;cursor:pointer;color:var(--blue);font-size:var(--t-body)}.lpd summary::-webkit-details-marker{display:none}.lpd[open] summary{display:none}.lpd[open]{margin-top:12px}
.lpw .glist>.lpr{min-height:42px;font-size:var(--t-sub)}.lpr>span{color:var(--mute)}
.lpt{width:100%;margin-top:14px;font-size:var(--t-sub)}.lpt :is(th,td){padding-left:0;padding-right:0;white-space:normal}.lpt .n{padding-left:10px}.lpt th{background:none}.lpn{margin:14px 0 0;font-size:var(--t-foot)}
.lpm{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:10px;font-size:var(--t-sub);padding:6px 0}#lp-mine p{margin:0}
@media (max-width:1000px){.lpg{grid-template-columns:minmax(0,1fr)}}
@media (max-width:640px){.lpw .pad{padding:18px}.lpw .panel{margin:0}}
";

/// Asks only for an amount the person typed; the pills and the network ask again.
pub(super) const JS: &str = r##"(function(){var root=document.getElementById('loop');if(!root||root.dataset.init)return;root.dataset.init='1';
var $=function(i){return document.getElementById(i)},amt=$('lp-amt'),net=$('lp-chain'),out=$('lp-out'),empty=out.innerHTML,t=0,c=null,again=0,all=[].map.call(net.options,function(o){return [o.value,o.textContent]}),opt={credentials:'same-origin',cache:'no-store'};
function pick(n){var b=root.querySelector('[data-pick="'+n+'"] .on');return b?b.dataset.v:''}
function qs(){return new URLSearchParams({kind:root.dataset.kind,chain:net.value,amount:amt.value,rounds:pick('rounds'),ltv:pick('ltv')})}
function nets(on){var now=net.value,l=on.length?all.filter(function(o){return on.indexOf(o[0])>=0}):all;net.innerHTML='';l.forEach(function(o){net.add(new Option(o[1],o[0],false,o[0]===now))});if(window.__sel)window.__sel();return l.some(function(o){return o[0]===now})}
function run(moved){if(c)c.abort();clearTimeout(t);if(!(parseFloat(amt.value)>0)){out.innerHTML=empty;nets([]);return}
 out.setAttribute('aria-busy','true');if(!out.querySelector('.lph'))out.innerHTML='<p class="muted lpe">Reading live rates and prices...</p>';c=new AbortController();
 fetch('/loop/data?'+qs(),Object.assign({signal:c.signal},opt)).then(function(r){if(!r.ok)throw 0;return r.text()}).then(function(h){var d=document.createElement('div');d.innerHTML=h;var n=d.querySelector('#lp-nets');
  if(n&&!nets(n.dataset.on.split(',').filter(Boolean))&&!moved){run(true);return}
  if(n&&'again' in n.dataset&&!again){again=1;t=setTimeout(function(){run(true)},9000)}
  var open=out.querySelector('details[open]');out.innerHTML=h;out.removeAttribute('aria-busy');if(open){var x=out.querySelector('details');if(x)x.open=true}
 }).catch(function(e){if(e&&e.name==='AbortError')return;out.removeAttribute('aria-busy');out.innerHTML='<p class="muted lpe">Could not work this out. Check your connection and try again.</p>'})}
amt.addEventListener('input',function(){var v=amt.value.replace(/,/g,'.').replace(/[^0-9.]/g,''),p=v.split('.');if(p.length>2)v=p[0]+'.'+p.slice(1).join('');if(v[0]==='.')v='0'+v;amt.value=v;clearTimeout(t);again=0;t=setTimeout(function(){amt.value=amt.value.replace(/\.$/,'');run()},600)});
net.addEventListener('change',function(){run();var m=$('lp-mine');if(m&&!$('lp-check'))mine()});
function mine(){var m=$('lp-mine');fetch('/loop/mine?'+qs(),opt).then(function(r){return r.text()}).then(function(h){m.innerHTML=h}).catch(function(){m.innerHTML='<p class="muted">Could not read your loops. Try again.</p>'})}
root.addEventListener('click',function(e){var b=e.target.closest('[data-pick] button');if(b){b.parentNode.querySelectorAll('button').forEach(function(x){x.classList.toggle('on',x===b);x.setAttribute('aria-pressed',x===b)});again=0;run();return}
 var k=e.target.closest('#lp-check');if(k){k.disabled=true;k.textContent='Looking...';mine()}});
if(amt.value)run()})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(kind: &str) -> Value {
        let row = |n: u8, ok: bool| json!({ "rounds": n, "possible": ok, "liquidationDistancePct": 40.0 + f64::from(n), "feesUsd": 11.5 * f64::from(n), "firstYearAfterFeesUsd": -13.0 * f64::from(n) });
        json!({ "possible": true, "chain": "base", "chainName": "Base", "protocol": "Compound V3", "kind": kind, "headline": "Loses money when ETH rises", "verdict": "If the price stays where it is, this costs $26 in the first year, fees included.",
            "risk": "If ETH rises to the liquidation price, Compound sells all your USDC.", "warnings": ["Your wallet holds 5 USDC, less than this loop needs."],
            "args": { "collateral": "USDC", "debt": "WETH", "amount": "1000", "rounds": 2, "ltvPct": 50, "slippageBps": 50, "protocol": "compound" },
            "networks": [{ "chain": "base", "possible": true }, { "chain": "arbitrum", "possible": true }, { "chain": "optimism", "possible": false }],
            "supplied": { "token": "USDC", "amount": 1742.0, "usd": 1742.0 }, "owed": { "token": "WETH", "amount": 0.4632, "usd": 747.0 }, "healthFactor": 1.98,
            "liquidation": { "price": 3197.5, "priceNow": 1612.5, "unit": "USD per WETH", "when": "rises", "distancePct": 98.3 },
            "ifUp10": { "coin": "ETH", "resultUsd": -74.7, "liquidated": false }, "ifDown10": { "coin": "ETH", "resultUsd": 74.7, "liquidated": false },
            "rates": { "supplyNote": "Compound pays nothing", "supplyApyPct": 0, "borrowApyAfterPct": 1.47, "stakingApyPct": 0 }, "netApyPct": -1.1, "year": { "firstYearAfterFeesUsd": -26.0 },
            "fees": { "btbFeePct": 1, "btbFeeUsd": 15.0, "priceImpactUsd": null, "networkUsd": 0.004, "totalUsd": null }, "earnsBack": { "words": "Never at today's rates" }, "limits": { "eMode": null },
            "byRounds": [row(1, true), row(2, true), row(3, false)], "wallet": { "loops": [{ "protocol": "Compound V3", "supplied": 500.0, "owed": 0.1, "closeArgs": { "collateral": "USDC", "debt": "WETH", "protocol": "compound" } }] } })
    }
    fn steps(h: &str) -> Vec<Value> {
        h.split("data-sign-step=\"").skip(1).map(|x| serde_json::from_str(&x[..x.find('"').unwrap()].replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")).unwrap()).collect()
    }

    /// The step is exactly what the recipes expect.
    #[test]
    fn the_buttons_make_the_agreed_steps() {
        let s = steps(&result(&answer("short")));
        assert_eq!(s, [
            json!({ "chain": "base", "recipe": "loop_open", "args": { "collateral": "USDC", "debt": "WETH", "amount": "1000", "rounds": 2, "ltvPct": 50, "slippageBps": 50, "protocol": "compound" } }),
            json!({ "chain": "base", "recipe": "loop_close", "args": { "collateral": "USDC", "debt": "WETH", "protocol": "compound" } }),
        ]);
    }

    #[test]
    fn says_the_risk_first_and_each_number_once() {
        let h = result(&answer("short"));
        assert!(h.find("Loses money when ETH rises") < h.find("Open loop") && h.find("this costs $26") < h.find("Open loop"));
        for once in ["$3,198", "98.3%", "$26", "1,742 USDC", "$15.00"] { assert_eq!(h.matches(once).count(), 1, "{once} in {h}"); }
        // What could not be read is said, never shown as nothing.
        assert!(h.contains("<b>not known</b>") && h.contains("under $0.01") && h.contains("Not possible with this amount"));
        assert_eq!(h.matches("btn go").count(), 1);
        assert!(h.contains(r#"data-on="base,arbitrum" data-again>"#), "asks once more for the missing fee");
    }

    #[test]
    fn a_refusal_has_no_button() {
        let h = result(&json!({ "possible": false, "chainName": "Base", "reason": "Aave on Base does not lend against <USDC>.", "networks": [] }));
        assert!(h.contains("Not possible right now") && h.contains("&lt;USDC&gt;") && !h.contains("data-sign-step"));
    }

    #[test]
    fn starts_empty() {
        let h = block("/earn?tab=loop", "short", "evil", true);
        assert!(h.contains("/earn?tab=loop&kind=staked") && h.contains("Amount in USDC") && !h.contains("evil") && h.contains("Find my open loops"));
        assert!(!h.contains(r#"id="lp-amt" value"#) && !h.contains("data-sign-step"));
    }
}
