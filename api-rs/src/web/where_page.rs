//! `/where`, Compare pools: the person picks the pools, the amount and the range. The table and the verdict are the
//! `compare_pools` answer; a search for two tokens is the `where_to_lp` answer, one token `search_pools`.

use super::*;

const TRY: [&str; 6] = ["ETH-USDC", "BTC-USDC", "ETH-BTC", "SOL-USDC", "USDC-USDT", "AERO-USDC"];
const MOST: usize = 6;

/// What is chosen, as the page's address carries it.
#[derive(Clone)]
struct Pick {
    pools: Vec<String>,
    tokens: String,
    amount: String,
    range: String,
}

impl Pick {
    fn href(&self) -> String {
        let m = [("pools", self.pools.join(",")), ("tokens", self.tokens.clone()), ("amount", self.amount.clone()), ("range", self.range.clone())];
        esc(&format!("/where?{}", qs(&m)))
    }
    fn with(&self, key: &str) -> Pick {
        let mut p = self.clone();
        p.pools.push(key.to_string());
        p
    }
    fn without(&self, key: &str) -> Pick {
        let mut p = self.clone();
        p.pools.retain(|k| !k.eq_ignore_ascii_case(key));
        p
    }
    fn has(&self, key: &str) -> bool {
        self.pools.iter().any(|k| k.eq_ignore_ascii_case(key))
    }
}

