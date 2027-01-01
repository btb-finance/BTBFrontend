//! The Portfolio pages of the Rust site: `/portfolio` (enter or connect a wallet), `/portfolio/{wallet}` (where it stands and
//! what to do) and `/portfolio/{wallet}/do` (turn one suggested action into a sign link).
//!
//! Like every page here it only calls API tools and formats their answers: `wallet_overview` for the numbers, the build tools
//! for actions. Nothing is signed or sent by this server; the person signs in their own wallet on the sign page.

use super::*;
use axum::http::{HeaderValue, header};

/// Build tools a suggestion may call from this page, each returning a sign link for the wallet.
const DOTS: &str = r#"<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>"#;
const BUILDERS: &[&str] = &["build_lend", "build_withdraw", "build_vault_deposit", "build_vault_withdraw", "build_add_liquidity", "build_zap_liquidity", "build_swap", "build_tx", "build_revoke"];

fn count(v: &Value) -> usize {
    v.as_array().map(|a| a.len()).unwrap_or(0)
}

/// `/portfolio`: type or connect a wallet.
pub async fn entry(h: HeaderMap, Query(qm): Q) -> Response {
    let typed = q(&qm, "wallet");
    if is_wallet(typed) {
        return redirect(&format!("/portfolio/{typed}"));
    }
    // A wallet this browser connected before goes straight to its page, unless the person asked to change it.
    if q(&qm, "change").is_empty() {
        match connected(&h).as_slice() {
            [] => {}
            [(_, w)] => return redirect(&format!("/portfolio/{w}")),
            _ => return redirect("/portfolio/all"),
        }
    }
    let pg = Page::new("Portfolio", "portfolio", None);
    let bad_input = !typed.is_empty();
    let body = format!(
        r#"<h1 class="sr">Portfolio</h1><div class="pfe"><button class="btn go" type="button" id="connect">Connect wallet</button><div class="pfe-or">or look up any address</div>
<form method="get" action="/portfolio"><input name="wallet" aria-label="Wallet address" placeholder="0x..., a Solana or a Sui address" value="{}" autocomplete="off" autocapitalize="off" spellcheck="false" required><button class="btn" type="submit">Show</button></form>{}</div><p class="pfe-s"><a href="/portfolio/demo">See a sample</a></p>
<style>.pfe{{max-width:440px;margin:clamp(24px,10vh,96px) auto 0;padding:20px;background:var(--card);border:1px solid var(--line);border-radius:var(--r)}}.pfe .btn{{height:var(--ctl-l);font-size:var(--t-head)}}.pfe>.btn{{width:100%}}.pfe-or{{display:flex;align-items:center;gap:12px;margin:16px 0;color:var(--mute);font-size:var(--t-sub)}}.pfe-or:before,.pfe-or:after{{content:"";flex:1;height:1px;background:var(--line)}}.pfe form{{display:flex;gap:8px}}.pfe input{{flex:1;min-width:0;height:48px}}.pfe form .btn{{flex:none;padding:0 18px}}.pfe .note{{margin:12px 0 0}}.pfe-s{{text-align:center;margin:16px 0;font-size:var(--t-sub)}}</style>
"#,
        esc(typed),
        if bad_input { note("That does not look like a wallet address. EVM addresses start with 0x and have 42 characters, Sui addresses 66.", true) } else { String::new() }
    );
    // The same wallet menu as the button on top, so Solana wallets work here too.
    let js = "document.getElementById('connect').onclick=function(){document.getElementById('walletbtn').click()};";
    let mut pg = pg;
    pg.extra_js = Some(js);
    ok(pg.render(&body), "no-store")
}

/// The wallets this browser connected, the main one first, with the name of their network.
fn connected(h: &HeaderMap) -> Vec<(&'static str, String)> {
    [("Ethereum", cookie_wallet(h).filter(|w| is_evm(w))), ("Solana", cookie_sol(h)), ("Sui", cookie_sui(h))].into_iter().filter_map(|(n, w)| Some((n, w?))).collect()
}

/// Dollars for a portfolio: cents below $1 ("$0.06"), the shared format above.
pub(super) fn dollars(x: f64) -> String {
    if x.abs() >= 1.0 { usd(x) } else { format!("{}${:.2}", if x < 0.0 { "-" } else { "" }, x.abs()) }
}

fn money_cell(v: &Value) -> String {
    dollars(num(v))
}

