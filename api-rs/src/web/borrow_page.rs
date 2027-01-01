//! `/borrow`: where a coin can be borrowed against another, cheapest first, and `/borrow/at`, one of those places in the
//! side panel. Every number and choice is the `borrow_options` answer. A loan BTB can build goes to the sign page
//! (`direct`), which keeps its own check and preview; any other place opens in the protocol's own app.

use super::*;

const LEAST: [(&str, &str); 3] = [("1000000", "$1M or more"), ("100000", "$100K or more"), ("0", "Any amount")];
/// Rows before "Show all".
const SHOWN: usize = 12;

const CSS: &str = "
.bwf.bwf{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin:0 0 16px}.bwc{display:grid;gap:4px;min-width:0;padding:14px 18px;border-radius:var(--r);background:var(--card)}.bwc>span{color:var(--mute);font-size:var(--t-foot)}.bwc>div{display:flex;align-items:center;gap:12px;min-width:0}
.bwc input[inputmode],.bwc input[inputmode]:focus{flex:1;min-width:0;width:100%;height:44px;padding:0;border:0!important;outline:0;background:none!important;box-shadow:none!important;color:var(--text);font:inherit;font-size:var(--t-title);font-weight:600;font-variant-numeric:tabular-nums}.bwc>div:focus-within{box-shadow:0 2px 0 -1px var(--blue)}
.bwc .tbf .x{display:none}.bwc .tbf .tbp.tbp,.bwc .tbf .tbp.tbp:hover{padding:0 14px;border-radius:999px!important;background:var(--fill);color:var(--text);box-shadow:none}.bwn{grid-column:1/-1;display:flex;flex-wrap:wrap;gap:8px}.bws{margin:0 0 4px;color:var(--soft);font-size:var(--t-sub);line-height:1.5}
.bwl tbody tr{position:relative}main table.lean .tkn.bwt{display:flex;flex-wrap:nowrap;align-items:center;gap:12px;min-width:0}.bwl .tkn a::after{content:'';position:absolute;inset:0}.bwl .tkn a:focus-visible{outline:0}.bwl tr:has(a:focus-visible){outline:2px solid var(--blue)}@media (hover:hover){.bwl tbody tr:hover b{color:var(--blue)}}
.bwp{display:inline-flex;vertical-align:-3px;margin-right:6px}main .bwp .lgo.lgo{width:16px;height:16px;font-size:var(--t-cap)}.bwp .lgo+.lgo{margin-left:-4px}main table.lean .bwp .lgo img{margin:0}.bwl .careful,.bwo .careful{color:var(--amber)}
.bwh{display:flex;align-items:center;gap:12px;margin:0 0 16px}.bwh h1{margin:0;font-size:var(--t-title2)}.bwh p{margin:2px 0 0;color:var(--mute);font-size:var(--t-sub)}main .bwh .lgo.lgo{width:40px;height:40px}main .lgo>img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:var(--card)}
.bwx{display:grid;gap:12px;max-width:560px;margin:0 auto}.bwx .bwc b{flex:none;font-size:var(--t-head)}.bwx .bwc small{color:var(--mute);font-size:var(--t-foot)}.bwx .picks{margin:0}.bwo{display:grid;gap:12px}.bwo p{margin:0;color:var(--soft);font-size:var(--t-sub);line-height:1.5}.bwo .btn.go{width:100%;height:var(--ctl-l);justify-content:center}.bwo[aria-busy=true]{opacity:.55}
.bwo .glist{border-radius:var(--r);background:var(--card);overflow:hidden}.bwo .glist>div{display:flex;align-items:center;justify-content:space-between;gap:20px;min-height:48px;margin:0 18px;padding:8px 0;box-sizing:border-box;border-top:.5px solid var(--sep);font-size:var(--t-body)}.bwo .glist>div:first-child{border-top:0}.bwo .glist b{flex:none;font-weight:600;font-variant-numeric:tabular-nums}.bwo .glist small{display:block;margin-top:1px;color:var(--mute);font-size:var(--t-foot);line-height:1.35}
@media (max-width:640px){.bwf.bwf{grid-template-columns:minmax(0,1fr);gap:8px}.bwc{padding:10px 16px}}
";

fn n(v: &Value) -> Option<f64> {
    v.as_f64()
}
fn pct(v: &Value) -> String {
    n(v).map_or("Not known".into(), |x| format!("{x:.2}%"))
}
/// Under a thousand with cents, so a small loan's cost is not rounded away.
fn cash(x: f64) -> String {
    if x > 0.0 && x < 0.01 { "under $0.01".into() } else if x.abs() < 1000.0 { format!("${x:.2}") } else { usd(x) }
}
fn price(x: f64) -> String {
    if x >= 1000.0 { usd(x) } else if x >= 1.0 { format!("${x:.2}") } else { format!("${}", crate::swap::locale_sig(x, 4)) }
}