pub async fn page(State(app): State<App>, Query(qm): Q) -> Response {
    let get = |k: &str| qm.get(k).map(|x| x.trim().to_string()).unwrap_or_default();
    let mut pick = Pick { pools: vec![], tokens: get("tokens"), amount: get("amount").replace([',', '$'], ""), range: get("range") };
    for k in get("pools").split(',').map(str::trim).filter(|k| !k.is_empty()) {
        if !pick.has(k) && pick.pools.len() < MOST {
            pick.pools.push(k.to_string());
        }
    }
    if !pick.amount.parse::<f64>().is_ok_and(|x| x > 0.0 && x < 1e12) {
        pick.amount = "1000".into();
    }
    let mut pg = Page::new("Compare pools", "where", None);
    pg.desc = Some("Pick any liquidity pools, your amount and your range, and see what the same money really earned in each over 30 days, staked or not, against just holding.");
    pg.tools.extend(["compare_pools", "where_to_lp", "search_pools"]);
    pg.extra_js = Some(JS);

    let mut a = args(&[("pools", json!(pick.pools)), ("range", json!(pick.range))]);
    a.insert("amountUsd".into(), json!(pick.amount.parse::<f64>().unwrap_or(1000.0)));
    let compared = async { if pick.pools.is_empty() { None } else { Some(api(&app, "compare_pools", a).await) } };
    let found = async { if pick.tokens.is_empty() { None } else { Some(find(&app, &pick).await) } };
    let (compared, found) = futures::join!(compared, found);

    let answer = compared.as_ref().and_then(|r| r.as_ref().ok()).map(|v| v["answer"].clone()).unwrap_or(Value::Null);
    let mut body = format!(r#"<h1 class="sr">Compare pools</h1>{}"#, form(&pick, &answer));
    match &compared {
        Some(Ok(v)) => body.push_str(&table(v, &pick)),
        Some(Err(e)) => body.push_str(&format!(r#"{}<p><a class="btn" href="/where">Start again</a></p>"#, note(if e.starts_with("Not found") { "We do not have one of these pools any more." } else { e }, true))),
        None => {}
    }
    match found {
        Some(Ok(v)) => body.push_str(&list(&v, &pick)),
        Some(Err(e)) => body.push_str(&note(&e, true)),
        None if pick.pools.len() < 2 => {
            let chips: String = TRY.iter().map(|t| format!(r#"<a href="{}">{}</a>"#, Pick { tokens: t.to_string(), ..pick.clone() }.href(), t.replace('-', " and "))).collect();
            body.push_str(&format!(r#"<h2>{}</h2><div class="picks">{chips}</div>"#, if pick.pools.is_empty() { "Or start with two tokens" } else { "Add one more pool to compare" }));
        }
        None => {}
    }
    ok(pg.render(&body), "public, max-age=60")
}

/// Two tokens: the pair on every chain, with the honest pick. Anything else: a plain search.
async fn find(app: &App, pick: &Pick) -> Result<Value, String> {
    let words = pick.tokens.split(|c: char| c.is_whitespace() || matches!(c, '-' | '/' | ',')).filter(|w| !w.is_empty() && !w.eq_ignore_ascii_case("and")).count();
    if words == 2 {
        let mut a = args(&[("tokens", json!(pick.tokens)), ("limit", json!(100))]);
        a.insert("amountUsd".into(), json!(pick.amount.parse::<f64>().unwrap_or(1000.0)));
        if let Ok(v) = api(app, "where_to_lp", a).await {
            return Ok(v);
        }
    }
    let v = api(app, "search_pools", args(&[("query", json!(pick.tokens)), ("limit", json!(50))])).await?;
    if v["pools"].as_array().is_none_or(|l| l.is_empty()) { Err(format!("No pool found for {}.", pick.tokens)) } else { Ok(v) }
}

fn form(pick: &Pick, answer: &Value) -> String {
    let full = pick.pools.len() >= MOST;
    let mut choices: Vec<String> = answer["rangeChoices"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
    if choices.is_empty() {
        choices = ["±5%", "±10%", "±30%", "full range"].map(String::from).to_vec();
    }
    let now = answer["range"].as_str().map(str::to_string).unwrap_or_else(|| if pick.range.is_empty() { "±5%".into() } else { pick.range.clone() });
    let ranges: String = choices.iter().map(|c| {
        let value = c.trim_start_matches('±').trim_end_matches('%').replace(" range", "");
        let on = *c == now || value == now;
        format!(r#"<a href="{}"{}>{}</a>"#, Pick { range: value, ..pick.clone() }.href(), if on { r#" class="on" aria-current="true""# } else { "" }, if c == "full range" { "Full range" } else { c })
    }).collect();
    format!(
        r#"<section class="panel" style="overflow:visible"><form action="/where" class="pad cmpf" id="cmpf"><input type="hidden" name="pools" value="{}"><input type="hidden" name="range" value="{}">
<label class="cmpq">Add a pool<input class="input" name="tokens" id="cmpq" value="{}" placeholder="{}" autocomplete="off"{}><div id="cmpr" hidden></div></label>
<label>Amount in $<input class="input" name="amount" id="cmpa" inputmode="decimal" value="{}"></label><button class="btn go">{}</button></form>
<div class="pad" style="padding-top:0"><span class="muted" style="font-size:var(--t-foot)">Price range around the price at the start</span><div class="picks" style="margin-bottom:0">{ranges}</div></div></section>"#,
        esc(&pick.pools.join(",")), esc(&pick.range), esc(&pick.tokens), if full { "Remove one to add another" } else { "Token, pair or address, like ETH USDC" }, if full { " disabled" } else { "" }, esc(&pick.amount), if pick.pools.is_empty() { "Find pools" } else { "Update" }
    )
}

fn who(p: &Value) -> String {
    format!(
        r#"<div class="pc">{}<div><a href="{}"><b>{}</b></a><div class="muted sub2" style="font-size:var(--t-foot)">{} {} <span class="sep">·</span> {}{}</div></div></div>"#,
        pair_logos(p), pool_href(s(p, "key")), esc(s(p, "pair")), mini(p["chainLogo"].as_str()), esc(s(p, "chain")), esc(&shown_dex(s(p, "dex"))), p["feePct"].as_f64().map(|f| format!(" · {}%", pct_plain(f))).unwrap_or_default()
    )
}

/// The chosen pools with what the amount earned in each.
fn table(v: &Value, pick: &Pick) -> String {
    let ans = &v["answer"];
    let rows: String = v["pools"].as_array().into_iter().flatten().map(|p| {
        let y = &p["yours"];
        let cash = |w: &Value| if w.is_null() { "not measured".to_string() } else { format!(r#"{}<div class="muted" style="font-size:var(--t-foot);font-weight:400">{} a year</div>"#, usd_v(&w["earnedUsd"]), pct(&w["aprPct"])) };
        let (staked, fees) = (if y["canStake"] == true { cash(&y["staked"]) } else { String::new() }, cash(&y["fees"]));
        let w = &y[y["better"].as_str().unwrap_or("fees")];
        let hold = w["vsHoldUsd"].as_f64();
        let best = !ans["best"].is_null() && ans["best"] == p["key"];
        format!(
            r#"<tr><td>{}{}{}</td><td class="n stk">{staked}</td><td class="n">{fees}</td><td class="n {}">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n hide">{}</td><td class="n">{}</td><td class="acts">{}<a class="btn" href="{}" aria-label="Remove {}">Remove</a></td></tr>"#,
            who(p),
            if best { r#"<div class="up" style="font-size:var(--t-foot)"><b>Did best</b></div>"# } else { "" },
            y["warning"].as_str().map(|t| format!(r#"<div class="warn" style="font-size:var(--t-foot);white-space:normal">{}</div>"#, esc(t))).unwrap_or_default(),
            if hold.unwrap_or(0.0) >= 0.0 { "ok" } else { "warn" },
            hold.map(|x| format!("{}{}", if x > 0.0 { "+" } else if x < 0.0 { "-" } else { "" }, usd(x.abs()))).unwrap_or_else(|| "n/a".into()),
            pct(&w["inRangePct"]), usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"]), risk_badge(s(p, "risk")),
            if p["canAddOnBtb"] == true { format!(r#"<a class="btn go" href="{}/add">Add LP</a>"#, pool_href(s(p, "key"))) } else { String::new() },
            pick.without(s(p, "key")).href(), esc(s(p, "pair"))
        )
    }).collect();
    format!(
        r#"<section class="panel"><div class="ph"><h2>{} in each, {}</h2></div><div class="pad">{}</div><div class="scroll"><table><thead><tr><th>Pool</th><th class="n">Staked</th><th class="n">Fees</th><th class="n">vs hold</th><th class="n">In range</th><th class="n">TVL</th><th class="n hide">Fees 24h</th><th class="n">Risk</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>
<p class="muted" style="font-size:var(--t-foot)">What a position opened once and never moved really earned in the last 30 days, or fewer for a newer pool. <b>Staked</b>: AERO rewards. <b>Fees</b>: not staked. You get one or the other. "vs hold" is the whole result against just keeping the two tokens. Gas is not counted. The past does not promise the future. Not financial advice.</p>"#,
        usd_v(&ans["amountUsd"]), esc(s(ans, "range")), esc(s(ans, "words"))
    )
}

/// What a search found, each with a button that adds it.
fn list(v: &Value, pick: &Pick) -> String {
    let add = |key: &str| {
        if pick.has(key) { r#"<span class="muted">Added</span>"#.to_string() } else if pick.pools.len() >= MOST { String::new() } else { format!(r#"<a class="btn" href="{}">Compare</a>"#, pick.with(key).href()) }
    };
    let all: Vec<&Value> = v["pools"].as_array().into_iter().flatten().collect();
    let rows: String = all.iter().map(|p| format!(r#"<tr><td>{}</td><td class="n up stk">{}</td><td class="n up">{}{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="acts">{}</td></tr>"#, who(p), staked_cell(p), apr_cell(p), if p["burst"].is_string() { r#"<div class="warn" style="font-size:var(--t-foot)">a short burst</div>"# } else { "" }, usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"]), risk_badge(s(p, "risk")), add(s(p, "key")))).collect();
    // Two tokens: the best earner, the biggest and the busiest, ready to be compared in one tap.
    let ans = &v["answer"];
    let mut top = pick.clone();
    for k in ["best", "biggest", "mostFees"] {
        let key = s(&ans[k], "key");
        if !key.is_empty() && !top.has(key) && top.pools.len() < MOST {
            top.pools.push(key.to_string());
        }
    }
    let words = if ans.is_object() {
        let go = if top.pools.len() > pick.pools.len().max(1) { format!(r#"<div style="margin-top:12px"><a class="btn go" href="{}">Compare the top {}</a></div>"#, top.href(), top.pools.len()) } else { String::new() };
        format!(r#"<div class="pad">{}{go}</div>"#, esc(s(ans, "words")))
    } else { String::new() };
    format!(
        r#"<section class="panel"><div class="ph"><h2>{} pools for {}</h2><span class="muted" style="font-size:var(--t-foot)">{}</span></div>{words}<div class="scroll"><table class="pools"><thead><tr><th>Pool</th><th class="n">Staked</th><th class="n">APR</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n">Risk</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#,
        all.len(), esc(&pick.tokens), if ans.is_object() { "what a range really earned, last 30 days" } else { "biggest first" }
    )
}

/// Pools under the search box while typing; a tap adds one. Without scripts the form does the same.
const JS: &str = r##"(()=>{const f=document.getElementById('cmpf'),q=document.getElementById('cmpq'),r=document.getElementById('cmpr');if(!f||!q||!r)return;
const e=s=>String(s==null?'':s).replace(/[&<>"']/g,c=>'&#'+c.charCodeAt(0)+';');let t=0,c=null;
const have=()=>f.elements.pools.value.split(',').filter(Boolean);
const url=k=>'/where?'+new URLSearchParams({pools:[...have(),k].join(','),amount:f.elements.amount.value,range:f.elements.range.value});
const hide=()=>{r.hidden=true;q.removeAttribute('aria-expanded')};
q.addEventListener('input',()=>{clearTimeout(t);const v=q.value.trim();if(!v){hide();return}t=setTimeout(()=>{if(c)c.abort();c=new AbortController();fetch('/search/live?q='+encodeURIComponent(v),{signal:c.signal,cache:'no-store'}).then(x=>x.json()).then(d=>{if(q.value.trim()!==v)return;const h=have().map(k=>k.toLowerCase()),l=(d.pools||[]).filter(p=>!h.includes(String(p.key).toLowerCase()));r.innerHTML=l.length?l.map(p=>'<a href="'+e(url(p.key))+'"><span><b>'+e(p.pair)+'</b><i>'+e(p.chain)+' · '+e(p.dex)+(p.fee?' · '+e(p.fee):'')+'</i></span><span class="n"><b>'+e(p.apr)+'</b><i>'+e(p.tvl)+'</i></span></a>').join(''):'<p class="muted">No pool found</p>';r.hidden=false;q.setAttribute('aria-expanded','true')}).catch(()=>{})},120)});
q.addEventListener('keydown',ev=>{if(ev.key==='Escape')hide();if(ev.key==='ArrowDown'){const a=r.querySelector('a');if(a&&!r.hidden){ev.preventDefault();a.focus()}}});
f.addEventListener('focusout',()=>setTimeout(()=>{if(!f.contains(document.activeElement))hide()},150));})();"##;

/// Its few own rules, read by `web.rs` with the rest of the style.
pub const CSS: &str = ".cmpf{display:flex;gap:12px;flex-wrap:wrap;align-items:end}.cmpf label{display:flex;flex-direction:column;gap:6px;font-size:var(--t-foot);color:var(--mute);flex:0 1 160px;min-width:0}.cmpf label.cmpq{flex:1 1 280px;position:relative}.cmpf .input{width:100%;height:var(--ctl);box-sizing:border-box}.cmpf .btn{height:var(--ctl)}#cmpr{position:absolute;top:100%;left:0;right:0;z-index:20;margin-top:6px;background:var(--card);border:1px solid var(--line2);border-radius:14px;box-shadow:var(--lift);overflow:hidden;max-height:60vh;overflow-y:auto}#cmpr a{display:flex;justify-content:space-between;gap:12px;padding:10px 14px;color:var(--text);font-size:var(--t-sub);border-bottom:1px solid var(--line)}#cmpr a:last-child{border:0}#cmpr a:hover,#cmpr a:focus{background:var(--card2)}#cmpr i{display:block;font-style:normal;color:var(--mute);font-size:var(--t-foot)}#cmpr .n{text-align:right}#cmpr p{padding:10px 14px;margin:0}@media (max-width:640px){.cmpf label,.cmpf .btn{flex:1 1 100%}}";

#[cfg(test)]
mod tests {
    use super::*;
    fn pick(pools: &[&str]) -> Pick {
        Pick { pools: pools.iter().map(|x| x.to_string()).collect(), tokens: "ETH-USDC".into(), amount: "500".into(), range: "10".into() }
    }
    #[test]
    fn shows_what_was_chosen() {
        let w = |apr: f64, n: f64| json!({ "aprPct": apr, "earnedUsd": 12.5, "vsHoldUsd": n, "inRangePct": 40.0, "days": 30.0 });
        let v = json!({ "answer": { "amountUsd": 500.0, "range": "±10%", "best": "base:0xab", "words": "A <did> best" }, "pools": [
            { "key": "base:0xab", "pair": "WETH-USDC", "chain": "Base", "dex": "Aero", "risk": "A", "yours": { "canStake": true, "better": "staked", "staked": w(60.0, 3.0), "fees": w(40.0, 2.0), "warning": null } },
            { "key": "solana:So1", "pair": "SOL-USDC", "chain": "Solana", "dex": "Orca", "risk": "B", "yours": { "canStake": false, "better": null, "staked": null, "fees": null, "warning": null } } ] });
        let p = pick(&["base:0xab", "solana:So1"]);
        let h = table(&v, &p);
        for want in ["A &lt;did&gt; best", "Did best", "60.0% a year", "+$3.00", "not measured", "pools=solana%3ASo1"] {
            assert!(h.contains(want), "missing {want}");
        }
        assert_eq!(h.matches("Did best").count(), 1);
        // Phones hide "vs hold" in the pools list; here it is the point.
        assert!(!h.contains(r#"<table class="pools""#));
    }
    #[test]
    fn a_found_pool_can_be_added_once() {
        let v = json!({ "answer": { "words": "x", "best": { "key": "base:0xab" }, "biggest": { "key": "ethereum:0xcd" }, "mostFees": { "key": "ethereum:0xcd" } }, "pools": [{ "key": "base:0xab", "pair": "WETH-USDC" }, { "key": "ethereum:0xcd", "pair": "WETH-USDC" }] });
        let h = list(&v, &pick(&["base:0xAB"]));
        assert_eq!((h.matches(">Added<").count(), h.matches(">Compare<").count()), (1, 1));
        assert!(h.contains("Compare the top 2"));
        assert!(form(&pick(&[]), &Value::Null).contains(r#"class="on" aria-current="true">±10%"#));
    }
}