/// A part of the page that changes with prices, under a name. The page asks for `live_parts` every few seconds and puts
/// each text where its name is, so nothing else on it moves.
pub(super) fn live(key: &str, html: &str) -> String {
    format!(r#"<span data-l="{}">{html}</span><!--l-->"#, esc(key))
}

/// Every named part of a page, taken from the page itself so both always say the same.
pub(super) fn live_parts(html: &str) -> Value {
    let (mut texts, mut widths) = (Map::new(), Map::new());
    for part in html.split(r#"<span data-l=""#).skip(1) {
        if let Some((key, rest)) = part.split_once(r#"">"#) && let Some((text, _)) = rest.split_once("</span><!--l-->") {
            texts.insert(key.into(), json!(text));
        }
    }
    for part in html.split(r#"data-w=""#).skip(1) {
        if let Some((key, rest)) = part.split_once(r#"" style="width:"#) && let Some((w, _)) = rest.split_once(['"', ';']) {
            widths.insert(key.into(), json!(w));
        }
    }
    json!({ "l": texts, "w": widths })
}

/// A short name for a coin or position in the keys above.
pub(super) fn live_key(kind: &str, chain: &str, address: &str) -> String {
    format!("{kind}{chain}.{}", address.trim_start_matches("0x").chars().take(12).collect::<String>().to_lowercase())
}

/// The first build call of a suggestion, as a link that turns it into a sign link.
fn do_link(wallet: &str, act: &Value) -> Option<String> {
    let step = act.as_array()?.first()?;
    let tool = step["tool"].as_str().filter(|t| BUILDERS.contains(t))?;
    Some(format!("/portfolio/{wallet}/do?tool={tool}&args={}", urlenc(&step["arguments"].to_string())))
}

/// 1234.5 -> "1,235"; 12.34567 -> "12.3457"; 0.000123456 -> "0.000123"; trailing zeros dropped.
pub(super) fn sig(x: f64) -> String {
    let a = x.abs();
    if a == 0.0 {
        return "0".into();
    }
    if a >= 1000.0 {
        return format!("{}{}", if x < 0.0 { "-" } else { "" }, thousands(a.round() as u64));
    }
    let decimals = if a >= 1.0 { 4 } else { ((-a.log10()).ceil() as usize + 3).min(10) };
    let t = format!("{x:.decimals$}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// One liquidity position: value, venue and status, the price range with where the price sits, both token amounts, fees and rewards.
pub(super) fn lp_card(p: &Value, manage: bool) -> String {
    // Closed with fees left: out of range would sound like something to wait for.
    let state = if p["closed"] == true { "<span>Closed</span>" } else { match p["inRange"].as_bool() { Some(true) if p["price"]["marketInRange"] == false => r#"<span class="warn">Market out of range</span>"#, Some(true) => r#"<span class="ok">In range</span>"#, Some(false) => r#"<span class="warn">Out of range</span>"#, None => "" } };
    let auto = if p["autoManaged"].as_bool() == Some(true) || p["autoManaged"]["active"] == true { " · auto" } else { "" };
    let fee = p["feePct"].as_f64().map(|f| format!(r#"<span class="fee">{}%</span>"#, sig(f))).unwrap_or_default();
    let sol = s(p, "chain") == "Solana";
    let id = p["tokenId"].as_str().filter(|t| !t.is_empty()).map(|t| if t.len() > 30 && t.is_ascii() { format!(r#"<span class="pid"> · {}..{}</span>"#, esc(&t[..if sol { 4 } else { 6 }]), esc(&t[t.len() - 4..])) } else { format!(r#"<span class="pid"> · #{}</span>"#, esc(t)) }).unwrap_or_default();
    // Both sit on the position's own row and open the side panel: Auto keeps it in range (or shows its settings), Manage
    // collects, removes or closes it (also one a BTB smart wallet or a gauge holds).
    let button = match s(p, "tokenId") {
        t if manage && !t.is_empty() => {
            let (c, t, pm) = (esc(&urlenc(&s(p, "chain").split_whitespace().next().unwrap_or("").to_lowercase())), esc(&urlenc(t)), esc(&urlenc(s(p, "positionManager"))));
            let can = !auto.is_empty() || p["chainId"].as_i64().is_some_and(|id| crate::autolp::plan::adapter_for(id, s(p, "positionManager")).is_some());
            let auto_btn = if can { format!(r#"<a class="btn" href="/portfolio/auto/start?chain={c}&id={t}&pm={pm}">{}</a>"#, if auto.is_empty() { "Auto" } else { "Auto on" }) } else { String::new() };
            format!(r#"<div class="act">{auto_btn}<a class="btn go" href="/lp/{c}/{t}?pm={pm}">Manage</a></div>"#)
        }
        _ => String::new(),
    };
    let k = |part: &str| format!("{}{part}", live_key("p", s(p, "chain"), if sol { s(p, "tokenId").to_string() } else { format!("{}{}", s(p, "dex"), s(p, "tokenId")) }.as_str().replace(' ', "").as_str()));
    let mut h = format!(
        r#"<div class="lp ic{}" data-nm="{}:{}:{}">{}<div class="a">{}{fee}</div><div class="v">{}</div><div class="b"><span class="nm"></span>{} · {}{id}</div><div class="c">{state}{auto}</div>{button}"#,
        if button.is_empty() { "" } else { " has" }, p["chainId"], esc(s(p, "tokenId")), esc(&s(p, "positionManager").to_lowercase()), pair_ico(p), esc(s(p, "pair")), live(&k("v"), &money_cell(&p["valueUsd"])), esc(&shown_dex(s(p, "dex"))), esc(s(p, "chain")), state = live(&k("s"), state)
    );
    // Price range, with the current price marked on it.
    let pr = &p["price"];
    if pr["range"].as_str() == Some("full range") {
        h.push_str(&format!(r#"<div class="rng full"><div class="lbl"><span>Full range</span><span>now <b>{}</b></span></div></div>"#, live(&k("r"), &sig(num(&pr["current"])))));
    } else if let (Some(lo), Some(hi), Some(cur)) = (pr["rangeLow"].as_f64(), pr["rangeHigh"].as_f64(), pr["current"].as_f64()) {
        if hi > lo {
            // A pool stopped at the edge of its range shows the market price: that is the one that has to come back.
            let (cur, now) = match pr["market"].as_f64() { Some(m) if pr["marketInRange"] == false => (m, "Market"), _ => (cur, "Now") };
            let at = ((cur - lo) / (hi - lo) * 100.0).clamp(0.0, 100.0);
            let out = cur < lo || cur > hi;
            let pct = |k: &str| pr[k].as_f64().map(|x| format!("{}%", sig((x.abs() * 10.0).round() / 10.0)));
            // A range open to the top has an end no price can reach: a sign says it, 20 digits do not fit.
            let top = |x: f64| if x >= 1e12 { "\u{221e}".to_string() } else { sig(x) };
            let far = |k: &str| pr[k].as_f64().is_some_and(|x| x.abs() >= 10_000.0);
            let hint = match (pr["toEnterPct"].as_f64(), pct("toEnterPct"), pct("toLowPct"), pct("toHighPct")) {
                (Some(x), Some(by), ..) => format!("Back in range if the price {} {by}", if x < 0.0 { "falls" } else { "rises" }),
                (None, _, Some(down), Some(_)) if far("toHighPct") => format!("Leaves range at -{down}"),
                (None, _, Some(down), Some(up)) => format!("Leaves range at -{down} or +{up}"),
                _ => String::new(),
            };
            h.push_str(&live(&k("r"), &format!(
                r#"<div class="rng{}"><div class="track"><div class="fill" style="left:0;right:0;--at:{at:.1}%"></div><i style="left:{at:.1}%"></i></div><div class="lbl"><span><em>Low</em><b>{}</b></span><span>{now}<b>{}</b></span><span><em>High</em><b>{}</b></span></div><div class="hint"><span>{hint}</span><span>{}</span></div></div>"#,
                if out { " out" } else { "" }, top(lo), if cur >= 1e12 { ">1T".to_string() } else { sig(cur) }, top(hi), esc(s(pr, "unit"))
            )));
        }
    }
    // Token 1 and token 2 in the position, and the fees waiting for each.
    let amounts: Vec<String> = p["amounts"].as_object().map(|m| m.iter().enumerate().map(|(i, (sym, a))| format!("<span><b>{}</b> {}</span>", live(&k(&format!("a{i}")), &sig(num(a))), esc(sym))).collect()).unwrap_or_default();
    if !amounts.is_empty() {
        h.push_str(&format!(r#"<div class="tk{}">{}</div>"#, if amounts.len() == 2 && h.contains("class=\"track\"") { " two" } else { "" }, amounts.concat()));
    }
    // Fees in the same order as the amounts, as bare numbers: the token names are already on the line above.
    let fee_nums: Vec<String> = p["amounts"].as_object().map(|m| m.keys().map(|sym| sig(num(&p["uncollectedFees"][sym.as_str()]))).collect()).unwrap_or_default();
    if num(&p["uncollectedFeesUsd"]) >= 0.01 || fee_nums.iter().any(|n| n != "0") {
        h.push_str(&format!(r#"<div class="tk m"><span>Fees</span><span>{}</span><span>{}</span></div>"#, fee_nums.join(" · "), live(&k("f"), &dollars(num(&p["uncollectedFeesUsd"])))));
    }
    if p["staked"].is_object() && num(&p["staked"]["earned"]) > 0.0 {
        h.push_str(&format!(r#"<div class="tk m"><span>Staked · earned {} {}{}</span></div>"#, sig(num(&p["staked"]["earned"])), esc(s(&p["staked"], "reward")), p["staked"]["earnedUsd"].as_f64().map(|u| format!(" ({})", dollars(u))).unwrap_or_default()));
    }
    h.push_str("</div>");
    h
}

/// The two coins of a pool position, one over the other, with the network in the corner.
fn pair_ico(p: &Value) -> String {
    let chain = s(p, "chain");
    let mut names = s(p, "pair").split(['-', '/']);
    let mut one = |k: &str, badge: bool| {
        // One letter: the coins overlap, two would be cut.
        let sym: String = names.next().unwrap_or("").chars().take(1).collect();
        // An unknown coin shows its letters, never the network's picture ("-" is no address).
        let pic = match s(p, k) { "" => token_ico(0, chain, "-", &sym, true), a => token_ico(p["chainId"].as_i64().unwrap_or(0), chain, a, &sym, true) };
        // Only the front one carries the network.
        if badge { pic } else { pic.split(r#"<img class="pf-chb""#).next().map(|x| if x.ends_with("</span>") { x.to_string() } else { format!("{x}</span>") }).unwrap_or_default() }
    };
    format!(r#"<span class="pico two">{}{}</span>"#, one("token0", false), one("token1", true))
}

/// The picture of a protocol; its first letters stand under it when there is none.
fn app_ico(g: &Value) -> String {
    let name = s(g, "protocol");
    let img = crate::logos::protocol_logo_path(s(g, "slug")).map(|u| format!(r#"<img src="{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&u))).unwrap_or_default();
    format!(r#"<span class="pico"><span class="pf-ico"><em>{}</em>{img}</span></span>"#, esc(&name.chars().take(2).collect::<String>()))
}

/// The withdraw panel of a lent token or a vault share, where BTB builds the withdrawal.
fn withdraw_href(protocol: &str, p: &Value) -> Option<String> {
    if protocol == "Kamino" {
        let kind = match s(p, "kind") { "aToken" => "unlend", "debt" => "repay", _ => return None };
        return Some(format!("/earn/withdraw?kind={kind}&chain=solana&token={}", urlenc(p["underlying"]["address"].as_str().filter(|a| crate::solana::is_address(a))?)));
    }
    let chain = p["chainId"].as_i64()?;
    match s(p, "kind") {
        "aToken" if p["chainId"] == crate::sui::CHAIN_ID => Some(format!("/earn/withdraw?kind=unlend&chain={chain}&token={}&vault={}", urlenc(p["address"].as_str()?), protocol.to_lowercase())),
        "aToken" if protocol == "Aave V3" => Some(format!("/earn/withdraw?kind=unlend&chain={chain}&token={}", urlenc(p["underlying"]["address"].as_str().filter(|a| is_evm(a))?))),
        "lent" if protocol == "Aave V4" && crate::aavev4::builds(chain) => Some(format!("/earn/withdraw?kind=unlend&chain={chain}&protocol=aave-v4&token={}&vault={}", urlenc(p["lent"]["address"].as_str().filter(|a| is_evm(a))?), urlenc(p["pool"].as_str().filter(|a| is_evm(a))?))),
        "vault" if p["underlying"].is_object() => Some(format!("/earn/withdraw?kind=unvault&chain={chain}&vault={}", urlenc(p["address"].as_str().filter(|a| is_evm(a))?))),
        _ => None,
    }
}

/// Staked AERO: each position with its votes, then what it can claim, with every coin named.
fn aero_rows(g: &Value) -> Option<String> {
    let all = g["positions"].as_array()?;
    let ico = app_ico(g);
    let mut h = String::new();
    for p in all.iter().filter(|p| s(p, "kind") == "locked" && p["votes"].is_array()) {
        let id = s(p, "tokenId");
        let n = count(&p["votes"]);
        let pays = if n == 0 { "No votes yet".to_string() } else { format!("{} a day", dollars(num(&p["lastingUsdPerDay"]))) };
        h.push_str(&format!(
            r#"<div class="prow ic has">{ico}<div class="a">{}</div><div class="v">{}</div><div class="b">{} AERO staked</div><div class="c">{}</div><div class="act"><a class="btn" href="/allocate?id={}">Vote</a></div></div>"#,
            esc(s(p, "name")), live(&live_key("v", "", id), &dollars(num(&p["usd"]))), sig(num(&p["amount"])), esc(&pays), esc(id)
        ));
        let mut coins: Vec<&Value> = all.iter().filter(|r| s(r, "kind") == "rewards" && s(r, "tokenId") == id).collect();
        if coins.is_empty() { continue; }
        coins.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
        let list: Vec<String> = coins.iter().map(|r| format!("{} {}", sig(num(&r["amount"])), s(r, "symbol"))).collect();
        h.push_str(&format!(
            r#"<div class="prow ic has">{ico}<div class="a">AERO rewards</div><div class="v">{}</div><div class="b">{}</div><div class="c">To claim</div><div class="act"><a class="btn go" href="/allocate/claim?id={}">Claim</a></div></div>"#,
            live(&live_key("w", "", id), &dollars(coins.iter().map(|r| num(&r["usd"])).sum())), esc(&list.join(", ")), esc(id)
        ));
    }
    let seen: f64 = all.iter().filter(|p| s(p, "kind") == "rewards" || s(p, "kind") == "locked" && p["votes"].is_array()).map(|p| num(&p["usd"])).sum();
    let rest = num(&g["usd"]) - seen;
    if !h.is_empty() && rest >= 1.0 {
        h.push_str(&prow(&ico, "Aero", "Other positions", &live(&live_key("o", "", "Aero"), &dollars(rest)), ""));
    }
    (!h.is_empty()).then_some(h)
}

/// The rows of one protocol: each position that can be withdrawn here with its own button, or one line for all of it.
fn proto_rows(g: &Value, demo: bool) -> String {
    let all = g["positions"].as_array().cloned().unwrap_or_default();
    let ico = app_ico(g);
    let worth = |p: &Value| p["usd"].as_f64().or_else(|| p["valueUsd"].as_f64()).unwrap_or(0.0);
    if !demo && s(g, "slug") == "aero" && let Some(h) = aero_rows(g) {
        return h;
    }
    // Loans, fixed yields and accounts that no token shows (src/outside.rs): a row each, saying what is owed.
    // The ones with a health bar or an end date have their card above, so they are left out here, money and all.
    if !demo && all.iter().any(|p| own_row(p) && has_card(p)) {
        let (cards, rest): (Vec<Value>, Vec<Value>) = all.into_iter().partition(|p| own_row(p) && has_card(p));
        let mut g = g.clone();
        g["usd"] = json!(num(&g["usd"]) - cards.iter().map(|p| num(&p["usd"])).sum::<f64>());
        g["positions"] = json!(rest);
        return proto_rows(&g, demo);
    }
    let told: Vec<&Value> = all.iter().filter(|p| !demo && own_row(p) && worth(p).abs() >= 1.0).collect();
    if !told.is_empty() {
        let name = s(g, "protocol");
        let mut h: String = told.iter().map(|p| if let Some(href) = withdraw_href(name, p) {
            format!(r#"<div class="prow ic has">{ico}<div class="a">{}</div><div class="v">{}</div><div class="b">{} · {}</div><div class="c">{} {}</div><div class="act"><a class="btn go" href="{}">Withdraw</a></div></div>"#, esc(s(p, "name")), money_cell(&json!(worth(p))), esc(name), esc(s(p, "chain")), sig(num(&p["lent"]["amount"])), esc(s(&p["lent"], "symbol")), esc(&href))
        } else { prow(&ico, s(p, "name"), &if s(p, "chain") == name { name.to_string() } else { format!("{name} · {}", s(p, "chain")) }, &money_cell(&json!(worth(p))), &row_status(p)) }).collect();
        let rest: Vec<Value> = all.iter().filter(|p| !own_row(p)).cloned().collect(); // pennies are left out
        if !rest.is_empty() {
            let usd: f64 = rest.iter().map(|p| num(&p["usd"])).sum();
            let mut g = g.clone();
            g["positions"] = json!(rest);
            g["usd"] = json!(usd);
            h.push_str(&proto_rows(&g, demo));
        }
        return h;
    }
    let mine: Vec<(String, &Value)> = all.iter().filter(|p| !demo && worth(p) >= 0.01).filter_map(|p| Some((withdraw_href(s(g, "protocol"), p)?, p))).collect();
    if mine.is_empty() {
        let n = count(&g["positions"]);
        return if num(&g["usd"]) >= 1.0 { prow(&ico, s(g, "protocol"), &kind_word(s(g, "category")), &live(&live_key("g", "", &s(g, "protocol").replace(' ', "")), &money_cell(&g["usd"])), &format!("{n} position{}", if n == 1 { "" } else { "s" })) } else { String::new() };
    }
    let mut h: String = mine
        .iter()
        .map(|(href, p)| {
            let u = &p["underlying"];
            let name = if matches!(s(p, "kind"), "aToken" | "debt") { s(u, "symbol") } else { s(p, "name") };
            let (more, act) = if s(p, "kind") == "debt" { (" borrowed", "Repay") } else { ("", "Withdraw") };
            let held = format!("{} {}{more}", u["amount"].as_f64().map(sig).unwrap_or_else(|| s(u, "amount").to_string()), s(u, "symbol"));
            format!(
                r#"<div class="prow ic has">{ico}<div class="a">{}</div><div class="v">{}</div><div class="b">{} · {}</div><div class="c">{}</div><div class="act"><a class="btn go" href="{}">{act}</a></div></div>"#,
                esc(name), live(&live_key("d", &p["chainId"].to_string(), s(p, "address")), &dollars(worth(p))), esc(s(g, "protocol")), esc(s(p, "chain")), esc(&held), esc(href)
            )
        })
        .collect();
    let rest = num(&g["usd"]) - mine.iter().filter(|(_, p)| s(p, "kind") != "debt").map(|(_, p)| worth(p)).sum::<f64>();
    if rest >= 1.0 {
        h.push_str(&prow(&ico, s(g, "protocol"), "Other positions", &live(&live_key("o", "", &s(g, "protocol").replace(' ', "")), &dollars(rest)), ""));
    }
    h
}

/// Positions that say more by themselves than as a count: a Morpho or Compound market, a Pendle part, a Hyperliquid balance.
fn own_row(p: &Value) -> bool {
    matches!(s(p, "kind"), "fixed" | "yield" | "perps" | "spot" | "staked") || p["market"].is_string() || p["chainId"] == "hyperliquid" || s(p, "kind") == "lent" && (p["collateral"].is_array() || p["collateral"].is_object() || p["lent"].is_object())
}

fn has_card(p: &Value) -> bool {
    p["healthFactor"].is_number() || p["maturity"].is_string()
}

fn row_status(p: &Value) -> String {
    if num(&p["usd"]) < 0.0 {
        return String::new(); // the name says borrowed and the value how much
    }
    let owed = num(&p["borrowedUsd"]);
    if owed >= 0.01 {
        return format!("Owes {}", dollars(owed));
    }
    if let Some(n) = p["open"].as_array().map(Vec::len).filter(|n| *n > 0) {
        return format!("{n} open");
    }
    match (&p["amount"], s(p, "symbol")) {
        (a, sym) if a.is_number() && !sym.is_empty() => format!("{} {sym}", sig(num(a))),
        _ => String::new(),
    }
}

/// The kind of a protocol in plain words.
fn kind_word(c: &str) -> String {
    match c {
        "Dexs" | "Dexes" => "Exchange".into(),
        "CDP" => "Stablecoin".into(),
        _ => c.into(),
    }
}

/// One compact two-line row: name and value on top, venue and status below.
fn prow(ico: &str, name: &str, sub: &str, value: &str, status: &str) -> String {
    format!(r#"<div class="prow ic">{ico}<div class="a">{}</div><div class="v">{}</div><div class="b">{}</div><div class="c">{}</div></div>"#, esc(name), value, esc(sub), status)
}

pub(super) fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

/// What the page can show right now for a wallet, without waiting: the state and the HTML.
fn current_view(app: &App, wallet: &str) -> (&'static str, String) {
    match crate::walletcache::peek(app, "wallet_overview", &args(&[("wallet", json!(wallet))])) {
        // "partial" keeps the page asking until the read that has the change is in.
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => (if crate::walletcache::updating(wallet) { "partial" } else { "ready" }, render_overview(wallet, &o, false)),
        crate::walletcache::Peek::Ready(o) => ("loading", render_partial(wallet, &o)),
        crate::walletcache::Peek::Partial(t) => ("partial", render_partial(wallet, &t)),
        crate::walletcache::Peek::Loading => ("loading", render_partial(wallet, &Value::Null)),
    }
}

/// `/portfolio/{wallet}`: answers at once. A wallet already read comes out complete; otherwise the page shows what is in
/// and fills the rest in by itself.
pub async fn wallet_page(State(app): State<App>, h: HeaderMap, Path(wallet): Path<String>) -> Response {
    let mut pg = Page::new("Portfolio", "portfolio", Some(&wallet));
    pg.noindex = true;
    if wallet == "all" && connected(&h).len() < 2 {
        return redirect("/portfolio");
    }
    if !is_wallet(&wallet) && wallet != "all" {
        return bad(pg.render(&format!(r#"<section class="bar"><h1>Not a wallet address</h1></section>{}<a class="btn" href="/portfolio?change=1">Try again</a>"#, note("Use an EVM address (0x, 42 characters), a Solana address or a Sui address (0x, 66 characters).", true))));
    }
    pg.tools.push("wallet_overview");
    pg.tools.push("wallet_approvals");
    pg.tools.push("gas_prices");
    let look = if wallet == "all" { connected(&h).swap_remove(0).1 } else { wallet.clone() };
    crate::rewards::looked_up(&look);
    crate::walletcache::look_first(&app, &look).await;
    let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
    let js = r#"(function(){
var el=document.getElementById('pf');if(!el)return;var w=el.dataset.w;
function wireHoldings(){
  var q=document.getElementById('pf-hq'),net=document.querySelector('.pf-htool input[name=net]'),dust=document.getElementById('pf-hdust');
  var rows=document.querySelectorAll('.pf-hrow');
  if(!q||!rows.length||q.dataset.wired)return;q.dataset.wired='1';
  function apply(){
    var s=(q.value||'').toLowerCase().trim(),c=(net&&net.value)||'all',hd=dust&&dust.checked;
    var tb=rows[0].closest('.pf-list'),mb=tb.closest('.pf-tray').querySelector('.pf-more'),on=!!(s||c!=='all'||hd);
    tb.classList.toggle('filt',on);if(mb)mb.parentNode.style.display=on?'none':'';
    rows.forEach(function(r){
      var ok=true;
      if(s&&r.dataset.q.indexOf(s)<0)ok=false;
      if(c!=='all'&&r.dataset.c!==c)ok=false;
      if(hd&&Number(r.dataset.usd)<1)ok=false;
      r.style.display=ok?'':'none';
    });
  }
  q.addEventListener('input',apply);
  if(net)net.addEventListener('change',apply);
  if(dust)dust.addEventListener('change',apply);
}
function safe(x){return String(x==null?'':x).replace(/[&<>"']/g,function(c){return '&#'+c.charCodeAt(0)+';'})}
function more(n,shown){return n>shown?'<button type="button" class="pf-more" data-n="'+n+'" aria-expanded="false">Show all '+n+'</button>':''}
el.addEventListener('click',function(e){var b=e.target.closest('.pf-more');if(!b)return;var l=b.closest('.pf-tray').querySelector('.pf-list'),on=l.classList.toggle('open');l.scrollTop=0;b.setAttribute('aria-expanded',on);b.textContent=on?'Show less':'Show all '+b.dataset.n});
/* The button of a network: everything there, or only what is ticked. One signature holds 40. */
function pick(g){var all=[].slice.call(g.querySelectorAll('input')),on=all.filter(function(x){return x.checked}),l=(on.length?on:all).slice(0,40),n=(on.length||all.length),b=g.querySelector('[data-rv]');
 b.textContent=n>40?'Revoke 40 of '+n:on.length?'Revoke '+on.length:all.length>1?'Revoke all':'Revoke';
 b.href='/portfolio/'+encodeURIComponent(w)+'/do?tool=build_revoke&args='+encodeURIComponent(JSON.stringify({chain:g.dataset.c,approvals:l.map(function(x){return x.value})}))}
el.addEventListener('change',function(e){var g=e.target.closest('.apg');if(g)pick(g)});
function hydrateExtras(){
  wireHoldings();
  var ap=document.getElementById('pf-approvals'),apd=document.getElementById('pf-apd');
  if(apd&&!apd.dataset.w){apd.dataset.w=1;apd.addEventListener('toggle',hydrateExtras)}
  if(ap&&apd.open&&!ap.dataset.loaded&&w&&w.indexOf('0x')===0){
    ap.dataset.loaded='1';
    fetch('/api/v1/wallet/approvals?chain=all&wallet='+encodeURIComponent(w))
      .then(function(r){return r.json()}).then(function(d){
        var list=d.approvals||[],by={},h='',gone=(d.notRead||[]).length;
        list.forEach(function(a){(by[a.chainId]=by[a.chainId]||[]).push(a)});
        var usd=function(l){return l.reduce(function(x,a){return x+Number(a.exposedUsd||0)},0)};
        /* One box for each network: a signature, and a Safe, belongs to one network. */
        Object.keys(by).sort(function(x,y){return usd(by[y])-usd(by[x])||by[y].length-by[x].length}).forEach(function(c){
          var l=by[c],slug=String(l[0].chain||'').toLowerCase().split(' ')[0];
          h+='<div class="pf-tray apg" data-c="'+safe(c)+'"><div class="apg-h"><span class="pf-ico"><img src="/logo/chain/'+encodeURIComponent(slug)+'" alt="" onerror="this.remove()"></span><b>'+safe(l[0].chain)+'</b><i>'+l.length+'</i><a class="btn" data-rv href="/portfolio"></a></div><div class="pf-list ap">';
          l.forEach(function(a){
            var tok=safe(a.token),who=safe(a.spenderName),key=a.tokenAddress+':'+a.spenderAddress+(a.permit2Address?':'+a.permit2Address:'');
            var cls=a.risk==='high'?'bad':(a.risk==='medium'?'warn':'ok'),out=Number(a.exposedUsd||0);
            var ico='<span class="pf-ico"><em>'+safe(String(a.token||'?').slice(0,2))+'</em>'+(a.tokenAddress?'<img src="/logo/token/'+encodeURIComponent(String(a.chainId))+'/'+encodeURIComponent(String(a.tokenAddress).toLowerCase())+'" alt="" loading="lazy" onerror="this.remove()">':'')+'</span>';
            h+='<label class="pf-aprow"><input type="checkbox" value="'+safe(key)+'" aria-label="'+tok+' to '+who+'"><div class="pf-apleft">'+ico+'<div><div class="pf-aptit" title="'+tok+' to '+who+'"><b>'+tok+'</b> &rarr; <span>'+who+'</span></div><div class="pf-apsub"><span class="pfbadge '+cls+'">'+safe(a.risk)+' risk</span> <span>'+(a.unlimited?'Unlimited':'Limited')+(a.idleDays?' · Idle '+a.idleDays+'d':'')+'</span></div></div></div>'+(out>=.01?'<span class="mono muted">$'+out.toFixed(2)+'</span>':'')+'</label>';
          });
          var m=more(l.length,4);h+='</div>'+(m?'<div class="pf-trayfoot">'+m+'</div>':'')+'</div>';
        });
        if(!h)h='<div class="pad muted">'+(gone?'Some networks could not be read. Reload to try again.':'Nobody can spend your tokens.')+'</div>';
        else if(gone)h+='<p class="muted apg-n">Some networks could not be read in full. Reload to try again.</p>';
        ap.classList.toggle('many',list.length>0);
        ap.innerHTML=h;ap.querySelectorAll('.apg').forEach(pick);
      }).catch(function(){delete ap.dataset.loaded;ap.innerHTML='<div class="pad muted">Could not read this right now. Close it and try again later.</div>';});
  }
}
hydrateExtras();
/* The three dots beside a token. */
el.addEventListener('click',function(e){var b=e.target.closest('.tdot');if(!b)return;var D=b.dataset,evm=D.c!=='0'&&!/^sol/.test(D.ch),own=(document.cookie.match(/btb_wallet=(0x[0-9a-fA-F]{40})/)||[])[1]||'',mine=own&&(w==='all'||own.toLowerCase()===w.toLowerCase()),coin=!D.a||/^(native|0x0{40}|0xe{40})$/i.test(D.a),rows=[];
 var sui=D.ch==='sui';if(evm&&!sui&&mine)rows.push(['send','Send','','']);if(!sui)rows.push(['swap','Swap','','']);if(sui)rows.push(['copy','Copy coin type','','']);else if(!coin)rows.push(['scan','Check this token','',''],['copy','Copy token address','','']);
 window.__menu(b,D.s,rows,'',function(v){if(v==='copy'){navigator.clipboard.writeText(D.a).then(function(){window.toast('Copied','ok')},function(){window.toast('Could not copy','err')});return}
  var tok=encodeURIComponent(coin?(v==='send'?'native':D.s):D.a),u=v==='send'?'/send?chain='+D.c+'&token='+tok:v==='swap'?'/swap?chain='+encodeURIComponent(D.ch)+'&from='+tok:'/scan?chain='+encodeURIComponent(D.ch)+'&token='+tok;
  if(v==='swap')window.__go(u);else window.__drOpen(new URL(u,location.href))})});
window.__pfPoll=poll;var asked=0;window.btbNames(el);
/* A new coin or position (or one gone) needs the whole page again, but never while the person is typing or filtering. */
function busy(){var a=document.activeElement,q=document.getElementById('pf-hq');return (a&&el.contains(a)&&/INPUT|SELECT|TEXTAREA/.test(a.tagName))||(q&&q.value)||String(getSelection())}
function newest(d){if(el.dataset.state!=='ready')return;var row=/^[tpd].*v$/,l=d.l||{},have={},other=d.state!=='ready';el.querySelectorAll('[data-l]').forEach(function(x){have[x.dataset.l]=1;if(row.test(x.dataset.l)&&!(x.dataset.l in l))other=true});for(var k in l)if(row.test(k)&&!have[k])other=true;
 if(other){if(!busy()&&Date.now()-asked>60000){asked=Date.now();poll()}return}
 window.btbPut(el,d)}
window.btbLive(el,function(){return '/portfolio/'+w+'/data?live=1'},newest);
if(el.dataset.state==='ready')return;
/* What is on the page stays until the whole new read is in: never placeholders over real numbers, never under the person's hands. */
function poll(){if(!el.isConnected)return;fetch('/portfolio/'+w+'/data',{cache:'no-store'}).then(function(r){if(!r.ok)throw 0;var st=r.headers.get('x-pf');return r.text().then(function(h){
 var full=!el.querySelector('.pfload'),open=el.querySelector('details[open]');
 if(full&&(st!=='ready'||busy()||open)){if(st!=='ready')window.__pfMark(el);setTimeout(poll,3000);return}
 el.innerHTML=h;el.dataset.state=st;if(st==='ready')window.__pfKeep(el,h);hydrateExtras();window.btbNames(el);if(st!=='ready')setTimeout(poll,3000)})}).catch(function(){setTimeout(poll,5000)})}
setTimeout(poll,300);
})();"#;
    static J: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    pg.extra_js = Some(J.get_or_init(|| format!("{}{js}", super::auto_page::NAMES_JS)));
    ok(pg.render(&format!(r#"{}<div id="safewait"></div><div id="pf" data-w="{}" data-state="{state}">{inner}</div>{KEPT}"#, wallet_switcher(&h, &wallet), esc(&wallet))), "no-store")
}

/// With more than one wallet connected: tabs for All (together) and for each.
fn wallet_switcher(h: &HeaderMap, current: &str) -> String {
    let mine = connected(h);
    if mine.len() < 2 {
        return String::new();
    }
    let short = |w: &str| format!("{}...{}", &w[..6.min(w.len())], &w[w.len().saturating_sub(4)..]);
    let tab = |label: &str, href: &str, sub: &str, on: bool| format!(r#"<a class="wtab{}" href="{href}"><b>{label}</b><span>{}</span></a>"#, if on { " on" } else { "" }, esc(sub));
    format!(
        r#"<style>.wsw{{display:flex;gap:8px;margin:12px 0 4px;flex-wrap:wrap}}.wtab{{display:flex;align-items:baseline;gap:8px;padding:8px 16px;border:1px solid var(--line2);border-radius:999px;color:var(--soft)}}.wtab b{{font-weight:600}}.wtab span{{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);color:var(--mute)}}.wtab.on{{background:var(--card2);color:var(--text)}}</style><div class="wsw">{}{}</div>"#,
        tab("All", "/portfolio/all", &format!("{} wallets", mine.len()), current == "all"),
        mine.iter().map(|(n, w)| tab(n, &format!("/portfolio/{w}"), &short(w), current.eq_ignore_ascii_case(w))).collect::<String>()
    )
}

/// Both wallets as one: the totals added together and the positions, protocols and tokens of both in one list, best first.
fn merge_overviews(evm: &Value, sol: &Value) -> Value {
    let mut m = evm.clone();
    m["netWorthUsd"] = json!(num(&evm["netWorthUsd"]) + num(&sol["netWorthUsd"]));
    for k in ["protocolsUsd", "liquidityPoolsUsd", "walletUsd", "uncollectedFeesUsd", "stakingRewardsUsd", "debtUsd"] {
        m["breakdown"][k] = json!(num(&evm["breakdown"][k]) + num(&sol["breakdown"][k]));
    }
    for k in ["liquidityPools", "protocols", "walletTokens"] {
        let mut v: Vec<Value> = evm["holdings"][k].as_array().cloned().unwrap_or_default();
        v.extend(sol["holdings"][k].as_array().cloned().unwrap_or_default());
        v.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
        m["holdings"][k] = json!(v);
    }
    // What either read missed is said for both.
    m["notRead"] = json!([evm, sol].iter().flat_map(|o| o["notRead"].as_array().cloned().unwrap_or_default()).collect::<Vec<_>>());
    crate::overview::split(&mut m);
    m
}

/// Asks for a read of the wallet this browser connected, if there is none yet.
pub(super) async fn look_first(app: &App, h: &HeaderMap) {
    for (_, w) in connected(h) {
        crate::walletcache::look_first(app, &w).await;
    }
}

/// The overview of whatever this browser connected, two wallets as one, and how far the read is: "none" without a wallet.
pub(super) fn connected_overview(app: &App, h: &HeaderMap) -> (&'static str, Option<Value>) {
    let wallets: Vec<String> = connected(h).into_iter().map(|w| w.1).collect();
    if wallets.is_empty() {
        return ("none", None);
    }
    let read: Vec<Option<Value>> = wallets.iter().map(|w| match crate::walletcache::peek(app, "wallet_overview", &args(&[("wallet", json!(w))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => Some(o),
        _ => None,
    }).collect();
    let state = if wallets.iter().any(|w| crate::walletcache::updating(w)) { "partial" } else { "ready" };
    match read.into_iter().collect::<Option<Vec<Value>>>() {
        Some(all) => (state, all.into_iter().reduce(|a, b| merge_overviews(&a, &b))),
        None => ("loading", None),
    }
}

/// The "All" tab: all wallets read from the wallet cache; a skeleton until all are in.
fn combined_view(app: &App, h: &HeaderMap) -> (&'static str, String) {
    let mine = connected(h);
    let Some((_, main)) = mine.first() else { return ("loading", render_partial("all", &Value::Null)) };
    let ready = |w: &str| match crate::walletcache::peek(app, "wallet_overview", &args(&[("wallet", json!(w))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => Some(o),
        _ => None,
    };
    match mine.iter().map(|(_, w)| ready(w)).collect::<Option<Vec<Value>>>().and_then(|l| l.into_iter().reduce(|a, b| merge_overviews(&a, &b))) {
        // The links on "Could earn more" are for the main wallet; the others add only their totals and holdings.
        Some(all) => (if crate::walletcache::updating(main) { "partial" } else { "ready" }, render_overview(main, &all, false)),
        None => ("loading", render_partial("all", &Value::Null)),
    }
}

/// `/portfolio/{wallet}/data`: the same body as an HTML fragment, for the page to poll while it is still filling in. With
/// `live=1` only the parts that change with prices (`live_parts`), and the chain is not asked about the wallet.
pub async fn wallet_data(State(app): State<App>, h: HeaderMap, Path(wallet): Path<String>, Query(qm): Q) -> Response {
    if !is_wallet(&wallet) && wallet != "all" {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !q(&qm, "live").is_empty() {
        let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
        let mut parts = live_parts(&inner);
        parts["state"] = json!(state);
        return (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], parts.to_string()).into_response();
    }
    let look = if wallet == "all" { connected(&h).into_iter().next().map(|w| w.1).unwrap_or_default() } else { wallet.clone() };
    crate::walletcache::look_first(&app, &look).await;
    let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"), ("x-pf", state)], inner).into_response()
}

/// The last complete view stays in this browser (not on our server), so a wallet seen before opens with its numbers at
/// once while the new read runs. Kept for a week, for the last wallets only, and dropped on disconnect.
const KEPT: &str = r#"<script>(function(){var el=document.getElementById('pf');if(!el)return;
function key(){var w=el.dataset.w;if(w==='all')w+=(document.cookie.match(/btb_(wallet|sol)=[^;]+/g)||[]).sort().join();return 'btb-pf:'+w}
function all(){return Object.keys(localStorage).filter(function(k){return k.indexOf('btb-pf:')===0})}
window.__pfKeep=function(e,h){var k=key();try{all().filter(function(x){return x!==k}).slice(2).forEach(function(x){localStorage.removeItem(x)});localStorage.setItem(k,JSON.stringify({at:Date.now(),h:h}))}catch(_){try{all().forEach(function(x){localStorage.removeItem(x)})}catch(_){}}};
window.__pfMark=function(e){if(!e.querySelector('.pfupd'))e.insertAdjacentHTML('afterbegin','<div class="pfupd" role="status"><i></i>Updating</div>')};
if(el.dataset.state==='ready'){window.__pfKeep(el,el.innerHTML);return}
if(el.querySelector('.pfload'))try{var s=JSON.parse(localStorage.getItem(key())||'null');if(s&&Date.now()-s.at<6048e5)el.innerHTML=s.h;else return}catch(_){return}
window.__pfMark(el)})();</script>"#;

/// Shown while the full read is running: the balances if they are in, placeholders for the rest.
fn render_partial(_wallet: &str, t: &Value) -> String {
    let mut body = String::from(STYLE);
    let mut toks = t["tokens"].as_array().cloned().unwrap_or_default();
    toks.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
    // The same frame as the finished page, so nothing jumps when the rest comes in.
    let held: f64 = toks.iter().map(|x| num(&x["usd"])).sum();
    let bone = |w: u32, h: u32| format!(r#"<div class="skel" style="width:{w}px;height:{h}px"></div>"#);
    let first = if toks.is_empty() { bone(92, 24) } else { dollars(held) };
    let cells: String = [("Tokens", first), ("Pools", bone(72, 24)), ("Apps", bone(72, 24))].iter().map(|(k, v)| format!(r#"<div class="pf-mcell"><div class="mk">{k}</div><div class="mv">{v}</div></div>"#)).collect();
    body.push_str(&format!(r#"<h1 class="sr pf-h1">Portfolio</h1><div class="pf-top"><div class="pf-sum"><div class="mk">Net worth</div><div class="pf-big">{}</div><div class="pfload"><i></i>Reading positions on every chain</div></div><div class="pf-mgrid">{cells}</div></div>"#, bone(210, 44)));
    body.push_str(&if toks.is_empty() {
        format!(r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Tokens</h2></div><div class="pf-in">{}</div></div>"#, r#"<div class="pf-bone"><div class="skel"></div><div class="skel"></div><div class="skel"></div></div>"#.repeat(5))
    } else {
        tokens_card(&toks, false, false)
    });
    body
}

/// The bell: what needs attention for the wallet this browser connected. The count is the number of warnings; -1 while the wallet is still being read.
pub async fn notifications(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    // `x-ready`: every connected wallet has been read, so the portfolio page would open complete.
    let ready = matches!(connected_overview(&app, &h), ("ready", Some(_)));
    let respond = |count: i64, html: String, worth: Option<f64>| {
        let mut hm = HeaderMap::new();
        hm.insert("x-ready", HeaderValue::from_static(if ready { "1" } else { "0" }));
        if let Some(Ok(v)) = worth.map(|w| HeaderValue::from_str(&dollars(w))) {
            hm.insert("x-networth", v);
        }
        hm.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        hm.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Ok(v) = HeaderValue::from_str(&count.to_string()) {
            hm.insert("x-count", v);
        }
        (StatusCode::OK, hm, html).into_response()
    };
    if q(&qm, "demo") == "1" {
        let (n, html) = notifications_html(&sample_overview(), true);
        return respond(n as i64, html, Some(num(&sample_overview()["netWorthUsd"])));
    }
    let mut mine = connected(&h).into_iter().map(|w| w.1);
    let Some(wallet) = mine.next() else { return respond(0, r#"<div class="empty">Connect a wallet to get alerts about your positions.</div>"#.into(), None) };
    // The other connected wallets add their worth to the total of the main one.
    let others: f64 = mine.filter_map(|w| match crate::walletcache::peek(&app, "wallet_overview", &args(&[("wallet", json!(w))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => Some(num(&o["netWorthUsd"])),
        _ => None,
    }).sum();
    match crate::walletcache::peek(&app, "wallet_overview", &args(&[("wallet", json!(wallet))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => {
            let (n, html) = notifications_html(&o, false);
            respond(n as i64, html, Some(num(&o["netWorthUsd"]) + others))
        }
        _ => respond(-1, r#"<div class="empty">Reading your wallet...</div>"#.into(), None),
    }
}

/// The notification list for an overview: styled like the clean Swiss-grid notification popover.
fn notifications_html(o: &Value, demo: bool) -> (usize, String) {
    let warns = o["warnings"].as_array().cloned().unwrap_or_default();
    let mut html = String::from(r#"<div class="nf-head"><b>Notifications</b><button type="button" data-nf-read="1">Mark all as read</button></div>"#);
    if warns.is_empty() {
        let gaps = o["notRead"].as_array().is_some_and(|a| !a.is_empty());
        html.push_str(if gaps { r#"<div class="empty">Part of your wallet could not be read. It is tried again in a few minutes.</div>"# } else { r#"<div class="empty">Nothing needs attention</div>"# });
    } else {
        html.push_str(r#"<div style="display:none">Needs attention</div>"#);
        for w in &warns {
            let sev = match s(w, "severity") { "danger" => "bad", "warning" => "warn", _ => "warn" };
            let ico = if sev == "bad" {
                r#"<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>"#
            } else {
                r#"<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 17 12 22 22 17"/><polyline points="2 12 12 17 22 12"/></svg>"#
            };
            let (title, sub, href) = match s(w, "type") {
                "lp_out_of_range" => (
                    format!("<b>{}</b> is out of range", esc(s(w, "pair"))),
                    format!("{} on {} · {} not earning fees", esc(&shown_dex(s(w, "dex"))), esc(s(w, "chain")), dollars(num(&w["valueUsd"]))),
                    if demo { "/portfolio".to_string() } else if w["autoManaged"] == true { "/portfolio/auto".to_string() } else { w["manageLink"].as_str().unwrap_or("/portfolio").to_string() },
                ),
                "aave_health" => (
                    format!("<b>{} on {}</b> health factor {:.2}", esc(w["protocol"].as_str().unwrap_or("Aave")), esc(s(w, "chain")), num(&w["healthFactor"])),
                    format!("Below 1 the loan can be liquidated. {} borrowed.", dollars(num(&w["borrowedUsd"]))),
                    "/portfolio".to_string(),
                ),
                _ => (format!("<b>{}</b>", esc(s(w, "message"))), String::new(), "/portfolio".to_string()),
            };
            html.push_str(&format!(
                r#"<a class="nf-item" href="{}"><span class="nf-ico {sev}">{ico}</span><div class="nf-body">{title}<p>{sub}</p></div><span class="nf-meta"><span>Now</span><i class="nf-dot"></i></span></a>"#,
                esc(&href)
            ));
        }
    }
    let earn = count(&o["opportunities"]);
    if earn > 0 {
        html.push_str(&format!(
            r#"<a class="nf-item" href="/portfolio#earnmore"><span class="nf-ico ok"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 5v14M5 12l7 7 7-7"/></svg></span><div class="nf-body"><b>{earn} way{} to earn more</b><p>Idle stablecoins or higher yield vaults available.</p></div><span class="nf-meta"><i class="nf-dot"></i></span></a>"#,
            if earn == 1 { "" } else { "s" }
        ));
    }
    html.push_str(r#"<a class="nf-foot" href="/portfolio">View portfolio</a>"#);
    (warns.len(), html)
}

/// `/portfolio/demo`: a made-up wallet, so the page can be seen without connecting anything.
pub async fn demo() -> Response {
    let mut pg = Page::new("Portfolio sample", "portfolio", None);
    pg.canonical = Some("/portfolio/demo");
    pg.tools.push("wallet_overview");
    ok(pg.render(&format!(r#"<div id="pf">{}</div>"#, render_overview("0x8a5a0000000000000000000000000000b723", &sample_overview(), true))), "public, max-age=300")
}

pub(super) const STYLE: &str = r#"<style>
#pf{position:relative}.pfupd{position:absolute;z-index:2;top:14px;right:16px;display:flex;align-items:center;gap:7px;color:var(--mute);font-size:var(--t-foot)}.pfupd i{width:7px;height:7px;border-radius:50%;background:var(--blue);animation:pfu 1s ease-in-out infinite}@keyframes pfu{0%,100%{opacity:.35}50%{opacity:1}}


/* Every button on this page looks the same: quiet, dark words. */
:is(.pf-tray,.opp) .btn:is(.orange,.go){background:var(--fill);color:var(--text);border:0}
.pf-tray{background:var(--card);border:1px solid var(--line);border-radius:var(--r);margin:14px 0}
.pf-trayhead{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:52px;padding:8px 16px;box-sizing:border-box}
.pf-trayhead h2{margin:0;font-size:var(--t-head);font-weight:600;display:flex;flex-wrap:wrap;align-items:center;gap:0 8px}
.pf-trayhead .sub{font-size:var(--t-sub);color:var(--mute);font-weight:400}
.pf-trayfoot{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:44px;padding:4px 16px;box-sizing:border-box;border-top:1px solid var(--line);margin-top:-1px;position:relative;font-size:var(--t-foot);color:var(--mute)}.pf-trayfoot:has(>.pf-more:only-child){justify-content:center}.pf-trayhead a{white-space:nowrap}.pf-do{display:flex;align-items:center;gap:8px;flex:none}.pf-do .btn{height:32px;min-height:0;padding:0 12px;font-size:var(--t-foot)}.pf-do a{margin-left:8px}@media (max-width:640px){.pf-trayhead:has(.pf-do .btn+.btn){flex-wrap:wrap}.pf-do:has(.btn+.btn){flex:1 1 100%;padding-bottom:4px}}
.pf-in{border-top:1px solid var(--line)}
.pf-big{font-family:var(--font);font-size:var(--t-hero);font-weight:600;letter-spacing:var(--tight);line-height:1.05;font-variant-numeric:tabular-nums}
.pf-big .cents{color:inherit;font-weight:600;letter-spacing:var(--tight)}
.pf-delta{display:inline-flex;align-items:center;gap:6px;padding:4px 10px;border-radius:var(--r-in);font-size:var(--t-sub);font-weight:600;font-variant-numeric:tabular-nums}
.pf-delta.up{background:var(--green-soft);color:var(--green)}.pf-delta.dn{background:var(--red-soft);color:var(--red)}.pf-delta.flat{background:var(--card2);color:var(--mute)}
main .pf-tray.pf-nw.pf-nw,.pf-tray>.pf-nw{padding:20px 16px}.pf-day{display:flex;align-items:center;gap:6px 10px;flex-wrap:wrap;margin-top:10px;font-size:var(--t-sub);font-variant-numeric:tabular-nums}.pf-mgrid{display:grid;grid-template-columns:repeat(auto-fit,minmax(104px,170px));gap:14px 12px;margin-top:22px}.pf-age{margin:20px 0;text-align:center;font-size:var(--t-foot)}
main table.lean.pf-htbl .dots{width:44px;padding:0 4px 0 0!important;text-align:right}.tdot{width:40px;height:40px;min-height:40px;padding:0;border:0;border-radius:50%;background:none;color:var(--mute);display:inline-grid;place-items:center;cursor:pointer}.tdot:hover,.tdot[aria-expanded=true]{background:var(--fill);color:var(--text)}.tdot svg{width:20px;height:20px}main table.lean.pf-htbl :is(th,td):first-child{padding-left:16px}main table.lean.pf-htbl :is(th,td):last-child{padding-right:16px}main table.lean.pf-htbl tr:last-child td{border-bottom:0}main table.lean.pf-htbl .pf-ico img{margin:0;vertical-align:0}main table.lean.pf-htbl .pf-ico>img:not(.pf-chb){width:100%;height:100%}main table.lean.pf-htbl .pf-ico .pf-chb{width:14px;height:14px}
.pf-mcell .mk{font-size:var(--t-foot);color:var(--mute);white-space:nowrap}
.pf-mcell .mv{font-family:var(--font);font-size:var(--t-title3);font-weight:600;margin-top:3px;font-variant-numeric:tabular-nums;color:var(--text)}
.pf-htool{padding:10px 16px;border-bottom:1px solid var(--line)}
.pf-ico{position:relative;width:30px;height:30px;border-radius:50%;background:var(--card2);border:1px solid var(--line2);display:inline-grid;place-items:center;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-cap);font-weight:600;color:var(--text);flex:none}
.pf-ico em{font-style:normal}
.pf-ico>img:not(.pf-chb){position:absolute;inset:0;width:100%;height:100%;border-radius:50%;object-fit:cover}
.pf-ico .pf-chb{position:absolute;right:-3px;bottom:-3px;width:14px;height:14px;border-radius:50%;border:1.5px solid var(--card);background:var(--card);object-fit:cover}
.pf-ico.sm{width:24px;height:24px;font-size:var(--t-cap2)}.pf-ico.sm .pf-chb{width:12px;height:12px}
.pf-posrow{display:grid;grid-template-columns:minmax(150px,.9fr) minmax(180px,1.5fr) auto;gap:14px;align-items:center;padding:14px 16px;border-bottom:1px solid var(--line)}
.pf-posrow:last-child{border-bottom:0}
.pf-apy{display:inline-block;padding:2px 8px;border-radius:var(--r-xs);background:var(--green-soft);color:var(--green);font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);font-weight:600;margin-top:4px}
.pf-aprow{box-sizing:border-box;min-height:72px;display:flex;align-items:center;justify-content:space-between;gap:12px;padding:8px 16px;border-bottom:1px solid var(--line)}
.pf-aprow:last-child{border-bottom:0}
.pf-apleft{display:flex;align-items:center;gap:10px;min-width:0}.pf-apleft>div{min-width:0}
.pf-aptit{font-size:var(--t-sub)}.pf-apsub{font-size:var(--t-foot);color:var(--mute);margin-top:3px;display:flex;align-items:center;gap:6px;flex-wrap:wrap}
label.pf-aprow{cursor:pointer}.pf-aprow>input{flex:none;width:22px;height:22px;margin:0;accent-color:var(--blue)}.pf-aprow>.pf-apleft{flex:1}.pf-aprow>.mono{flex:none}
.apg-h{display:flex;align-items:center;gap:10px;min-height:44px;margin-bottom:6px;padding:0 4px}.apg-h b{font-size:var(--t-head);font-weight:600}.apg-h i{font-style:normal;color:var(--mute)}.apg-h .btn{margin-left:auto}.apg-n{margin:12px 4px 0;font-size:var(--t-foot)}
#pf #pf-approvals.many{background:none;border-radius:0;overflow:visible}#pf #pf-approvals .apg:first-child{margin-top:0}#pf .apg .pf-list{border-radius:var(--r);background:var(--card);overflow:hidden}#pf #pf-approvals .apg .pf-trayfoot{border-top:0}
.pf-tray .rng.full span+span{display:none}.lp>span:has(>.rng){grid-column:1/-1;min-width:0}.lp>span>.rng{max-width:none}
/* The rest of a long list opens with "Show all". */
.pf-list.op:not(.open)>:nth-child(n+5),.pf-list.tks:not(.open):not(.filt)>:nth-child(n+9),.pf-list.po:not(.open)>:nth-child(n+6),.pf-list.ap:not(.open)>:nth-child(n+5){display:none}
.pf-tray .opp{margin:0!important;border:0;border-bottom:1px solid var(--line);border-radius:0;background:none;padding:10px 16px}.pf-tray .opp:last-child{border-bottom:0}.pf-tray .opp>div:last-child{display:flex;align-items:center;gap:16px}.pf-tray .opp .gain{margin:0;white-space:nowrap}.pf-tray .opp .btn{width:auto;flex:1 0 auto}
/* Titles stand on the page, their rows in one rounded card; lines are thin and start at the words. */
#pf{--line:var(--sep)}#pf .pf-tray.pf-tray{margin:14px 0 0;padding:0;border:0;border-radius:0;background:none;overflow:visible}#pf .pf-in,#pf #pf-approvals,#pf .pf-tray>.pf-nw{border:0;border-radius:var(--r);background:var(--card);overflow:hidden}#pf .pf-trayhead{min-height:36px;margin-bottom:4px;padding:0 4px}#pf .pf-trayhead h2{font-size:var(--t-title3);letter-spacing:-.01em}#pf .pf-trayhead a.btn{height:auto;min-height:0;padding:6px 0;background:none;color:var(--blue);font-size:var(--t-body);font-weight:400}#pf .pf-trayfoot{margin:0;border:0;background:none}#pf #pf-approvals .pf-trayfoot{border-top:.5px solid var(--sep)}
#pf .pf-big{font-size:clamp(42px,6vw,56px);font-weight:400;line-height:1.1}#pf .pf-big .cents{font-weight:400;color:var(--mute)}#pf .pf-day{justify-content:center;gap:4px 8px;margin-top:6px;font-size:var(--t-body)}#pf .pf-delta{padding:0;background:none!important;font-size:inherit;font-style:normal;font-weight:400}
/* The sum and its parts: one card on a computer (sum at the left), the sum on the page and the parts in a card on a phone. */
#pf .pf-top{padding-top:clamp(6px,2vh,18px)}#pf .pf-sum{text-align:center}#pf .pf-sum .mk{font-size:var(--t-sub);color:var(--mute)}#pf .pf-sum .skel{margin:2px auto}#pf .pfload{justify-content:center}
@media (min-width:901px){#pf .pf-top{display:grid;grid-template-columns:minmax(270px,3fr) 7fr;align-items:center;margin-top:14px;padding:22px 0;border-radius:var(--r);background:var(--card)}#pf .pf-sum{padding:0 24px;text-align:left}#pf .pf-sum .skel{margin:2px 0}#pf :is(.pf-day,.pfload){justify-content:flex-start}#pf .pf-big{font-size:var(--t-large)}#pf .pf-top .pf-mgrid{margin:0;padding:0;border-radius:0;background:none}#pf .pf-top .pf-mcell{padding:2px 20px;border-left:.5px solid var(--sep)}}
.pf-mcell .shr{margin-top:9px}.shr{height:4px;border-radius:2px;background:var(--fill);overflow:hidden}.shr i{display:block;height:100%;border-radius:2px;background:var(--mute)}
/* Wide: apps and networks at the left, tokens beside them, both halves equal. Narrow: one column, tokens right after the apps. */
#pf .pf-cols{display:flex;flex-direction:column}#pf .pf-cols>div{display:contents}#pf .pf-cols .pf-side{order:2}#pf .pf-cols .pf-toks{order:1}
@media (min-width:1240px){#pf .pf-cols{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 16px;align-items:start}#pf .pf-cols>div{display:block;min-width:0}
#pf .pf-cols table.lean.pf-htbl :is(th,td):nth-child(4){display:none}#pf .pf-cols .pf-htbl .us{display:block}
#pf .pf-cols .pf-toks .pf-trayhead{flex-wrap:wrap}#pf .pf-cols .pf-toks .pf-htool{order:3;flex:1 1 100%;margin:0}#pf .pf-cols .pf-toks .pf-htool .tb-q{flex:1 1 0}#pf .pf-cols .pf-toks:not(:has(.tks.open,.tks.filt)) .pf-htool{display:none}
#pf .prow .v,#pf .lp .v{font-size:var(--t-body)}#pf .pf-list.po:has(.act) .prow.ic{grid-template-columns:minmax(0,1fr) auto 92px}#pf .prow.has>.act .btn{width:100%;height:32px;min-height:32px;padding:0;font-size:var(--t-foot);box-sizing:border-box}
#pf .prow>.a{grid-area:1/1}#pf .prow>.v{grid-area:1/2}#pf .prow>.b{grid-area:2/1;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}#pf .prow>.c{grid-area:2/2}
#pf .op{display:grid;grid-template-columns:repeat(2,minmax(0,1fr))}#pf .op .opr:nth-child(2){border-top:0}#pf .op .opr:nth-child(even){border-left:.5px solid var(--sep)}}
@media (min-width:1240px) and (max-width:1399px){#pf .pf-cols table.lean.pf-htbl :is(th,td):nth-child(3){display:none}}
.pf-net{display:grid;grid-template-columns:30px minmax(0,1fr);gap:12px;align-items:center;min-height:56px;padding:8px 16px;box-sizing:border-box}.pf-net+.pf-net{border-top:.5px solid var(--sep)}.pf-net .r{display:flex;justify-content:space-between;gap:12px;margin-bottom:7px;font-size:var(--t-sub);font-variant-numeric:tabular-nums}.pf-net .r b{font-weight:400}.pf-list.nets:not(.open)>:nth-child(n+6){display:none}
.pico{display:inline-flex;align-items:center}.pico.two .pf-ico+.pf-ico{margin-left:-8px}.pico.two .pf-ico{border-color:var(--card)}:is(.lp,.prow).ic{position:relative;padding-left:62px!important}.lp.ic{padding-left:74px!important}:is(.lp,.prow).ic>.pico{position:absolute;left:16px;top:16px}.prow.ic>.pico{top:0;bottom:0}.prow.ic{align-content:center}
.skel{background:var(--card2);border-radius:var(--r-xs);animation:pfp 1.2s ease-in-out infinite}@keyframes pfp{0%,100%{opacity:.35}50%{opacity:.75}}.pfload{display:flex;align-items:center;gap:8px;margin-top:8px;color:var(--mute);font-size:var(--t-sub)}.pfload i{width:8px;height:8px;border-radius:50%;background:var(--blue);animation:pfp 1s ease-in-out infinite}.pf-bone{display:flex;align-items:center;gap:12px;height:64px;padding:0 16px}.pf-bone+.pf-bone{border-top:.5px solid var(--sep)}.pf-bone .skel{width:90px;height:16px}.pf-bone .skel:first-child{width:30px;height:30px;border-radius:50%}.pf-bone .skel:last-child{margin-left:auto}
#pf .pf-mgrid{display:grid;grid-template-columns:none;grid-auto-flow:column;grid-auto-columns:minmax(0,1fr);gap:0;margin-top:14px;padding:12px 0;border-radius:var(--r);background:var(--card)}#pf .pf-mcell{padding:0 16px}#pf .pf-mcell+.pf-mcell{border-left:.5px solid var(--sep)}
#pf .pf-htool{display:flex;flex-wrap:nowrap;gap:8px;margin:0;padding:0;border:0}#pf .pf-htool .tb-l{flex:1;flex-wrap:nowrap;min-width:0}#pf .pf-htool .tb-q{flex:1 1 0;min-width:0}#pf .pf-htool .tb-l>:not(.tb-q){flex:none}#pf .pf-trayhead h2 .sub{font-weight:400;font-size:inherit;color:var(--mute)}#pf .pf-trayhead>.btn{flex:none}
@media (max-width:700px){#pf .pf-trayhead:has(.pf-htool){flex-wrap:wrap}#pf .pf-htool{order:3;flex:1 1 100%;margin-bottom:6px}}@media (min-width:701px){#pf .pf-htool{margin-left:auto}#pf .pf-htool .tb-q{flex:0 0 200px}#pf .pf-trayhead:has(.pf-htool){margin-bottom:8px}}
@media (max-width:640px){/* Phone. An app is one short row: name and place, value, small button. */
#pf :is(.lp,.prow) .v{font-size:var(--t-body)}#pf .pf-list.po:has(.act) .prow.ic{grid-template-columns:minmax(0,1fr) auto 88px;column-gap:12px}#pf .prow.has>.c{display:none}#pf .prow.has>.a{grid-area:1/1}#pf .prow.has>.b{grid-area:2/1}#pf .prow.has>.v{grid-area:1/2/3/3;align-self:center}#pf .prow.has>.act{grid-area:1/3/3/4}#pf .prow.has .b{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}#pf .prow.has>.act .btn{width:100%;height:36px;min-height:36px;padding:0;box-sizing:border-box;font-size:var(--t-foot)}#pf .prow.ic:not(.has)>.c{grid-column:2}#pf .prow.ic:not(.has)>.a{grid-area:1/1}#pf .prow.ic:not(.has)>.b{grid-area:2/1}#pf .prow.ic:not(.has)>.v{grid-area:1/2}
/* A pool: only the names stand beside the coins, the range and the rest use the whole width. */
#pf .lp.ic{padding:14px 16px!important}#pf .lp.ic>:is(.a,.b){padding-left:56px}#pf .lp.ic>.pico{top:19px}#pf .lp .pid{display:none}#pf .lp .c{white-space:nowrap}#pf .lp .rng{margin-top:10px}#pf .lp .rng.full{margin-top:4px}#pf .lp .rng.full .lbl{margin:0}#pf .lp .tk{margin-top:4px}#pf .lp.has>.act{margin-top:8px}#pf .lp.has>.act .btn{height:40px;min-height:40px}
#pf .rng .lbl{flex-wrap:nowrap}#pf .rng .lbl b{font-size:var(--t-foot)}}
/* The sample has no buttons, so it keeps no place for them. */
@media (min-width:1180px){#pf .nod .lp.lp{grid-template-columns:minmax(0,1fr) minmax(0,1.35fr) minmax(0,1.2fr) 112px}}#pf .nod .pf-htbl .dots{display:none}#pf .nod .pf-htbl :is(th,td):nth-last-child(2){padding-right:16px}
.opr{display:flex;align-items:center;gap:14px;min-height:68px;padding:10px 18px;box-sizing:border-box;color:var(--text)}.opr+.opr{border-top:.5px solid var(--sep)}.opr>span{flex:1;min-width:0}.opr b{display:block;font-size:var(--t-body);font-weight:600}.opr small{display:block;margin-top:1px;color:var(--mute);font-size:var(--t-foot);line-height:1.4}.opr .r{flex:none;text-align:right}.opr .r b{color:var(--green);font-variant-numeric:tabular-nums}.opr::after{content:"";flex:none;width:8px;height:8px;border:solid var(--mute);border-width:2px 2px 0 0;transform:rotate(45deg);opacity:.7}div.opr::after{display:none}@media (hover:hover){a.opr:hover{background:var(--fill)}}
@media (max-width:640px){#pf .pf-mgrid{grid-auto-flow:row;grid-template-columns:repeat(2,minmax(0,1fr));margin-top:12px;padding:0}#pf .pf-mcell{padding:9px 16px}#pf .pf-mcell+.pf-mcell{border-left:0}#pf .pf-mcell:nth-child(even){border-left:.5px solid var(--sep)}#pf .pf-mcell:nth-child(n+3){border-top:.5px solid var(--sep)}#pf .pf-mcell .mv{margin:1px 0 0}#pf .pf-htool .tbp{padding:0 13px}}
button.pf-more{height:44px;min-height:44px;padding:0 12px;background:none;border:0;color:var(--blue);font-size:var(--t-body);font-weight:400}
@media (min-width:1101px){.pf-aptit,.pf-apsub{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.pf-apsub{flex-wrap:nowrap}
}
/* A position is one row on a computer, on the same three lines in every column: name, range, tokens, value, button. Nothing breaks onto a
   line of its own; what has no room (the unit, the fees of each token) is left out here and stands in the Manage panel. */
@media (min-width:1180px){.pf-tray .lp,.pf-tray .lp.has{grid-template-columns:minmax(0,1fr) minmax(0,1.35fr) minmax(0,1.2fr) 112px 84px;grid-template-rows:22px 20px;grid-auto-rows:20px;gap:2px 20px;align-items:center;padding:14px 16px}
.pf-tray .lp>:is(.a,.b,.c,.v){white-space:nowrap;overflow:hidden;text-overflow:ellipsis;min-width:0}
.pf-tray .lp>.a{grid-area:1/1}.pf-tray .lp>.b{grid-area:2/1}.pf-tray .lp>.v{grid-area:1/4}.pf-tray .lp>.c{grid-area:2/4}.pf-tray .lp>.act{grid-area:1/5/4/6;align-self:center;display:grid;gap:4px}.pf-tray .lp>.act .btn{height:30px;min-height:30px;padding:0 12px;font-size:var(--t-foot)}
.pf-tray .lp>.rng:not(.full),.pf-tray .lp>span:has(>.rng:not(.full)){grid-area:1/2/4/3;align-self:start}.pf-tray .lp>.rng.full,.pf-tray .lp>span:has(>.rng.full){grid-area:1/2}
.pf-tray .lp .rng{margin:0;max-width:none}.pf-tray .rng .track{margin:7px 0}.pf-tray .rng .lbl{margin:2px 0 0;line-height:20px;flex-wrap:nowrap}.pf-tray .rng.full .lbl{margin:0}.pf-tray .rng .lbl b{display:inline;margin-left:5px;font-size:inherit}.pf-tray .rng .lbl em{display:none}.pf-tray .rng .lbl em+b{margin:0}.pf-tray .rng .lbl span{white-space:nowrap}.pf-tray .rng .lbl:has(+.hint) span{flex:none}
.pf-tray .rng .hint{margin:2px 0 0;height:20px;line-height:20px;overflow:hidden}
.pf-tray .lp>.tk{grid-column:3;margin:0;height:20px;line-height:20px;overflow:hidden;gap:0 14px}.pf-tray .lp>.tk.m span:nth-child(3){order:1}.pf-tray .lp>.tk.m span:nth-child(2):not(:last-child){order:2}.pf-tray .lp>.tk.go{grid-column:1/-1;height:auto}
.pf-tray .lp:has(>.rng.full,>span>.rng.full)>.act{grid-row:1/3}.pf-tray .po:not(:has(.rng:not(.full))) .lp.has{grid-template-columns:minmax(0,1.3fr) 90px minmax(0,1.3fr) 112px 92px}}
.pfh{display:flex;align-items:baseline;justify-content:space-between;gap:12px;margin:22px 0 8px}.pfh h2{margin:0;font-size:var(--t-head)}
.alert,.opp{display:flex;gap:16px;align-items:center;justify-content:space-between;background:var(--card);border:1px solid var(--line);border-left:3px solid var(--line2);border-radius:var(--r-in);padding:12px 16px;margin:8px 0}
.alert.danger{border-left-color:var(--red)}.alert.warn{border-left-color:var(--amber)}.alert.info{border-left-color:var(--blue)}.opp{border-left-color:var(--green)}
.alert .t,.opp .t{min-width:0}.alert .t b,.opp .t b{color:var(--text);font-weight:600}.alert .t div,.opp .t div{color:var(--mute);font-size:var(--t-sub);margin-top:2px}.opp .t p{margin:0;color:var(--soft);font-size:var(--t-sub);line-height:1.45}
.alert .btn,.opp .btn{flex:none}.gain{color:var(--green);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-sub);margin-bottom:8px;text-align:right}
.rows{background:var(--card);border:1px solid var(--line);border-radius:var(--r-in);overflow:hidden}
.prow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.prow:last-child{border-bottom:0}
.prow .a{font-weight:600;color:var(--text);overflow-wrap:anywhere}.prow .v{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600}
.prow .b{color:var(--mute);font-size:var(--t-foot);min-width:0;overflow-wrap:anywhere}.prow .c{text-align:right;font-size:var(--t-foot);color:var(--mute);white-space:nowrap}.prow .c .ok{color:var(--green)}.prow .c .warn{color:var(--amber)}
.lp.has,.prow.has{grid-template-columns:minmax(0,1fr) auto auto}.has>.act{grid-column:3;grid-row:1/3;align-self:center}.has>.act .btn{height:36px;min-height:36px}
.lp{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:3px 16px;padding:14px 16px;border-bottom:1px solid var(--line);align-items:baseline}.lp:last-child{border-bottom:0}@media (max-width:1179px){.lp.has{grid-template-columns:minmax(0,1fr) auto}.lp.has>.act{order:9;grid-column:1/-1;grid-row:auto;align-self:auto;display:flex;gap:8px;margin-top:10px}.lp.has>.act .btn{flex:1;height:var(--ctl);min-height:var(--ctl)}}
.lp .a{font-weight:600;color:var(--text);overflow-wrap:anywhere}.lp .fee{white-space:nowrap;color:var(--mute);font-weight:400;font-size:var(--t-foot);margin-left:8px}
.lp .v{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600}.lp .b{color:var(--mute);font-size:var(--t-foot);overflow-wrap:anywhere}.lp .c{text-align:right;font-size:var(--t-foot);color:var(--mute)}.lp .c .ok{color:var(--green)}.lp .c .warn{color:var(--amber)}
.rng{grid-column:1/-1;margin-top:8px;max-width:580px}.rng .track{position:relative;height:8px;border-radius:4px;background:var(--card2)}.rng .fill{position:absolute;top:0;bottom:0;border-radius:4px;background:linear-gradient(90deg,var(--blue) var(--at,50%),var(--green) var(--at,50%))}
.rng.out .fill{background:var(--amber)}
/* The first token is green (held above the price), the second blue (below it), as on the Add page. */
.tk.two>span::before{content:"";display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:6px;background:var(--green)}.tk.two>span+span::before{background:var(--blue)}
.rng i{position:absolute;top:-4px;width:3px;height:16px;border-radius:2px;background:var(--text);transform:translateX(-50%)}.rng.out i{background:var(--amber)}
.rng .lbl{display:flex;justify-content:space-between;gap:8px;font-size:var(--t-foot);color:var(--mute);margin-top:7px;font-family:var(--font);font-variant-numeric:tabular-nums}.rng .lbl em{font-style:normal}.rng .lbl b{color:var(--text);font-weight:600}.rng .lbl b{display:block;font-size:var(--t-sub)}.rng .lbl{flex-wrap:wrap}.rng .lbl b{white-space:nowrap}.rng .lbl:has(+.hint) span{flex:1}.rng .lbl:has(+.hint) span:nth-child(2){text-align:center}.rng .lbl:has(+.hint) span:nth-child(3){text-align:right}.rng .hint{display:flex;flex-wrap:wrap;justify-content:space-between;gap:2px 12px;margin-top:6px;font-size:var(--t-foot);color:var(--mute)}.rng.out .hint span:first-child{color:var(--amber)}.rng .hint span:first-child:empty{display:none}
.tk{grid-column:1/-1;display:flex;flex-wrap:wrap;gap:3px 16px;font-size:var(--t-foot);color:var(--soft);margin-top:6px;font-family:var(--font);font-variant-numeric:tabular-nums}.tk b{color:var(--text);font-weight:400}.tk.m{color:var(--mute);font-size:var(--t-foot);margin-top:2px}
.pfbadge{display:inline-block;padding:2px 8px;border-radius:var(--r-xs);font-size:var(--t-cap);font-weight:600}
.pfbadge.bad{background:var(--red-soft);color:var(--red)}.pfbadge.warn{background:var(--amber-soft);color:var(--amber)}.pfbadge.ok{background:var(--card2);color:var(--soft)}
.hfbar{height:8px;border-radius:4px;background:var(--card2);overflow:hidden;margin:6px 0}.hfbar i{display:block;height:100%;border-radius:4px;background:var(--green)}.hfbar.warn i{background:var(--amber)}.hfbar.bad i{background:var(--red)}
.sample{background:var(--card);border:1px solid var(--line);border-radius:var(--r-in);padding:10px 14px;margin:10px 0;color:var(--soft);font-size:var(--t-sub);display:flex;justify-content:space-between;align-items:center}
@media (max-width:900px){.pf-posrow{grid-template-columns:1fr}}
@media (max-width:640px){.pf-big{font-size:var(--t-large)}.alert,.opp{flex-direction:column;align-items:stretch;gap:12px}.alert .btn,.opp .btn{width:100%}.gain{text-align:left}}
</style>"#;

/// Shared compressed token icon (`/logo/token/{chain}/{address}`) + optional corner chain icon (`/logo/chain/{chain}`),
/// with crisp 2-letter monogram fallback if no logo exists.
pub(super) fn token_ico(chain_id: i64, chain_name: &str, addr: &str, sym: &str, small: bool) -> String {
    let mono: String = sym.chars().take(2).collect();
    let cls = if small { "pf-ico sm" } else { "pf-ico" };
    let tok_img = if chain_name.eq_ignore_ascii_case("solana") && addr.len() > 1 {
        format!(r#"<img src="/logo/token/solana/{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(addr))
    } else if chain_id == crate::sui::CHAIN_ID && addr.contains("::") {
        format!(r#"<img src="{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::sui::logo(addr)))
    } else if !addr.is_empty() && addr != "native" && chain_id > 0 {
        format!(r#"<img src="{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::token_logo_path(chain_id, addr)))
    } else if !chain_name.is_empty() && (addr == "native" || addr.is_empty()) {
        format!(r#"<img src="{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::chain_logo_path(chain_name)))
    } else {
        String::new()
    };
    let ch_badge = if !chain_name.is_empty() && !addr.is_empty() && addr != "native" {
        format!(r#"<img class="pf-chb" src="{}" alt="" width="14" height="14" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::chain_logo_path(chain_name)))
    } else {
        String::new()
    };
    format!(r#"<span class="{cls}"><em>{}</em>{tok_img}{ch_badge}</span>"#, esc(&mono))
}

fn chain_ico(chain_name: &str, small: bool) -> String {
    let mono: String = chain_name.chars().take(2).collect();
    let cls = if small { "pf-ico sm" } else { "pf-ico" };
    let img = if !chain_name.is_empty() {
        format!(r#"<img src="{}" alt="" width="22" height="22" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::chain_logo_path(chain_name)))
    } else {
        String::new()
    };
    format!(r#"<span class="{cls}"><em>{}</em>{img}</span>"#, esc(&mono))
}

/// Format `$109,280.96` with muted `.96` fractional cents like the Swiss-grid portfolio hero.
fn hero_dollars(x: f64) -> String {
    let sign = if x < 0.0 { "-" } else { "" };
    let abs = x.abs();
    let whole = abs.floor() as u64;
    let cents = ((abs - abs.floor()) * 100.0).round() as u64;
    let (whole, cents) = if cents >= 100 { (whole + 1, 0) } else { (whole, cents) };
    format!(r#"{sign}${}<span class="cents">.{cents:02}</span>"#, thousands(whole))
}

/// The button under a list that shows only its first rows, so one long list never pushes the rest of the page away.
fn show_all(n: usize, shown: usize) -> String {
    if n <= shown { return String::new(); }
    format!(r#"<div class="pf-trayfoot"><button type="button" class="pf-more" data-n="{n}" aria-expanded="false">Show all {n}</button></div>"#)
}

/// The coins in the wallet. The tools (search, network, small amounts) stand at the right of the title; a phone has them below it.
fn tokens_card(toks: &[Value], demo: bool, sell: bool) -> String {
    let nets: std::collections::BTreeSet<&str> = toks.iter().map(|t| s(t, "chain")).filter(|c| !c.is_empty()).collect();
    let opts: Vec<(String, String)> = std::iter::once(("all".to_string(), "All networks".to_string())).chain(nets.iter().map(|c| (c.to_lowercase(), crate::overview::chain_name(c)))).collect();
    let logos: Vec<String> = std::iter::once(String::new()).chain(nets.iter().map(|c| crate::logos::chain_logo_path(c))).collect();
    // A short list needs no tools, and one network no choice.
    let tools = if toks.len() > 8 {
        let nets = if nets.len() > 1 { ui::Pick { name: "net", title: "Network", cur: "all", none: "all", opts: &opts, logos: &logos }.filter() } else { String::new() };
        format!(r#"<div class="tb pf-htool"><div class="tb-l">{}{nets}{}</div></div>"#, ui::search("hq", "pf-hq", "", "Search tokens"), ui::toggle("", "pf-hdust", "Over $1", false))
    } else {
        String::new()
    };
    let mut hrows = String::new();
    for t in toks {
        let sym = s(t, "symbol");
        let ch = s(t, "chain");
        let usd_v = num(&t["usd"]);
        let px = t["priceUsd"].as_f64().map(|x| if x > 0.0 && x < 0.01 { format!("${}", sig(x)) } else { dollars(x) }).unwrap_or_default();
        let chg_cell = match t["change24hPct"].as_f64() {
            Some(c) if c > 0.01 => format!(r#"<span style="color:var(--green)">+{c:.1}%</span>"#),
            Some(c) if c < -0.01 => format!(r#"<span style="color:var(--red)">{c:.1}%</span>"#),
            Some(_) => r#"<span class="muted">0.0%</span>"#.into(),
            None => String::new(),
        };
        let cid = t["chainId"].as_i64().unwrap_or(0);
        let addr = s(t, "address");
        let ico = token_ico(cid, ch, addr, sym, false);
        // The finished read calls it `amount`, the quick first one `balance`.
        let held = format!("{} {}", esc(&amount(t["amount"].as_str().unwrap_or(s(t, "balance")))), esc(sym));
        // What can be done with it. The page itself hides Send for a wallet that is not the connected one.
        let dots = if demo { String::new() } else { format!(r#"<button type="button" class="tdot" data-c="{cid}" data-ch="{}" data-a="{}" data-s="{}" aria-haspopup="menu" aria-label="More for {}">{DOTS}</button>"#, esc(&ch.to_lowercase()), esc(addr), esc(sym), esc(sym)) };
        let k = |part: &str| format!("{}{part}", live_key("t", &cid.to_string(), addr));
        hrows.push_str(&format!(
            r#"<tr class="pf-hrow" data-q="{} {}" data-c="{}" data-usd="{usd_v:.2}"><td><div style="display:flex;align-items:center;gap:12px">{ico}<div><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{}</div></div></div></td><td class="n xs">{}</td><td class="n xs">{}</td><td class="n xs">{held}</td><td class="n"><b>{}</b><small class="us">{held}</small></td><td class="dots">{dots}</td></tr>"#,
            esc(&sym.to_lowercase()),
            esc(&ch.to_lowercase()),
            esc(&ch.to_lowercase()),
            esc(sym),
            esc(&crate::overview::chain_name(ch)),
            live(&k("p"), &px),
            live(&k("c"), &chg_cell),
            live(&k("v"), &dollars(usd_v)),
        ));
    }
    format!(
        r#"<div class="pf-tray pf-toks{}"><div class="pf-trayhead"><h2>Tokens{}</h2>{tools}{}</div>
<div class="pf-in"><table class="lean pf-htbl" data-sort><thead><tr><th>Token</th><th class="n xs">Price</th><th class="n xs">24h</th><th class="n xs">Balance</th><th class="n">Value</th><th class="dots"></th></tr></thead><tbody class="pf-list tks" data-folded="1">{hrows}</tbody></table></div>{}</div>"#,
        if demo { " nod" } else { "" },
        how_many(toks.len()),
        if sell && toks.iter().filter(|t| super::sell_page::sellable(t)).count() > 1 { r#"<a class="btn" href="/sell">Sell several</a>"# } else { "" },
        show_all(toks.len(), 8),
    )
}

/// The quiet count behind a title.
fn how_many(n: usize) -> String {
    if n > 1 { format!(r#"<span class="sub">{n}</span>"#) } else { String::new() }
}

/// How much stands on each network, the biggest first. One network needs no list.
fn networks_card(o: &Value) -> String {
    let nets = o["byNetwork"].as_array().map(Vec::as_slice).unwrap_or_default();
    if nets.len() < 2 { return String::new(); }
    let rows: String = nets.iter().map(|n| {
        let (c, share) = (s(n, "chain"), num(&n["sharePct"]));
        let key = c.replace(' ', "");
        format!(
            r#"<div class="pf-net">{}<div><div class="r"><b>{}</b><span>{}</span></div><div class="shr"><i data-w="nw{key}" style="width:{:.1}%"></i></div></div></div>"#,
            chain_ico(c, false), esc(c), live(&format!("nu{key}"), &dollars(num(&n["usd"]))), share.max(1.0)
        )
    }).collect();
    format!(r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Networks{}</h2></div><div class="pf-in pf-list nets">{rows}</div>{}</div>"#, how_many(nets.len()), show_all(nets.len(), 5))
}

/// The whole wallet page. `demo` renders a sample: its buttons lead back to the entry page and nothing is built.
fn render_overview(wallet: &str, o: &Value, demo: bool) -> String {
    let b = &o["breakdown"];
    let mut body = String::from(STYLE);
    if demo {
        body.push_str(r#"<div class="sample"><span>Sample data</span><a class="btn" href="/portfolio?change=1">Use your wallet</a></div>"#);
    }

    let net_worth = num(&o["netWorthUsd"]);
    let chg_usd = num(&o["change24hUsd"]);
    let chg_pct = num(&o["change24hPct"]);
    let blended_apy = num(&o["blendedApyPct"]);
    let wal_usd = num(&b["walletUsd"]);
    let proto_usd = num(&b["protocolsUsd"]);
    let lp_usd = num(&b["liquidityPoolsUsd"]);
    let debt_usd = num(&b["debtUsd"]);
    let collect = num(&b["uncollectedFeesUsd"]) + num(&b["stakingRewardsUsd"]);
    let toks = o["holdings"]["walletTokens"].as_array().cloned().unwrap_or_default();
    let lps = o["holdings"]["liquidityPools"].as_array().cloned().unwrap_or_default();
    let protos = o["holdings"]["protocols"].as_array().cloned().unwrap_or_default();

    // No title block: the page starts with the money. The name stays for screen readers only.
    body.push_str(r#"<h1 class="sr pf-h1">Portfolio</h1>"#);

    // What it is worth, the day, and the parts it is made of: each number once.
    let delta_cls = if chg_pct > 0.01 { "up" } else if chg_pct < -0.01 { "dn" } else { "flat" };
    // Each part with its share of the whole; what is owed and what waits have none.
    let share = |k: &str| Some(num(&b[k]));
    let mut cells = vec![("Tokens", "wal", dollars(wal_usd), share("walletSharePct"))];
    if lp_usd > 0.0 { cells.push(("Pools", "work", dollars(lp_usd), share("liquidityPoolsSharePct"))); }
    if proto_usd > 0.0 { cells.push(("Apps", "proto", dollars(proto_usd), share("protocolsSharePct"))); }
    if debt_usd > 0.0 { cells.push(("Borrowed", "debt", format!("-{}", dollars(debt_usd)), None)); }
    if collect >= 0.01 { cells.push(("To collect", "collect", dollars(collect), None)); }
    let most = &o["movedMostToday"];
    if cells.len() < 4 && let Some(c) = most["change24hPct"].as_f64() {
        cells.push(("Moved most today", "most", format!(r#"{} <i class="pf-delta {}">{c:+.1}%</i>"#, esc(s(most, "symbol")), if c < 0.0 { "dn" } else { "up" }), None));
    }
    let strip: String = cells.iter().map(|(k, key, v, share)| {
        let bar = share.map(|x| format!(r#"<div class="shr"><i data-w="s{key}" style="width:{:.1}%"></i></div>"#, x.clamp(0.0, 100.0))).unwrap_or_default();
        format!(r#"<div class="pf-mcell"><div class="mk">{k}</div><div class="mv">{}</div>{bar}</div>"#, live(key, v))
    }).collect();
    let day = if o["change24hPct"].is_null() && o["change24hUsd"].is_null() {
        r#"<span class="muted">Change today not known</span>"#.to_string()
    } else {
        format!(r#"{}<span class="muted">{} today</span>"#, live("day", &format!(r#"<i class="pf-delta {delta_cls}" style="font-style:normal">{}</i>"#, if chg_pct.abs() < 0.005 { "0.00%".to_string() } else { format!("{chg_pct:+.2}%") })), live("dayusd", &dollars(chg_usd)))
    };
    let earns = if blended_apy >= 0.05 { format!(r#"<span class="muted">Earns {blended_apy:.1}% a year</span>"#) } else { String::new() };
    body.push_str(&format!(
        r#"<div class="pf-top"><div class="pf-sum"><div class="mk">Net worth</div><div class="pf-big">{}</div><div class="pf-day">{day}{earns}</div></div><div class="pf-mgrid">{strip}</div></div>"#,
        live("net", &hero_dollars(net_worth)),
    ));

    let tokens = if toks.is_empty() { String::new() } else { tokens_card(&toks, demo, !demo) };

    // Card 3: Yield & risk — DeFi positions (Screenshot 4)
    let mut defi_rows = String::new();
    for g in &protos {
        let (proto, ico) = (s(g, "protocol"), app_ico(g).replace("pico", ""));
        for p in g["positions"].as_array().into_iter().flatten() {
            // Pennies left in a market are in the total, not on a card.
            if own_row(p) && num(&p["usd"]).abs().max(num(&p["borrowedUsd"])) < 1.0 {
                continue;
            }
            if let Some(hf) = p["healthFactor"].as_f64() {
                let pct = ((hf / 3.0) * 100.0).clamp(10.0, 100.0);
                let cls = if hf < 1.25 { " bad" } else if hf < 1.6 { " warn" } else { "" };
                let tone = if hf < 1.25 { "red" } else if hf < 1.6 { "amber" } else { "green" };
                let drop = p["liquidationDropPct"].as_f64().map(|d| format!("Buffer {d:.1}% &middot; safe above 1.5")).unwrap_or_else(|| "Safe above 1.5".into());
                // One market of many (Morpho, Compound) says which one and what is owed.
                let (place, drop) = if own_row(p) { (format!("{} &middot; {}", esc(s(p, "name")), esc(s(p, "chain"))), format!("Owes {} &middot; safe above 1.5", dollars(num(&p["borrowedUsd"])))) } else { (format!("{} &middot; Lending", esc(s(p, "chain"))), drop) };
                let apy_pill = p["apyPct"].as_f64().map(|a| format!(r#"<div class="pf-apy">{a:.1}% APY</div>"#)).unwrap_or_default();
                defi_rows.push_str(&format!(
                    r#"<div class="pf-posrow"><div style="display:flex;align-items:center;gap:12px">{ico}<div><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{place}</div></div></div><div><div style="display:flex;justify-content:space-between;font-size:var(--t-foot)"><span class="muted">Health factor</span><b class="mono" style="color:var(--{tone})">{hf:.2}</b></div><div class="hfbar{cls}"><i style="width:{pct:.0}%"></i></div><div class="muted" style="font-size:var(--t-foot)">{drop}</div></div><div style="text-align:right"><div class="mono" style="font-weight:600">{}</div>{apy_pill}</div></div>"#,
                    esc(proto),
                    dollars(num(&p["suppliedUsd"]) - num(&p["borrowedUsd"])),
                ));
            } else if let Some(mat) = p["maturity"].as_str() {
                let apy_pill = p["apyPct"].as_f64().map(|a| format!(r#"<div class="pf-apy">{a:.1}% APY</div>"#)).unwrap_or_default();
                // How far along it is needs the start date, which a real position does not give: no bar then.
                let bar = if demo { r#"<div class="hfbar"><i class="hatch-gray" style="width:45%"></i></div>"# } else { "" };
                defi_rows.push_str(&format!(
                    r#"<div class="pf-posrow"><div style="display:flex;align-items:center;gap:12px">{ico}<div><b>{proto}</b><div class="muted" style="font-size:var(--t-foot)">{} &middot; {}</div></div></div><div><div style="display:flex;justify-content:space-between;font-size:var(--t-foot)"><span class="muted">{} {mat}</span></div>{bar}<div class="muted" style="font-size:var(--t-foot)">{}</div></div><div style="text-align:right"><div class="mono" style="font-weight:600">{}</div>{apy_pill}</div></div>"#,
                    esc(s(p, "chain")),
                    match s(p, "kind") { "yield" => "Yield only", "lp" => "Liquidity", _ => "Fixed yield" },
                    if p["matured"] == true { "Ended, ready to redeem since" } else { "Matures" },
                    esc(s(p, "symbol")),
                    dollars(num(&p["usd"])),
                ));
            }
        }
    }

    if !lps.is_empty() {
        body.push_str(&format!(
            r#"<div class="pf-tray{}" id="lps"><div class="pf-trayhead"><h2>Pools{}</h2><div class="pf-do">{}</div></div><div class="pf-in pf-list po">{}</div>{}</div>"#,
            if demo { " nod" } else { "" },
            how_many(lps.len()),
            if demo { String::new() } else { super::direct::claim_buttons(o) },
            lps.iter().map(|p| lp_card(p, !demo)).collect::<String>(),
            show_all(lps.len(), 5),
        ));
    }

    // Protocol positions summary
    let proto_rows: String = defi_rows
        + &protos
            .iter()
            .take(40)
            // Every position of this protocol already has its own row above: no second line for the same money.
            .filter(|g| !g["positions"].as_array().is_some_and(|l| !l.is_empty() && l.iter().all(|p| p["healthFactor"].is_number() || p["maturity"].is_string())))
            .map(|p| proto_rows(p, demo))
            .collect::<String>();
    let mut left = String::new();
    if !proto_rows.is_empty() {
        let rows = proto_rows.matches(r#"class="prow"#).count() + proto_rows.matches(r#"class="pf-posrow"#).count();
        left.push_str(&format!(r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Apps{}</h2></div><div class="pf-in pf-list po">{proto_rows}</div>{}</div>"#, how_many(rows), show_all(rows, 5)));
    }
    if toks.is_empty() && lps.is_empty() && proto_rows.is_empty() {
        left.push_str(r#"<div class="pf-tray"><div class="pf-nw"><p style="margin:0 0 12px">Nothing in this wallet yet.</p><a class="btn" href="/pools">Look at pools</a></div></div>"#);
    }

    // Where idle money could earn more, with the action one tap away.
    let opps = o["opportunities"].as_array().cloned().unwrap_or_default();
    let side = networks_card(o).replacen("pf-tray", "pf-tray pf-side", 1);
    let mut more = String::new();
    if !opps.is_empty() {
        more.push_str(r#"<div class="pf-tray" id="earnmore"><div class="pf-trayhead"><h2>Could earn more</h2></div><div class="pf-in pf-list op">"#);
        for p in opps.iter().take(8) {
            let go = if demo { Some("/portfolio".to_string()) } else { do_link(wallet, &p["act"]) };
            more.push_str(&opportunity(p, go));
        }
        more.push_str(&format!("</div>{}</div>", show_all(opps.len().min(8), 4)));
    }
    // On a wide screen the tokens stand beside the apps and networks. With only one of the two, it takes the whole width.
    left.push_str(&side);
    body.push_str(&if left.is_empty() || tokens.is_empty() { left + &tokens } else { format!(r#"<div class="pf-cols"><div>{left}</div><div>{tokens}</div></div>"#) });
    body.push_str(&more);

    // Who may spend the tokens: read only when it is opened.
    if !demo && !wallet.is_empty() && !crate::sui::is_address(wallet) {
        body.push_str(r#"<details class="more" id="pf-apd"><summary>Who can spend my tokens</summary><div class="pf-tray"><div id="pf-approvals"><div class="pad muted">Looking at every network...</div></div></div></details>"#);
    }

    let age = o["dataAge"]["ageMinutes"].as_u64().map(|m| {
        let read = if m == 0 { "Balances read just now".to_string() } else { format!("Balances read {m} min ago") };
        match o["dataAge"]["prices"]["poolPriceSeconds"].as_u64() {
            Some(sec) => format!("{read}, pool prices {}", if sec < 60 { format!("{sec} seconds ago") } else { format!("{} min ago", sec / 60) }),
            None => read,
        }
    }).unwrap_or_default();
    let age = if !age.is_empty() && o["notRead"].as_array().is_some_and(|a| !a.is_empty()) { format!("{age}. Part of this wallet could not be read. It is tried again in a few minutes.") } else { age };
    if !age.is_empty() { body.push_str(&format!(r#"<p class="muted pf-age">{}</p>"#, live("age", &age))); }
    body
}

/// Where a coin could earn more: the place and its rate, what is moved, and the gain. The whole line opens it.
fn opportunity(p: &Value, go: Option<String>) -> String {
    let to = &p["to"];
    let (name, protocol) = (s(to, "name"), s(to, "protocol"));
    let chain = crate::overview::chain_name(s(p, "chain"));
    let words = if name.is_empty() {
        format!("<b>{}</b>", esc(s(p, "message")))
    } else {
        let what = match p["amount"].as_str() {
            Some(a) => format!("{} {}, earns nothing now", amount(a), s(p, "token")),
            None => format!("{} in {}, {} now", dollars(num(&p["usd"])), s(&p["from"], "name"), pct(&p["from"]["apyPct"])),
        };
        let place = if protocol.is_empty() || name.contains(protocol) { chain } else { format!("{protocol} on {chain}") };
        let steps = if count(&p["act"]) > 1 { ". Two steps" } else { "" };
        format!("<b>{}</b><small>{}</small><small>{}{steps}</small>", esc(name), esc(&place), esc(&what))
    };
    let gain = p["extraPerYearUsd"].as_f64().map(|x| format!("<b>+{} a year</b>", dollars(x))).unwrap_or_default();
    let rate = to["apyPct"].as_f64().map(|_| format!("<small>{}</small>", pct(&to["apyPct"]))).unwrap_or_default();
    let inner = format!(r#"<span>{words}</span><span class="r">{gain}{rate}</span>"#);
    match go { Some(l) => format!(r#"<a class="opr" href="{}">{inner}</a>"#, esc(&l)), None => format!(r#"<div class="opr">{inner}</div>"#) }
}

/// A made-up overview shaped like the real one, for the sample page and the tests.
pub(super) fn sample_overview() -> Value {
    let mut o = json!({
        "headline": "Net worth $97.33. 6 things to look at. Moving idle stablecoins could add about $0.07 a year.",
        "netWorthUsd": 97.33,
        "breakdown": { "protocolsUsd": 5.77, "debtUsd": 0, "liquidityPoolsUsd": 90.02, "walletUsd": 1.54, "uncollectedFeesUsd": 0.93, "stakingRewardsUsd": 1.03 },
        "warnings": [
            { "severity": "info", "type": "lp_out_of_range", "pair": "WETH-USDC", "dex": "Aero", "chain": "Base", "valueUsd": 9.23, "autoManaged": false, "manageLink": "/portfolio" },
            { "severity": "info", "type": "lp_out_of_range", "pair": "SOL-cbBTC", "dex": "Aero", "chain": "Base", "valueUsd": 7.13, "autoManaged": false, "manageLink": "/portfolio" },
            { "severity": "info", "type": "lp_out_of_range", "pair": "AERO-USDC", "dex": "Aero", "chain": "Base", "valueUsd": 5.4, "autoManaged": true, "manageLink": "/portfolio" },
            { "severity": "info", "type": "lp_out_of_range", "pair": "cbBTC-USDC", "dex": "Uniswap V3", "chain": "Base", "valueUsd": 3.2, "autoManaged": false, "manageLink": "/portfolio" }
        ],
        "opportunities": [
            { "type": "idle_stablecoin", "message": "1.54 USDC on Base earns nothing. Spark Savings (Spark) pays 4.2%: about $0.06 a year.", "chain": "base", "token": "USDC", "amount": "1.54", "to": { "name": "Spark Savings", "protocol": "Spark", "apyPct": 4.2 }, "extraPerYearUsd": 0.06, "act": [{ "tool": "build_lend", "arguments": { "chain": "base", "token": "USDC", "amount": "max" } }] }
        ],
        "holdings": {
            "protocols": [ { "protocol": "Aero", "slug": "aero", "category": "Dexs", "usd": 4.1, "positions": [{ "chain": "Base", "usd": 4.1 }] }, { "protocol": "Aave V3", "slug": "aave-v3", "category": "Lending", "usd": 1.67, "positions": [{ "chain": "Base", "usd": 1.0 }, { "chain": "Ethereum", "usd": 0.67 }] } ],
            "liquidityPools": [
                { "chain": "Base", "dex": "Aero", "pair": "WETH-USDC", "chainId": 8453, "token0": "0x4200000000000000000000000000000000000006", "token1": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "valueUsd": 9.23, "inRange": false, "uncollectedFeesUsd": 0.12, "autoManaged": false, "tokenId": "4821907", "feePct": 0.05,
                  "price": { "current": 3125.4, "rangeLow": 3300.0, "rangeHigh": 3650.0, "unit": "USDC per WETH", "toLowPct": 5.59, "toHighPct": 16.78, "toEnterPct": 5.59 }, "amounts": { "WETH": 0.0028, "USDC": 0.4 }, "uncollectedFees": { "WETH": 0.00002, "USDC": 0.05 }, "staked": { "reward": "AERO", "earned": 0.41, "earnedUsd": 0.31 } },
                { "chain": "Base", "dex": "Aero", "pair": "SOL-cbBTC", "chainId": 8453, "token0": "0x311935cd80b76769bf2ecc9d8ab7635b2139cf82", "token1": "0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf", "valueUsd": 7.13, "inRange": false, "uncollectedFeesUsd": 0.08, "autoManaged": false, "tokenId": "4733120", "feePct": 0.3,
                  "price": { "current": 0.00212, "rangeLow": 0.00185, "rangeHigh": 0.00198, "unit": "cbBTC per SOL" }, "amounts": { "SOL": 0.0, "cbBTC": 0.0000761 }, "uncollectedFees": { "SOL": 0.0004, "cbBTC": 0.0 } },
                { "chain": "Base", "dex": "Uniswap V3", "pair": "ETH-USDC", "chainId": 8453, "token0": "0x4200000000000000000000000000000000000006", "token1": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "valueUsd": 62.0, "inRange": true, "uncollectedFeesUsd": 0.73, "autoManaged": true, "tokenId": "2210455", "feePct": 0.05,
                  "price": { "current": 3125.4, "rangeLow": 2980.0, "rangeHigh": 3290.0, "unit": "USDC per ETH", "toLowPct": -4.65, "toHighPct": 5.27 }, "amounts": { "ETH": 0.0103, "USDC": 29.8 }, "uncollectedFees": { "ETH": 0.00012, "USDC": 0.35 } },
                { "chain": "Base", "dex": "Aero", "pair": "USDC-AMZNc", "chainId": 8453, "token0": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "token1": "", "valueUsd": 9.79, "inRange": true, "uncollectedFeesUsd": 0.0, "autoManaged": false, "tokenId": "5100022", "feePct": 0.3,
                  "price": { "range": "full range", "current": 0.0043, "unit": "AMZNc per USDC" }, "amounts": { "USDC": 4.9, "AMZNc": 0.0215 }, "uncollectedFees": { "USDC": 0.0, "AMZNc": 0.0 } }
            ],
            "walletTokens": [ { "chain": "Base", "chainId": 8453, "address": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "symbol": "USDC", "priceUsd": 1.0, "change24hPct": 0.0, "amount": "1.54", "usd": 1.54 } ]
        },
        "howToAct": "Each button builds the transaction for you to sign. Nothing here signs or sends. Not financial advice."
    });
    crate::overview::split(&mut o);
    o
}

/// `/portfolio/{wallet}/do?tool=...&args={json}`: build one suggested action and send the person to its sign link.
pub async fn do_action(State(app): State<App>, Path(wallet): Path<String>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Portfolio", "portfolio", Some(&wallet));
    pg.noindex = true;
    let back = format!("/portfolio/{wallet}");
    let tool = q(&qm, "tool");
    let fail = |pg: &Page, msg: &str| bad(pg.render(&format!(r#"<section class="bar"><h1>That action could not be built</h1></section>{}<a class="btn" href="{}">Back to portfolio</a>"#, note(msg, true), esc(&back))));
    if !is_wallet(&wallet) || !BUILDERS.contains(&tool) {
        return fail(&pg, "Unknown action.");
    }
    let Ok(Value::Object(mut a)) = serde_json::from_str::<Value>(q(&qm, "args")) else { return fail(&pg, "The action details are not valid.") };
    // An action is only ever built for the wallet of this page.
    a.insert("wallet".into(), json!(wallet));
    pg.tools.push(BUILDERS.iter().find(|t| **t == tool).copied().unwrap_or("build_tx"));
    match api_uncounted(&app, tool, a).await {
        Ok(r) => match r["signLink"].as_str().or(r["link"].as_str()) {
            Some(l) if l.starts_with("https://") || l.starts_with("http://") || l.starts_with('/') => redirect(l),
            _ => fail(&pg, r["signLinkWithheld"].as_str().unwrap_or("No sign link can be made here: this server has no signing secret set (SIGN_LINK_SECRET).")),
        },
        Err(e) => fail(&pg, &e),
    }
}

#[cfg(test)]
mod tests {
    /// Auto stands beside Manage only where auto rebalance works, and says when it is on.
    #[test]
    fn loans_and_accounts_say_what_is_owed() {
        let g = json!({ "protocol": "Morpho", "slug": "morpho", "category": "Vault", "usd": 60.0, "positions": [
            { "chainId": 1, "chain": "Ethereum", "kind": "lent", "name": "WBTC / USDT", "suppliedUsd": 100.0, "borrowedUsd": 60.0, "healthFactor": 1.4, "usd": 40.0, "collateral": { "symbol": "WBTC" } },
            { "chainId": 1, "chain": "Ethereum", "kind": "vault", "name": "Steakhouse USDC", "usd": 20.0, "address": "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", "underlying": { "symbol": "USDC", "amount": "20" } }] });
        let h = proto_rows(&g, false);
        assert!(!h.contains("WBTC / USDT") && h.contains("kind=unvault") && !h.contains("Other positions"), "{h}");
        let g = json!({ "protocol": "Hyperliquid", "slug": "hyperliquid", "usd": 65.0, "positions": [
            { "chainId": "hyperliquid", "chain": "Hyperliquid", "kind": "staked", "name": "HYPE staked", "symbol": "HYPE", "amount": 1.0, "usd": 65.0 }] });
        let h = proto_rows(&g, false);
        assert!(h.contains("1 HYPE") && !h.contains("Hyperliquid · Hyperliquid"), "{h}");
    }

    #[test]
    fn a_position_offers_auto_where_it_works() {
        let mut p = json!({ "chain": "Base", "chainId": 8453, "tokenId": "7", "positionManager": crate::autolp::plan::AERO_PM, "pair": "A-B", "dex": "Aero", "valueUsd": 5.0 });
        let h = lp_card(&p, true);
        assert!(h.contains("/portfolio/auto/start?chain=base&id=7&pm=0x") && h.contains(">Auto<") && h.contains(">Manage<"), "{h}");
        p["autoManaged"] = json!(true);
        assert!(lp_card(&p, true).contains(">Auto on<"));
        assert!(!lp_card(&p, false).contains("class=\"act\""));
        p["autoManaged"] = json!(false);
        p["positionManager"] = json!("0x1111111111111111111111111111111111111111");
        let h = lp_card(&p, true);
        assert!(!h.contains(">Auto<") && h.contains(">Manage<"));
    }

    #[test]
    fn the_small_answer_names_every_changing_part_of_the_page() {
        let o = sample_overview();
        let h = render_overview("0x8a5a0000000000000000000000000000b723", &o, true);
        let v = live_parts(&h);
        let (texts, widths) = (v["l"].as_object().unwrap(), v["w"].as_object().unwrap());
        assert!(texts["net"].as_str().unwrap().contains("$97") && texts["wal"] == "$1.54", "{v}");
        // Each name once on the page, with nothing named inside another part, and each found again.
        assert_eq!((h.matches("data-l=\"").count(), h.matches("data-w=\"").count()), (texts.len(), widths.len()), "{v}");
        assert!(texts.values().chain(widths.values()).all(|t| !t.as_str().unwrap().contains("data-")));
        assert!(v.to_string().len() * 4 < h.len());
    }

    #[test]
    fn deposits_get_a_withdraw_button() {
        let a = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let g = json!({ "protocol": "Aave V3", "category": "Lending", "usd": 45.0, "positions": [
            { "chainId": 8453, "chain": "Base", "kind": "lent", "name": "Aave V3 account", "usd": 45.0 },
            { "chainId": 8453, "chain": "Base", "kind": "aToken", "name": "aBasUSDC (supplied)", "valueUsd": 45.0, "usd": null, "underlying": { "symbol": "USDC", "amount": 45.0, "address": a } }] });
        let h = proto_rows(&g, false);
        assert!(h.contains(&format!("kind=unlend&amp;chain=8453&amp;token={a}")) && h.contains(">USDC<") && h.contains("45 USDC") && !h.contains("aBas") && !h.contains("Other positions"), "{h}");
        assert!(!proto_rows(&g, true).contains("Withdraw"), "the sample page has nothing to withdraw");
        let other = json!({ "protocol": "SparkLend", "category": "Lending", "usd": 9.0, "positions": [{ "chainId": 1, "kind": "aToken", "valueUsd": 9.0, "underlying": { "symbol": "DAI", "address": a } }] });
        let h = proto_rows(&other, false);
        assert!(h.contains("1 position") && !h.contains("Withdraw"));
    }

    #[test]
    fn staked_aero_shows_its_votes_and_what_to_claim() {
        let g = json!({ "protocol": "Aero", "slug": "aero", "category": "Dexs", "usd": 9612.0, "positions": [
            { "chainId": 8453, "kind": "locked", "name": "sAERO #7", "tokenId": "7", "amount": "23206.30", "usd": 9600.0, "lastingUsdPerDay": 5.16, "votes": [{ "pair": "USDC-NVDAc" }] },
            { "chainId": 8453, "kind": "rewards", "tokenId": "7", "symbol": "ANTc", "amount": "0.0268", "usd": 2.0 },
            { "chainId": 8453, "kind": "rewards", "tokenId": "7", "symbol": "USDC", "amount": "10", "usd": 10.0 }] });
        let h = proto_rows(&g, false);
        for want in ["sAERO #7", "23,206 AERO staked", "$5.16 a day", r#"href="/allocate?id=7">Vote"#, "$12.00", "10 USDC, 0.0268 ANTc", r#"href="/allocate/claim?id=7">Claim"#] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("Other positions"));
    }

    #[test]
    fn every_row_shows_a_picture() {
        let lp = json!({ "chain": "Base", "chainId": 8453, "pair": "DOGE-WETH", "token0": "0x07449b62ec61f12d6110c36db240436222b02530", "token1": "0x4200000000000000000000000000000000000006", "valueUsd": 5.0 });
        let h = pair_ico(&lp);
        assert!(h.contains("/logo/token/8453/0x0744") && h.contains("/logo/token/8453/0x4200") && h.matches("pf-chb").count() == 1, "{h}");
        assert_eq!(h.matches("<span").count(), h.matches("</span>").count(), "{h}");
        assert!(app_ico(&json!({ "protocol": "Lido", "slug": "lido" })).contains("/logo/protocol/lido"));
        assert!(!app_ico(&json!({ "protocol": "Other vaults", "slug": "" })).contains("<img"));
        assert!(token_ico(0, "Solana", "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN", "JUP", false).contains("/logo/token/solana/JUPyiwr"));
    }

    #[test]
    fn two_wallets_become_one_overview() {
        let evm = json!({ "netWorthUsd": 7.0, "breakdown": { "protocolsUsd": 3.0, "liquidityPoolsUsd": 0.0, "walletUsd": 4.0 }, "holdings": { "liquidityPools": [], "protocols": [{ "protocol": "Circle", "usd": 2.5 }], "walletTokens": [{ "symbol": "ETH", "usd": 4.0 }] } });
        let sol = json!({ "netWorthUsd": 10.0, "breakdown": { "protocolsUsd": 6.0, "liquidityPoolsUsd": 1.0, "walletUsd": 3.0 }, "holdings": { "liquidityPools": [], "protocols": [{ "protocol": "Kamino", "usd": 6.0 }], "walletTokens": [{ "symbol": "SOL", "usd": 3.0 }] } });
        let m = super::merge_overviews(&evm, &sol);
        assert_eq!(num(&m["netWorthUsd"]), 17.0);
        assert_eq!(num(&m["breakdown"]["protocolsUsd"]), 9.0);
        assert_eq!(num(&m["breakdown"]["walletUsd"]), 7.0);
        assert_eq!(s(&m["holdings"]["protocols"][0], "protocol"), "Kamino", "best first across both wallets");
        assert_eq!(m["holdings"]["walletTokens"].as_array().unwrap().len(), 2);
    }

    use super::*;

    #[test]
    fn sample_page_renders_every_section() {
        let h = render_overview("0x8a5a0000000000000000000000000000b723", &sample_overview(), true);
        for want in ["$5.77", "Could earn more", "+$0.06 a year", "1.54 USDC, earns nothing now", "To collect", "$1.96", "<h2>Pools<span class=\"sub\">4</span></h2>", "<h2>Apps", "<h2>Tokens</h2>", "Sample data", "4821907", "Full range", "<span>Fees</span>", "Staked · earned 0.41 AERO ($0.31)", "<em>Low</em><b>3,300</b>", "Now<b>3,125</b>", "<em>High</em><b>3,650</b>", "Back in range if the price rises 5.6%", "Leaves range at -4.7% or +5.3%", "USDC per WETH"] {
            assert!(h.contains(want), "missing {want}");
        }
        assert!(!h.contains("auto_manage_setup"));
        assert!(!h.contains("Needs attention") && !h.contains("class=\"alert "));
        let (n, bell) = notifications_html(&sample_overview(), true);
        assert_eq!(n, 4);
        assert!(bell.contains("Needs attention") && bell.contains("WETH-USDC</b> is out of range") && bell.contains("1 way to earn more"));
        let empty = render_overview("0x8a5a0000000000000000000000000000b723", &json!({ "netWorthUsd": 0, "breakdown": {}, "warnings": [], "opportunities": [], "holdings": {} }), false);
        assert!(empty.contains("Nothing in this wallet yet"));
        assert!(notifications_html(&json!({ "warnings": [], "opportunities": [] }), false).1.contains("Nothing needs attention"));
        assert!(!notifications_html(&json!({ "warnings": [], "notRead": ["Ethereum Uniswap V4"] }), false).1.contains("Nothing needs attention"));
    }

    #[test]
    fn a_missing_part_of_either_wallet_is_said() {
        let b = json!({ "netWorthUsd": 1.0, "breakdown": {}, "holdings": {} });
        let mut sol = b.clone();
        sol["notRead"] = json!(["Orca and Raydium"]);
        assert_eq!(merge_overviews(&b, &sol)["notRead"], json!(["Orca and Raydium"]));
        assert_eq!(merge_overviews(&b, &b)["notRead"], json!([]));
    }

    #[test]
    fn partial_and_loading_views_render_without_positions() {
        let w = "0x8a5a0000000000000000000000000000b723";
        let loading = render_partial(w, &Value::Null);
        assert!(loading.contains("Reading positions") && loading.contains("skel"));
        let part = render_partial(w, &json!({ "tokens": [{ "chain": "Base", "symbol": "USDC", "balance": "5.2", "usd": 5.2 }, { "chain": "Base", "symbol": "ETH", "balance": "0.01", "usd": 31.0 }] }));
        assert!(part.contains("$31.00") && part.contains("$36.20") && part.contains("<h2>Tokens") && part.find("ETH").unwrap() < part.find("USDC").unwrap());
    }

    #[test]
    fn only_allowed_builders_become_links() {
        let w = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";
        let ok = json!([{ "tool": "build_lend", "arguments": { "chain": "base", "token": "USDC", "amount": "max" } }]);
        let l = do_link(w, &ok).unwrap();
        assert!(l.starts_with(&format!("/portfolio/{w}/do?tool=build_lend&args=")) && l.contains("%22chain%22"));
        assert!(do_link(w, &json!([{ "tool": "read_contract", "arguments": {} }])).is_none());
        assert!(do_link(w, &json!([])).is_none());
        assert!(do_link(w, &Value::Null).is_none());
    }
}