/// A logo with the first letter behind it, for when the picture does not come.
fn logo(name: &str, url: &Value) -> String {
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let img = url.as_str().filter(|u| !u.is_empty()).map(|u| format!(r#"<img src="{}" alt="" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(u))).unwrap_or_default();
    format!(r#"<span class="lgo" aria-hidden="true">{}{img}</span>"#, esc(&letter))
}

/// The coin as people say it: the wrapped form of a chain's coin is that coin.
fn said(coin: &str) -> &str {
    match coin.to_lowercase().as_str() { "stable" | "stablecoin" | "usd" => "a dollar coin", _ => coin }
}

/// The place's name: with its market where a protocol has several people know by name (Aave V3 Lido, Aave V4 Bluechip).
fn name(m: &Value) -> String {
    let (p, k) = (s(m, "protocol"), s(m, "market"));
    if k.is_empty() || k.starts_with("0x") || k.contains("pool") || k.contains("vault") { p.to_string() } else { format!("{p} {k}") }
}
fn owed(m: &Value) -> &str {
    m["borrowName"].as_str().unwrap_or(s(m, "borrow"))
}

/// What the address asks for, with the defaults that make the first view useful.
struct Want<'a> { coll: &'a str, borrow: &'a str, chain: &'a str, least: &'a str, give: &'a str, take: &'a str }

fn want(qm: &HashMap<String, String>) -> Want<'_> {
    let or = |k: &str, d: &'static str| Some(q(qm, k)).filter(|x| !x.is_empty() && x.len() <= 64).unwrap_or(d);
    let amount = |k: &str| Some(q(qm, k)).filter(|a| a.len() <= 30 && swap_page::valid_amount(a)).unwrap_or("");
    Want { coll: or("collateral", "ETH"), borrow: or("borrow", "USDC"), chain: or("chain", ""), least: LEAST.iter().map(|l| l.0).find(|l| *l == q(qm, "least")).unwrap_or(LEAST[0].0), give: amount("collateralAmount"), take: amount("borrowAmount") }
}

impl Want<'_> {
    /// The tool's arguments.
    fn ask(&self) -> Map<String, Value> {
        let num = |x: &str| x.parse::<f64>().ok().map_or(Value::Null, |x| json!(x));
        args(&[("collateral", json!(self.coll)), ("borrow", json!(self.borrow)), ("chain", json!(self.chain)), ("collateralAmount", num(self.give)), ("borrowAmount", num(self.take)), ("estimate", json!(true)), ("limit", json!(50))])
    }
    /// This page with some of it changed.
    fn link(&self, change: &[(&str, &str)]) -> String {
        let of = |k: &str, now: &str| change.iter().find(|c| c.0 == k).map_or(now, |c| c.1).to_string();
        let least = of("least", self.least);
        format!("/borrow?{}", qs(&[("collateral", of("collateral", self.coll)), ("borrow", of("borrow", self.borrow)), ("collateralAmount", of("collateralAmount", self.give)), ("borrowAmount", of("borrowAmount", self.take)), ("chain", of("chain", self.chain)), ("least", if least == LEAST[0].0 { String::new() } else { least })]))
    }
}

/// The panel of one place.
fn at_link(w: &Want, m: &Value) -> String {
    let chain = n(&m["chainId"]).map_or("solana".to_string(), |c| c.to_string());
    // The coin as it was asked for, so lending ETH stays ETH; a group of coins becomes the one this place takes.
    let one = |asked: &str, sym: &str, addr: &str| if m["payWith"][0].as_str().is_some_and(|c| c.eq_ignore_ascii_case(asked)) { asked.to_string() } else if s(m, addr).is_empty() { s(m, sym).to_string() } else { s(m, addr).to_string() };
    format!("/borrow/at?{}", qs(&[("collateral", one(w.coll, "collateral", "collateralAddress")), ("borrow", s(m, "borrowAddress").to_string()), ("chain", chain), ("protocol", s(m, "protocol").to_string()), ("market", s(m, "market").to_string()), ("left", n(&m["availableToBorrowUsd"]).map(crate::pools::num_text).unwrap_or_default()), ("collateralAmount", w.give.to_string()), ("borrowAmount", w.take.to_string())]))
}

fn row(w: &Want, m: &Value) -> String {
    let (l, g) = (&m["loan"], &m["logos"]);
    let coins = format!(r#"<span class="bwp">{}{}{}</span>"#, logo(s(m, "collateral"), &g["collateral"]), logo(s(m, "borrow"), &g["borrow"]), logo(s(m, "chainName"), &g["chain"]));
    let sold = match (n(&l["soldOffAtPriceUsd"]), n(&l["soldOffIfCollateralFallsPct"])) {
        (Some(p), Some(f)) => (format!("under {}", price(p)), format!("{f:.0}% lower"), f < 25.0),
        (None, Some(f)) => (format!("{f:.0}% lower"), String::new(), f < 25.0),
        _ => ("Not known".into(), String::new(), false),
    };
    let careful = if sold.2 { r#" class="careful""# } else { "" };
    // On a phone the two middle columns are one line under the name.
    let room = match (n(&l["maxBorrowUsd"]), n(&m["availableToBorrowUsd"])) { (Some(a), Some(b)) => format!("Up to {}, {} left", usd(a), usd(b)), (Some(a), None) => format!("Up to {}", usd(a)), _ => "Limit not known".into() };
    let reward = n(&l["yearRewardUsd"]).map(|r| format!(", {} back", cash(r))).unwrap_or_default();
    format!(
        r#"<tr><td><div class="tkn bwt">{}<span><a href="{}"><b>{}</b></a><small>{coins}{} for {} on {}</small><small class="us">{}</small><small class="us">Sold off {}</small></span></div></td><td class="n"><b>{}</b><small>{}</small></td><td class="n xs">{}</td><td class="n xs">{}</td><td class="n xs"><span{careful}>{}</span><small>{}</small></td></tr>"#,
        logo(s(m, "protocol"), &g["protocol"]), esc(&at_link(w, m)), esc(&name(m)), esc(s(m, "collateral")), esc(owed(m)), esc(s(m, "chainName")), room, sold.0,
        pct(&m["borrowApyPct"]), n(&l["yearCostUsd"]).map_or("Cost not known".into(), |c| format!("{} a year{reward}", cash(c))),
        n(&l["maxBorrowUsd"]).map_or("Not known".into(), usd), n(&m["availableToBorrowUsd"]).map_or(if m["rateNote"].is_string() { "No limit known".into() } else { "Not known".into() }, usd),
        sold.0, sold.1
    )
}

/// The loan all rows are measured with, in one sentence: what was typed, and what BTB filled in.
fn sentence(w: &Want, v: &Value) -> String {
    let l = &v["loan"];
    let (Some(give), Some(take)) = (n(&l["collateralUsd"]), n(&l["borrowUsd"])) else { return v["loanNote"].as_str().map(esc).unwrap_or_default() };
    let (coll, borrow) = (esc(said(w.coll)), esc(said(w.borrow)));
    match (w.give.is_empty(), w.take.is_empty()) {
        (true, true) => format!("Example: you give {coll} worth {} and borrow {} of {borrow}. Type your own amounts above.", usd(give), usd(take)),
        (false, true) => format!("Counted with a loan of {}, {}% of what you give. Type how much you want to borrow to change it.", cash(take), num_text(&l["loanToValuePct"])),
        (true, false) => format!("Counted with {coll} worth {} given, so the loan is {}% of it. Type how much you give to change it.", cash(give), num_text(&l["loanToValuePct"])),
        _ => format!("You give {} and borrow {}, {}% of it.", cash(give), cash(take), num_text(&l["loanToValuePct"])),
    }
}
fn num_text(v: &Value) -> String {
    n(v).map_or("not known".into(), crate::pools::num_text)
}

fn left_out(w: &Want, v: &Value) -> String {
    let o = |k: &str| v["leftOut"][k].as_u64().unwrap_or(0) as usize;
    let mut l = Vec::new();
    if o("tooLittleLeftToLend") > 0 {
        let k = o("tooLittleLeftToLend");
        let why = if w.least == "0" { "too little left for this loan" } else { "too little left to lend" };
        l.push(format!("{} {} {why}", ui::count(k, "place"), if k == 1 { "has" } else { "have" }));
    }
    if o("lendTooLittleAgainstIt") > 0 { l.push(format!("{} would not lend this much against it", ui::count(o("lendTooLittleAgainstIt"), "place"))); }
    if o("takeNoMoreCollateral") > 0 { l.push(format!("{} {} no more {} right now", ui::count(o("takeNoMoreCollateral"), "place"), if o("takeNoMoreCollateral") == 1 { "takes" } else { "take" }, esc(w.coll))); }
    if l.is_empty() { String::new() } else { let small = if w.least != "0" && o("tooLittleLeftToLend") > 0 { format!(r#" <a href="{}">Show small places too</a>"#, esc(&w.link(&[("least", "0")]))) } else { String::new() }; format!(r#"<p class="lean-n">Left out: {}.{small}</p>"#, l.join(", ")) }
}

/// The quiet lines about another coin that costs less.
fn cheaper(w: &Want, v: &Value) -> String {
    v["cheaperWith"].as_array().into_iter().flatten().map(|c| {
        let to = s(c, "to");
        // The amount typed was of the old coin: a dollar is a dollar, another Bitcoin coin too.
        format!(r#"<p class="lean-n">{} {} <a href="{}">See {}</a></p>"#, esc(s(c, "text")), esc(s(c, "remember")), esc(&w.link(&[(if s(c, "change") == "borrow" { "borrow" } else { "collateral" }, to)])), esc(to))
    }).collect()
}

/// The dropdown of coins or chains from the tool's own list, with what is chosen always in it.
fn pick(name: &str, title: &str, cur: &str, none: &str, list: &Value, value: &str, label: &str, first: Option<(&str, &str)>) -> String {
    let mut opts: Vec<(String, String)> = first.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
    let mut logos: Vec<String> = first.iter().map(|_| String::new()).collect();
    for c in list.as_array().into_iter().flatten() {
        opts.push((s(c, value).to_string(), s(c, label).to_string()));
        logos.push(s(c, "logo").to_string());
    }
    if !cur.is_empty() && !opts.iter().any(|o| o.0.eq_ignore_ascii_case(cur)) {
        opts.push((cur.to_string(), cur.to_string()));
        logos.push(String::new());
    }
    // Next to an amount the coin says enough by itself.
    ui::Pick { name, title, cur, none, opts: &opts, logos: &logos }.filter().replacen(r#"<span class="tx">Coin: "#, r#"<span class="tx">"#, 1)
}

fn form(w: &Want, v: &Value) -> String {
    let c = &v["coins"];
    let hint = |typed: &str, k: &str| if typed.is_empty() { v["loan"][k].as_str().map(|a| short(a)).unwrap_or("0".into()) } else { "0".into() };
    let card = |label: &str, name: &str, cur: &str, hint: String, coin: String| format!(r#"<div class="bwc"><span>{label}</span><div><input name="{name}" inputmode="decimal" autocomplete="off" value="{}" placeholder="{}" aria-label="{label}, amount">{coin}</div></div>"#, esc(cur), esc(&hint));
    let least: Vec<(String, String)> = LEAST.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
    format!(
        r#"<form class="tb bwf" id="bw" action="/borrow" method="get">{}{}<div class="bwn">{}{}<noscript><button class="btn go">Show places</button></noscript></div></form>"#,
        card("You give", "collateralAmount", w.give, hint(w.give, "collateralAmount"), pick("collateral", "Coin", w.coll, "", &c["collateral"], "symbol", "name", None)),
        card("You borrow", "borrowAmount", w.take, hint(w.take, "borrowAmount"), pick("borrow", "Coin", w.borrow, "", &c["borrow"], "symbol", "name", None)),
        pick("chain", "Chain", w.chain, "", &c["chains"], "chain", "name", Some(("", "All chains"))),
        ui::Pick { name: "least", title: "Left to lend", cur: w.least, none: LEAST[0].0, opts: &least, logos: &[] }.setting()
    )
}

/// Six digits are enough next to a person's own number.
fn short(a: &str) -> String {
    a.parse::<f64>().map_or(a.to_string(), |x| crate::swap::locale_sig(x, if x >= 1000.0 { 7 } else { 4 })).replace(',', "")
}

/// `/borrow?collateral=ETH&borrow=USDC&collateralAmount=&borrowAmount=&chain=&least=`
pub async fn page(State(app): State<App>, Query(qm): Q) -> Response {
    let w = want(&qm);
    let mut a = w.ask();
    a.insert("minAvailableUsd".into(), json!(w.least.parse::<f64>().unwrap_or(0.0)));
    a.insert("coins".into(), json!(true));
    let (v, err) = match api(&app, "borrow_options", a).await {
        Ok(v) => (v, String::new()),
        // The form stays usable, whatever was asked for.
        Err(e) => (api_uncounted(&app, "borrow_options", args(&[("collateral", json!("ETH")), ("borrow", json!("USDC")), ("coins", json!(true)), ("limit", json!(1))])).await.map(|v| json!({ "coins": v["coins"] })).unwrap_or(Value::Null), note(&e, true)),
    };
    let title = format!("Borrow {} against {}", said(w.borrow), w.coll);
    let mut pg = Page::new(&title, "borrow", None);
    pg.desc = Some("Compare what it costs to borrow against your crypto on Aave, Morpho, Compound, Spark, Fluid, Venus and Kamino: interest a year, how much is left to lend and the price at which your collateral is sold.");
    pg.canonical = Some("/borrow");
    pg.tools.extend(["borrow_options", "loan_health", "build_bundle"]);
    pg.extra_js = Some(JS);
    ok(pg.render(&format!(r#"<style>{CSS}</style><h1 class="sr">{}</h1><div class="lean-top">{}</div>{}{err}{}{}"#, esc(&title), nav::pills("borrow"), form(&w, &v), list(&w, &v), ui::answers("About borrowing", &answers::borrow(w.coll, said(w.borrow), &v)))), "public, max-age=30")
}

fn list(w: &Want, v: &Value) -> String {
    let rows: Vec<String> = v["markets"].as_array().into_iter().flatten().map(|m| row(w, m)).collect();
    if rows.is_empty() {
        return format!(r#"<p class="lean-0">{}</p>{}"#, esc(s(v, "answer")), left_out(w, v));
    }
    let head = format!(r#"<th>Place</th><th class="n">Interest now</th><th class="n xs">You can borrow up to</th><th class="n xs">Left to lend</th><th class="n xs">Sold off if {} is</th>"#, esc(w.coll));
    let total = v["matches"].as_u64().unwrap_or(0) as usize;
    let more = if total > rows.len() { format!(r#"<p class="lean-n">These are the {} cheapest of {total}. Choose a chain to see others.</p>"#, rows.len()) } else { String::new() };
    format!(
        r#"<p class="bws">{} lend{} {} against {}, cheapest first. {}</p>{}<div class="bwl">{}</div>{more}{}<p class="lean-n">Interest changes all the time. If {} falls to the price shown, part or all of what you gave is sold to pay the loan back, with a penalty. That price is an estimate for the loan above and moves as interest adds up. Not financial advice.</p>"#,
        ui::count(total, "place"), if total == 1 { "s" } else { "" }, esc(said(w.borrow)), esc(w.coll), sentence(w, v), cheaper(w, v), ui::lean(&head, &rows, SHOWN), left_out(w, v), esc(w.coll)
    )
}

// ---- one place ----

/// The place an address of the panel names, with the loan in it. When the loan does not fit, the place comes without it.
async fn find(app: &App, qm: &HashMap<String, String>) -> Result<(Value, Value, bool), String> {
    let w = want(qm);
    let mut a = w.ask();
    a.insert("protocol".into(), json!(q(qm, "protocol")));
    a.insert("minAvailableUsd".into(), json!(0));
    let same = |v: &Value| closest(v, qm);
    let v = api_uncounted(app, "borrow_options", a.clone()).await?;
    if let Some(m) = same(&v) {
        return Ok((v, m, true));
    }
    a.remove("borrowAmount");
    let v = api_uncounted(app, "borrow_options", a.clone()).await?;
    if let Some(m) = same(&v) {
        return Ok((v, m, false));
    }
    a.remove("collateralAmount");
    let v = api_uncounted(app, "borrow_options", a).await?;
    same(&v).map(|m| (v, m, false)).ok_or("This place is not in the live list right now, or it takes no more of this coin.".into())
}

/// Some places have the same name twice (two Aave V4 hubs): the one with about as much left to lend is the one pressed.
fn closest(v: &Value, qm: &HashMap<String, String>) -> Option<Value> {
    let left = q(qm, "left").parse::<f64>().unwrap_or(0.0);
    let far = |m: &Value| (n(&m["availableToBorrowUsd"]).unwrap_or(0.0) - left).abs();
    v["markets"].as_array()?.iter().filter(|m| s(m, "protocol") == q(qm, "protocol") && s(m, "market") == q(qm, "market")).min_by(|a, b| far(a).total_cmp(&far(b))).cloned()
}

/// What the wallet holds of the coin that is given: (coin, balance).
async fn held(app: &App, h: &HeaderMap, m: &Value) -> Vec<(String, f64)> {
    if m["canBuild"] == true && s(m, "protocol") == "Kamino" {
        let Some(w) = cookie_sol(h) else { return vec![] };
        return crate::kamino::payable(&app.http, s(m, "collateralAddress"), s(m, "collateral"), &w).await.into_iter().filter_map(|(sym, bal, _)| Some((sym, bal.parse().ok()?))).collect();
    }
    if m["chainId"] == crate::sui::CHAIN_ID {
        let Some(w) = cookie_sui(h) else { return vec![] };
        return crate::sui::wallet::spendable(&app.http, &w, s(m, "collateralAddress")).await.into_iter().filter_map(|(_, max)| Some((s(m, "collateral").to_string(), max.parse().ok()?))).collect();
    }
    let (Some(w), Some(chain)) = (cookie_wallet(h).filter(|w| is_evm(w)), m["chainId"].as_i64()) else { return vec![] };
    if m["canBuild"] != true { return vec![]; }
    crate::builders::payable(&app.http, chain, s(m, "collateralAddress"), s(m, "collateral"), &w).await.into_iter().filter_map(|(sym, bal, _)| Some((sym, bal.parse().ok()?))).collect()
}

/// The coin that is given in this panel: the chain's own, when it was asked for and the place takes it.
fn given<'a>(m: &'a Value, asked: &str) -> &'a str {
    m["payWith"][0].as_str().filter(|c| c.eq_ignore_ascii_case(asked)).unwrap_or(s(m, "collateral"))
}

/// The numbers and the one button.
fn result(w: &Want, v: &Value, m: &Value, fits: bool, have: &[(String, f64)]) -> String {
    let (l, x) = (&v["loan"], &m["loan"]);
    let coin = given(m, w.coll);
    let typed = !w.give.is_empty() || !w.take.is_empty();
    let stat = |k: &str, sub: String, b: String| format!(r#"<div><span>{k}<small>{sub}</small></span><b>{b}</b></div>"#);
    let mut h = stat("Interest now", n(&x["yearCostUsd"]).filter(|_| fits).map(|c| format!("{} a year on this loan", cash(c))).unwrap_or("It changes all the time".into()), pct(&m["borrowApyPct"]));
    if let Some(r) = n(&m["borrowRewardApyPct"]) { h += &stat("Paid back in rewards", "Can stop at any time".into(), format!("{r:.2}%")); }
    h += &stat("You can borrow up to", format!("{}% of what you give, or what is left", num_text(&m["maxLtvPct"])), n(&x["maxBorrowUsd"]).map_or("Not known".into(), cash));
    h += &stat("Left to lend", "For everybody together".into(), n(&m["availableToBorrowUsd"]).map_or("Not known".into(), usd));
    if fits {
        let fall = n(&x["soldOffIfCollateralFallsPct"]);
        let (sub, b) = match (n(&x["soldOffAtPriceUsd"]), fall) {
            (Some(p), Some(f)) => (format!("{f:.0}% under today's {}", n(&l["collateralPriceUsd"]).map_or("price".into(), price)), price(p)),
            (None, Some(f)) => ("Under today's price".into(), format!("{f:.0}%")),
            _ => (format!("{} does not say it in its data", esc(s(m, "protocol"))), "Not known".into()),
        };
        h += &stat(&format!("Sold off if {} falls to", esc(coin)), sub, if fall.is_some_and(|f| f < 25.0) { format!(r#"<span class="careful">{b}</span>"#) } else { b });
    }
    let words = |t: String| format!("<p>{t}</p>");
    let mut out = if typed && fits { String::new() } else if fits { words(format!("Example: {} {} given, {} {} borrowed. Type your own amounts.", short(s(l, "collateralAmount")), esc(coin), short(s(l, "borrowAmount")), esc(s(m, "borrow")))) } else { String::new() };
    out += &format!(r#"<div class="glist">{h}</div>"#);
    for t in [&m["rateNote"], &m["restricted"]].iter().filter_map(|t| t.as_str()) { out += &words(esc(t)); }
    if !fits {
        return out + &words(format!(r#"<span class="careful">This loan does not fit here. Borrow less, or give more {}.</span>"#, esc(coin)));
    }
    out += &words("At that price part or all of what you gave is sold to pay the loan back, with a penalty. The price is an estimate: interest adds up, so it moves closer with time.".to_string());
    let app = m["app"].as_str().filter(|u| u.starts_with("https://"));
    // On Solana and on Aave V4 the borrow tool itself is the step.
    let sol = m["build"]["args"].is_object().then(|| json!({ "chain": m["build"]["args"]["chain"], "tool": m["build"]["tool"], "args": m["build"]["args"] }));
    let step = sol.as_ref().unwrap_or(&m["build"]["step"]);
    if !step.is_object() {
        if m["canBuild"] == true { return out + &words("The price of this coin is not known right now. Type both amounts to go on.".into()); }
        return out + &match app {
            Some(u) => format!(r#"<a class="btn go" href="{}" target="_blank" rel="noopener noreferrer">Open {}</a><p>BTB cannot open this loan itself. You do it in {}'s own app.</p>"#, esc(u), esc(s(m, "protocol")), esc(s(m, "protocol"))),
            None => words("BTB cannot open this loan itself.".into()),
        };
    }
    if !typed { return out; }
    let need = s(l, "collateralAmount").parse::<f64>().unwrap_or(0.0);
    if let Some((_, b)) = have.iter().find(|(c, _)| c.eq_ignore_ascii_case(coin)).filter(|(_, b)| *b < need) {
        return out + &words(format!(r#"<span class="careful">Your wallet has {} {}, less than this loan needs.</span>"#, crate::swap::locale_sig(*b, 6), esc(coin)));
    }
    out + &direct::button(&format!("Give {} {coin}, borrow {} {}", short(s(l, "collateralAmount")), short(s(l, "borrowAmount")), s(m, "borrow")), "btn go", step)
        + &words("Next you see a full check before you sign anything.".into())
}

/// `/borrow/at/data`: the numbers again for what was typed, as a fragment.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    swap_page::fragment(match find(&app, &qm).await {
        Ok((v, m, fits)) => { let have = held(&app, &h, &m).await; result(&want(&qm), &v, &m, fits, &have) }
        Err(e) => note(&e, true),
    })
}

/// `/borrow/at?collateral=&borrow=&chain=&protocol=&market=`: one place, opened in the side panel.
pub async fn at(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Borrow", "borrow", None);
    pg.noindex = true;
    pg.tools.extend(["borrow_options", "build_bundle"]);
    let (v, m, fits) = match find(&app, &qm).await {
        Ok(x) => x,
        Err(e) => return (StatusCode::NOT_FOUND, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], pg.render(&format!(r#"<h1 class="sr">Borrow</h1>{}<a class="btn" href="/borrow">All places</a>"#, note(&e, true)))).into_response(),
    };
    let w = want(&qm);
    let have = held(&app, &h, &m).await;
    let body = panel(&w, &qm, &v, &m, fits, &have);
    pg.extra_js = Some(JS);
    ok(pg.render(&body), "no-store")
}

fn panel(w: &Want, qm: &HashMap<String, String>, v: &Value, m: &Value, fits: bool, have: &[(String, f64)]) -> String {
    let (coin, g) = (given(m, w.coll), &m["logos"]);
    let address = |coll: &str| format!("/borrow/at?{}", qs(&[("collateral", coll.to_string()), ("borrow", q(qm, "borrow").to_string()), ("chain", w.chain.to_string()), ("protocol", q(qm, "protocol").to_string()), ("market", q(qm, "market").to_string()), ("left", q(qm, "left").to_string()), ("collateralAmount", w.give.to_string()), ("borrowAmount", w.take.to_string()), ("embed", q(qm, "embed").to_string())]));
    // The coin itself or its wrapped form, where the place takes both.
    let both: String = m["payWith"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).map(|c| format!(r#"<a href="{}"{}>{}</a>"#, esc(&address(c)), if c.eq_ignore_ascii_case(coin) { r#" class="on" aria-current="true""# } else { "" }, esc(c))).collect();
    let both = if both.is_empty() { both } else { format!(r#"<div class="picks" role="group" aria-label="Give">{both}</div>"#) };
    let bal = have.iter().find(|(c, _)| c.eq_ignore_ascii_case(coin)).map(|(c, b)| format!("<small>Your wallet has {} {}</small>", crate::swap::locale_sig(*b, 6), esc(c))).unwrap_or_default();
    let hint = |k: &str| v["loan"][k].as_str().map(short).unwrap_or("0".into());
    let card = |label: &str, name: &str, cur: &str, k: &str, sym: &str, img: &Value, more: &str| format!(r#"<div class="bwc"><span>{label}</span><div><input name="{name}" inputmode="decimal" autocomplete="off" value="{}" placeholder="{}" aria-label="{label}, amount">{}<b>{}</b></div>{more}</div>"#, esc(cur), esc(&hint(k)), logo(sym, img), esc(sym));
    format!(
        r#"<style>{CSS}</style><div class="bwx" id="bwa"><div class="bwh">{}<div><h1>{}</h1><p>{} for {} on {}</p></div></div>{both}{}{}<div class="bwo" id="bwo" aria-live="polite">{}</div></div>"#,
        logo(s(m, "protocol"), &g["protocol"]), esc(&name(m)), esc(coin), esc(owed(m)), esc(s(m, "chainName")),
        card("You give", "collateralAmount", w.give, "collateralAmount", coin, &g["collateral"], &bal), card("You borrow", "borrowAmount", w.take, "borrowAmount", owed(m), &g["borrow"], ""),
        result(w, v, m, fits, have)
    )
}

/// The list asks again for a typed amount, the panel only for its numbers.
const JS: &str = r##"(function(){
function clean(i){var v=i.value.replace(/,/g,'.').replace(/[^0-9.]/g,''),p=v.split('.');if(p.length>2)v=p[0]+'.'+p.slice(1).join('');if(v[0]==='.')v='0'+v;if(v!==i.value)i.value=v}
var f=document.getElementById('bw');if(f&&!f.dataset.init){f.dataset.init='1';var was={};
f.querySelectorAll('input[inputmode]').forEach(function(i){was[i.name]=i.value;i.addEventListener('input',function(){clean(i)});i.addEventListener('change',function(){i.value=i.value.replace(/\.$/,'');if(i.value!==was[i.name])f.requestSubmit()})})}
var a=document.getElementById('bwa');if(!a||a.dataset.init)return;a.dataset.init='1';var o=document.getElementById('bwo'),t=0,c=null;
function run(){if(c)c.abort();c=new AbortController();var q=new URLSearchParams(location.search);a.querySelectorAll('input[inputmode]').forEach(function(i){var v=i.value.replace(/\.$/,'');if(v)q.set(i.name,v);else q.delete(i.name)});
history.replaceState(history.state,'',location.pathname+'?'+q);a.querySelectorAll('.picks a').forEach(function(l){var u=new URL(l.href);['collateralAmount','borrowAmount'].forEach(function(k){if(q.get(k))u.searchParams.set(k,q.get(k));else u.searchParams.delete(k)});l.href=u.pathname+u.search});
o.setAttribute('aria-busy','true');fetch('/borrow/at/data?'+q,{credentials:'same-origin',cache:'no-store',signal:c.signal}).then(function(r){if(!r.ok)throw 0;return r.text()}).then(function(h){o.innerHTML=h;o.removeAttribute('aria-busy')}).catch(function(e){if(e&&e.name==='AbortError')return;o.removeAttribute('aria-busy');o.innerHTML='<p>Could not work this out. Check your connection and try again.</p>'})}
a.querySelectorAll('input[inputmode]').forEach(function(i){i.addEventListener('input',function(){clean(i);clearTimeout(t);/* An old button must not be pressed for a new number. */o.querySelectorAll('[data-sign-step]').forEach(function(b){b.disabled=true});t=setTimeout(run,500)})})})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn map(l: &[(&str, &str)]) -> HashMap<String, String> {
        l.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }
    fn market(can: bool) -> Value {
        json!({ "protocol": "Aave V3", "chain": "Base", "chainName": "Base", "chainId": 8453, "market": null, "collateral": "WETH", "borrow": "USDC", "collateralAddress": "0x4200000000000000000000000000000000000006", "borrowAddress": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
            "maxLtvPct": 80, "liquidationLtvPct": 83, "borrowApyPct": 4.72, "availableToBorrowUsd": 23_300_000.0, "canBuild": can, "app": "https://app.aave.com/", "payWith": ["ETH", "WETH"],
            "logos": { "protocol": "/logo/protocol/aave-v3", "chain": "/logo/chain/base", "collateral": "/logo/token/8453/0x4200000000000000000000000000000000000006", "borrow": null },
            "loan": { "yearCostUsd": 14.16, "maxBorrowUsd": 638.4, "soldOffAtPriceUsd": 723.2, "soldOffIfCollateralFallsPct": 54.7 },
            "build": if can { json!({ "tool": "build_bundle", "step": { "chain": "base", "actions": [{ "do": "lend", "args": { "token": "ETH", "amount": "0.5" } }, { "do": "borrow", "args": { "token": "USDC", "amount": "300" } }] } }) } else { Value::Null } })
    }
    fn answer(can: bool) -> Value {
        json!({ "matches": 1, "markets": [market(can)], "loan": { "collateralUsd": 798.0, "borrowUsd": 300.0, "collateralAmount": "0.5", "borrowAmount": "300", "collateralPriceUsd": 1596.0, "loanToValuePct": 37.6 },
            "leftOut": { "tooLittleLeftToLend": 21, "lendTooLittleAgainstIt": 1, "takeNoMoreCollateral": 0 },
            "cheaperWith": [{ "change": "borrow", "to": "RLUSD", "text": "RLUSD on Morpho, Ethereum costs 2.23%, 0.77 points less a year.", "remember": "You would then hold and owe RLUSD, not USDC." }] })
    }

    #[test]
    fn the_first_view_needs_no_input() {
        let m = map(&[]);
        let w = want(&m);
        assert_eq!((w.coll, w.borrow, w.least), ("ETH", "USDC", "1000000"));
        assert_eq!(w.ask()["estimate"], true);
        // Nonsense in the address is left out, not sent on.
        let m = map(&[("collateralAmount", "-5"), ("borrowAmount", "1e9"), ("least", "7"), ("collateral", "cbBTC")]);
        let w = want(&m);
        assert_eq!((w.coll, w.give, w.take, w.least), ("cbBTC", "", "", "1000000"));
        assert_eq!(w.link(&[("least", "0")]), "/borrow?collateral=cbBTC&borrow=USDC&least=0");
    }

    #[test]
    fn a_row_says_everything_and_opens_the_panel() {
        let m = map(&[("collateralAmount", "0.5")]);
        let h = list(&want(&m), &answer(true));
        for x in ["/logo/protocol/aave-v3", "/logo/chain/base", "/logo/token/8453/", "4.72%", "$14.16 a year", "$638", "$23.30M", "under $723.20", "55% lower", "RLUSD on Morpho", "hold and owe RLUSD", "Left out: 21 places have", "1 place would not lend"] {
            assert!(h.contains(x), "{x} in {h}");
        }
        assert!(h.contains("/borrow/at?collateral=ETH&amp;borrow=0x8335") && h.contains("collateralAmount=0.5") && h.contains("least=0"));
        // Without a picture the letter stays.
        assert!(h.contains(r#"aria-hidden="true">U</span>"#));
    }

    #[test]
    fn what_is_not_known_is_said() {
        let mut v = answer(false);
        v["markets"][0]["availableToBorrowUsd"] = Value::Null;
        v["markets"][0]["loan"] = json!({ "maxBorrowUsd": null, "yearCostUsd": null, "soldOffAtPriceUsd": null, "soldOffIfCollateralFallsPct": null });
        let m = map(&[]);
        let h = list(&want(&m), &v);
        assert!(h.matches("Not known").count() >= 3 && h.contains("Cost not known") && !h.contains("$0"), "{h}");
        let h = result(&want(&m), &v, &v["markets"][0], true, &[]);
        assert!(h.contains("does not say it in its data") && h.contains("<b>Not known</b>"));
    }

    #[test]
    fn only_a_typed_loan_that_fits_has_the_button() {
        let (v, typed, none) = (answer(true), map(&[("collateral", "ETH"), ("collateralAmount", "0.5")]), map(&[("collateral", "ETH")]));
        let m = &v["markets"][0];
        let h = result(&want(&typed), &v, m, true, &[("ETH".into(), 2.0)]);
        assert!(h.contains("data-sign-step") && h.contains("Give 0.5 ETH, borrow 300 USDC") && h.matches("btn go").count() == 1);
        assert!(!result(&want(&none), &v, m, true, &[]).contains("data-sign-step"));
        assert!(!result(&want(&typed), &v, m, false, &[]).contains("data-sign-step"));
        let h = result(&want(&typed), &v, m, true, &[("ETH".into(), 0.1), ("WETH".into(), 9.0)]);
        assert!(!h.contains("data-sign-step") && h.contains("Your wallet has 0.1 ETH, less than"));
        // Another lender: its own app, and the page says so.
        let v = answer(false);
        let h = result(&want(&typed), &v, &v["markets"][0], true, &[]);
        assert!(h.contains(r#"href="https://app.aave.com/" target="_blank" rel="noopener noreferrer">Open Aave V3"#) && h.contains("BTB cannot open this loan itself") && !h.contains("data-sign-step"));
    }

    #[test]
    fn two_places_of_one_name_are_told_apart() {
        let two = json!({ "markets": [{ "protocol": "Aave V4", "market": "Bluechip", "availableToBorrowUsd": 1_041_549, "borrowApyPct": 4.23 }, { "protocol": "Aave V4", "market": "Bluechip", "availableToBorrowUsd": 9_489_957, "borrowApyPct": 5.19 }] });
        let of = |left: &str| closest(&two, &map(&[("protocol", "Aave V4"), ("market", "Bluechip"), ("left", left)])).unwrap()["borrowApyPct"].clone();
        assert_eq!((of("9490000"), of("1041000"), of("")), (json!(5.19), json!(4.23), json!(4.23)));
        assert!(closest(&two, &map(&[("protocol", "Aave V4"), ("market", "Main")])).is_none());
        assert_eq!(name(&two["markets"][0]), "Aave V4 Bluechip");
        assert_eq!(name(&json!({ "protocol": "Morpho", "market": "0x91" })), "Morpho");
    }

    #[test]
    fn text_from_the_address_is_escaped() {
        let m = map(&[("collateral", "<b>x"), ("borrow", "\"><i>")]);
        let w = want(&m);
        let h = form(&w, &answer(true)) + &list(&w, &answer(true)) + &list(&w, &json!({ "answer": "none <b>x" }));
        assert!(!h.contains("<b>x") && !h.contains("<i>"), "{h}");
    }
}
