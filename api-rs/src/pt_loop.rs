//! The Pendle PT loop on Morpho Blue. `build_morpho_loan`: put collateral into a Morpho market, borrow, repay, take it out again.
//! `pt_loop_open` buys a PT, lends it, borrows and buys more; `pt_loop_close` undoes it round by round from the wallet itself,
//! without a flash loan. Both are plain lists of actions for `build_bundle`, so each step is dry run and the sign page builds
//! them again from live balances.
//!
//! Aave is not used: on 2026-12-25 its Ethereum PT markets had all matured and were frozen. Its one live PT, on Plasma, needs a
//! swap in every round that costs more than the loop earns.

use crate::builders::{pad_u, units, Call};
use crate::poolsync::{hexb, sel, u256_f, word_addr};
use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};

const YEAR: f64 = 31_536_000.0;
/// The highest loan a build leaves, as a share of Morpho's liquidation line.
const SAFE: f64 = 0.94;
/// Room kept while closing: each round takes out what leaves the loan this far under the line.
const CLOSE: f64 = 0.96;
/// Interest between the build and the signature, added to the approval of a full repayment.
const INTEREST: f64 = 1.0005;

const PARAMS: &str = "(address,address,address,address,uint256)";

/// One Morpho market and what a wallet has in it.
struct Market {
    chain: i64,
    id: String,
    blue: String,
    loan: (String, String, u32),
    coll: (String, String, u32),
    /// The five words Morpho takes a market by.
    params: String,
    lltv: f64,
    /// Loan base units per collateral base unit, from the market's own oracle.
    price: f64,
    rate: f64,
    /// The rate contract with the market's state, to ask what more borrowing does to the rate.
    irm: String,
    state: Vec<u8>,
    free: f64,
    shares: u128,
    debt: f64,
    collateral: u128,
}

fn u(b: &[u8], i: usize) -> u128 {
    b.get(i * 32 + 16..i * 32 + 32).map(|w| u128::from_be_bytes(w.try_into().unwrap())).unwrap_or(0)
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn addr(a: &str) -> String {
    format!("{:0>64}", a.trim_start_matches("0x").to_lowercase())
}
fn selector(sig: &str) -> String {
    crate::launchpads::selector(&sig.replace("PARAMS", PARAMS))
}

async fn open(http: &reqwest::Client, chain: i64, id: &str, wallet: &str) -> Result<Market, ToolError> {
    let blue = crate::morpho_blue::blue(chain).ok_or_else(|| ToolError(format!("Morpho Blue is not on {}.", crate::tokens::chain_name(chain))))?.to_string();
    let id = id.trim().to_lowercase();
    if id.len() != 66 || !id.starts_with("0x") || !id[2..].chars().all(|c| c.is_ascii_hexdigit()) { return Err(bad("marketId must be Morpho's market id: 0x and 64 hex digits (borrow_options lists them)")); }
    // Anyone can make a market with an oracle of their own: only those Morpho lists or its vaults use.
    if !crate::morpho_blue::ids(http, chain).await.contains(&id) { return Err(ToolError("This market is not one Morpho lists, or its list cannot be read right now. BTB does not build a loan there.".into())); }
    let ask = |sig: &str, args: String| { let mut d = sel(sig); d.extend(hexb(&args)); (blue.clone(), d) };
    let r = crate::positions::mc(http, chain, &[ask("idToMarketParams(bytes32)", id[2..].into()), ask("market(bytes32)", id[2..].into()), ask("position(bytes32,address)", format!("{}{}", &id[2..], addr(wallet)))]).await;
    let gone = || ToolError("Morpho's contract could not be read right now. Try again in a moment.".into());
    let [Some(p), Some(m), Some(mine)] = &r[..] else { return Err(gone()) };
    if p.len() < 160 || m.len() < 192 || mine.len() < 96 { return Err(gone()); }
    let (loan, coll, oracle, irm) = (word_addr(p, 0), word_addr(p, 1), word_addr(p, 2), word_addr(p, 3));
    let mut rate = sel("borrowRateView((address,address,address,address,uint256),(uint128,uint128,uint128,uint128,uint128,uint128))");
    rate.extend(p.iter().chain(m));
    let one = |t: &str, s: &str| (t.to_string(), sel(s));
    let r = crate::positions::mc(http, chain, &[(oracle, sel("price()")), (irm.clone(), rate), one(&loan, "symbol()"), one(&loan, "decimals()"), one(&coll, "symbol()"), one(&coll, "decimals()")]).await;
    let (Some(price), Some(rate)) = (r[0].as_ref().filter(|b| b.len() >= 32), r[1].as_ref().filter(|b| b.len() >= 32)) else { return Err(gone()) };
    let rate = u256_f(rate, 0) / 1e18;
    let text = |i: usize| r[i].as_ref().and_then(|b| crate::swap::decode_string(&format!("0x{}", hex(b)))).unwrap_or_else(|| "?".into());
    let dec = |i: usize| r[i].as_ref().filter(|b| b.len() >= 32).map(|b| u(b, 0) as u32).ok_or_else(gone);
    // Interest since the market was last touched is owed too.
    let since = (chrono::Utc::now().timestamp() as f64 - u(m, 4) as f64).max(0.0);
    let grown = (rate * since).exp();
    let shares = u(mine, 1);
    let debt = if shares == 0 { 0.0 } else { shares as f64 * (u(m, 2) as f64 * grown + 1.0) / (u(m, 3) as f64 + 1e6) };
    Ok(Market { chain, id, blue, loan: (loan, text(2), dec(3)?), coll: (coll, text(4), dec(5)?), params: hex(&p[..160]), lltv: u256_f(p, 4) / 1e18, price: u256_f(price, 0) / 1e36, rate, irm, state: [&p[..160], &m[..192]].concat(), free: (u(m, 0) as f64 - u(m, 2) as f64 * grown).max(0.0), shares, debt, collateral: u(mine, 2) })
}

impl Market {
    fn apy(rate: f64) -> f64 {
        ((rate * YEAR).exp() - 1.0) * 100.0
    }
    /// The yearly rate once `more` base units are borrowed on top.
    async fn apy_after(&self, http: &reqwest::Client, more: f64) -> Option<f64> {
        let mut d = sel("borrowRateView((address,address,address,address,uint256),(uint128,uint128,uint128,uint128,uint128,uint128))");
        let mut s = self.state.clone();
        let lent = (u(&s, 5 + 2) as f64 + more).max(0.0) as u128;
        s[7 * 32 + 16..8 * 32].copy_from_slice(&lent.to_be_bytes());
        d.extend(s);
        let r = crate::positions::mc(http, self.chain, &[(self.irm.clone(), d)]).await;
        Some(Self::apy(u256_f(r[0].as_ref().filter(|b| b.len() >= 32)?, 0) / 1e18))
    }
    fn ltv(&self, collateral: f64, debt: f64) -> f64 {
        if debt < 1.0 { 0.0 } else if collateral <= 0.0 { f64::INFINITY } else { debt / (collateral * self.price) }
    }
    fn whole(&self, loan: f64) -> f64 {
        loan / 10f64.powi(self.loan.2 as i32)
    }
}

fn supply_data(m: &str, x: u128, w: &str) -> String {
    format!("0x{}{m}{}{}{}{}", selector("supplyCollateral(PARAMS,uint256,address,bytes)"), pad_u(x), addr(w), pad_u(8 * 32), pad_u(0))
}
fn withdraw_data(m: &str, x: u128, w: &str) -> String {
    format!("0x{}{m}{}{}{}", selector("withdrawCollateral(PARAMS,uint256,address,address)"), pad_u(x), addr(w), addr(w))
}
fn borrow_data(m: &str, x: u128, w: &str) -> String {
    format!("0x{}{m}{}{}{}{}", selector("borrow(PARAMS,uint256,uint256,address,address)"), pad_u(x), pad_u(0), addr(w), addr(w))
}
/// Either an amount or, for all of it, the shares: only shares leave no dust behind.
fn repay_data(m: &str, x: u128, shares: u128, w: &str) -> String {
    format!("0x{}{m}{}{}{}{}{}", selector("repay(PARAMS,uint256,uint256,address,bytes)"), pad_u(x), pad_u(shares), addr(w), pad_u(9 * 32), pad_u(0))
}

/// `build_morpho_loan`: one move of a Morpho Blue loan.
pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let wallet = crate::builders::wallet_arg(a)?.to_lowercase();
    let chain = chain_of(a)?;
    let act = opt_str(a, "action")?.unwrap_or_default().trim().to_lowercase();
    let id = opt_str(a, "marketId")?.ok_or_else(|| bad("marketId is required (borrow_options lists Morpho's markets)"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required: whole units, or \"max\""))?.trim().to_lowercase();
    let max = amount == "max";
    if !max && !crate::builders::is_decimal(&amount) { return Err(bad("amount must be a plain number or \"max\"")); }
    let m = open(http, chain, &id, &wallet).await?;
    let t = if matches!(act.as_str(), "supply" | "withdraw") { &m.coll } else { &m.loan };
    let given = if max { 0 } else { crate::builders::parse_units(&amount, t.2)? };
    let (mut coll, mut debt) = (m.collateral as f64, m.debt);
    let mut calls = Vec::new();
    let mut held = None;
    let call = |data: String, label: String| Call { to: m.blue.clone(), data, value: 0, gas: None, label };
    let (raw, title) = match act.as_str() {
        "supply" | "repay" => {
            let have = crate::builders::balance_of(http, chain, &t.0, &wallet).await?;
            let owed = (m.debt * INTEREST).ceil() as u128 + 1;
            if act == "repay" && m.shares == 0 { return Err(ToolError(format!("There is no {} loan in this market.", t.1))); }
            // More than the loan is the loan.
            let all = act == "repay" && (max || given as f64 >= m.debt);
            let raw = if act == "supply" { if max { have } else { given } } else if all { owed } else { given };
            if raw == 0 { return Err(ToolError(format!("The wallet holds no {}.", t.1))); }
            held = Some((have, raw));
            let human = units(raw, t.2);
            if crate::builders::allowance(http, chain, &t.0, &wallet, &m.blue).await? < raw {
                calls.push(Call { to: t.0.clone(), data: crate::builders::approve_data(&m.blue, raw), value: 0, gas: None, label: if all { format!("Approve {human} {} for Morpho: the loan and the interest until this is signed", t.1) } else { format!("Approve exactly {human} {} for Morpho", t.1) } });
            }
            if act == "supply" {
                coll += raw as f64;
                let title = format!("Put {human} {} into Morpho as collateral", t.1);
                calls.push(call(supply_data(&m.params, raw, &wallet), title.clone()));
                (raw, title)
            } else {
                debt = if all { 0.0 } else { m.debt - raw as f64 };
                let title = if all { format!("Repay the whole {} loan on Morpho", t.1) } else { format!("Repay {human} {} on Morpho", t.1) };
                calls.push(call(if all { repay_data(&m.params, 0, m.shares, &wallet) } else { repay_data(&m.params, raw, 0, &wallet) }, title.clone()));
                (raw, title)
            }
        }
        "withdraw" => {
            let raw = if max { m.collateral } else { given };
            if raw == 0 || raw > m.collateral { return Err(ToolError(format!("There are {} {} in this market.", units(m.collateral, t.2), t.1))); }
            coll -= raw as f64;
            let title = format!("Take {} {} out of Morpho", units(raw, t.2), t.1);
            calls.push(call(withdraw_data(&m.params, raw, &wallet), title.clone()));
            (raw, title)
        }
        "borrow" => {
            if max || given == 0 { return Err(bad("borrow needs an amount, not \"max\"")); }
            if given as f64 > m.free { return Err(ToolError(format!("This market has {} {} left to borrow.", crate::pendle_build::exact(m.whole(m.free)), t.1))); }
            debt += given as f64;
            let title = format!("Borrow {} {} on Morpho", units(given, t.2), t.1);
            calls.push(call(borrow_data(&m.params, given, &wallet), title.clone()));
            (given, title)
        }
        _ => return Err(bad("action must be supply, borrow, repay or withdraw")),
    };
    let ltv = m.ltv(coll, debt);
    // Leaving a loan that is close to being sold off is refused; repaying one never is.
    if matches!(act.as_str(), "borrow" | "withdraw") && ltv > m.lltv * if act == "borrow" { SAFE } else { CLOSE + 0.01 } {
        return Err(ToolError(format!("That leaves the loan at {:.1}% of the collateral. Morpho sells the collateral at {:.1}%: borrow or take out less.", ltv.min(9.99) * 100.0, m.lltv * 100.0)));
    }
    let ok = held.is_none_or(|(have, need)| have >= need);
    let more = match act.as_str() { "borrow" => raw as f64, "repay" => debt - m.debt, _ => 0.0 };
    let (sim, after) = futures::join!(
        async { if ok { crate::builders::flow(http, chain, &wallet, &calls).await } else { let (h, n) = held.unwrap(); json!({ "status": "skipped", "reason": format!("The wallet holds {} {}, less than the {} needed.", units(h, t.2), t.1, units(n, t.2)) }) } },
        m.apy_after(http, more)
    );
    let fall = (debt >= 1.0).then(|| (1.0 - ltv / m.lltv) * 100.0);
    let r2 = |x: f64| crate::pools::num((x * 100.0).round() / 100.0);
    let r = json!({
        "chainId": chain, "wallet": wallet, "protocol": "Morpho", "action": act, "marketId": m.id,
        "token": { "address": t.0, "symbol": t.1 }, "amount": units(raw, t.2),
        "loan": {
            "collateral": { "token": m.coll.0, "symbol": m.coll.1, "amount": units(coll.max(0.0) as u128, m.coll.2) },
            "debt": { "token": m.loan.0, "symbol": m.loan.1, "amount": m.whole(debt) },
            "ltvPct": r2(ltv.min(99.0) * 100.0), "liquidationLtvPct": r2(m.lltv * 100.0), "liquidatedIfCollateralFallsPct": fall.map(r2),
            "liquidationPrice": fall.map(|_| json!({ "of": m.coll.1, "in": m.loan.1, "price": debt / m.lltv / coll * 10f64.powi(m.coll.2 as i32 - m.loan.2 as i32), "now": m.price * 10f64.powi(m.coll.2 as i32 - m.loan.2 as i32) })),
            "borrowApyPct": after.map(r2), "borrowApyBeforePct": r2(Market::apy(m.rate)), "availableToBorrow": m.whole(m.free),
        },
        "btbFee": "No BTB fee on the Morpho loan", "balanceOk": ok, "simulation": sim,
        "transactions": crate::builders::tx_out(&calls, chain, &wallet),
        "warnings": if act == "borrow" { vec![format!("The borrow rate changes all the time. When the loan reaches {:.1}% of the collateral's value, Morpho sells the collateral.", m.lltv * 100.0)] } else { vec![] },
    });
    let mut sims = vec![None; calls.len() - 1];
    sims.push(Some(r["simulation"].clone()));
    Ok(crate::signlink::with_sign_link(r, &title, &wallet, &sims, None))
}

fn chain_of(a: &Map<String, Value>) -> Result<i64, ToolError> {
    let c = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    crate::lite::rpc_chain_id(&c).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))
}

/// What a loan looks like after the last step, as rows of a preview.
pub fn loan_rows(l: &Value) -> Vec<Value> {
    let row = |k: &str, v: String| json!({ "label": k, "value": v });
    let debt = l["debt"]["amount"].as_f64().unwrap_or(0.0);
    if debt < 1e-6 { return vec![]; }
    let mut out = vec![row("Loan", format!("{} {}, {}% of the collateral", crate::pendle_build::exact(debt), l["debt"]["symbol"].as_str().unwrap_or("?"), l["ltvPct"]))];
    let p = &l["liquidationPrice"];
    if let (Some(at), Some(now)) = (p["price"].as_f64(), p["now"].as_f64()) { out.push(row("Liquidated at", format!("1 {} = {at:.4} {}, now {now:.4} ({}% lower)", p["of"].as_str().unwrap_or("?"), l["debt"]["symbol"].as_str().unwrap_or("?"), l["liquidatedIfCollateralFallsPct"]))); }
    out.push(row("Borrow rate", l["borrowApyPct"].as_f64().map_or("not known".into(), |r| format!("{r:.2}% a year after this loan, it changes all the time"))));
    out
}

/// What the whole loop comes to when it is held until the PT matures, from the numbers of its own steps. None for a list that is
/// not a loop. A figure that cannot be known stays null.
pub fn facts(results: &[&(&'static str, Value)]) -> Option<Value> {
    let buys: Vec<&Value> = results.iter().filter(|(t, r)| *t == "build_pendle" && r["fixed"]["action"] == "buy").map(|(_, r)| &r["fixed"]).collect();
    let loan = results.iter().filter(|(t, _)| *t == "build_morpho_loan").last().map(|(_, r)| &r["loan"])?;
    let debt = loan["debt"]["amount"].as_f64().filter(|d| *d > 0.0)?;
    let first = buys.first()?;
    if buys.len() < 2 { return None; }
    let sum = |get: &dyn Fn(&Value) -> Option<f64>| buys.iter().map(|f| get(f)).sum::<Option<f64>>();
    let own = first["pay"]["usd"].as_f64();
    let end = sum(&|f| f["atMaturity"]["usdNow"].as_f64());
    let paid = sum(&|f| f["pay"]["usd"].as_f64());
    // Dollars per borrowed unit: what the later rounds paid, over the loan they paid it with.
    let worth = own.zip(paid).map(|(o, p)| p - o).filter(|x| *x > 0.0);
    let days = first["daysLeft"].as_f64().filter(|d| *d > 0.0)?;
    let rate = loan["borrowApyPct"].as_f64();
    let years = days / 365.0;
    let fees = sum(&|f| if f["swap"].is_null() { Some(0.0) } else { f["swap"]["btbFeeUsd"].as_f64() });
    let gain = match (own, end, worth, rate) { (Some(o), Some(e), Some(w), Some(r)) => Some(e - w * (1.0 + r / 100.0).powf(years) - o), _ => None };
    let r2 = |x: f64| crate::pools::num((x * 100.0).round() / 100.0);
    let yearly = |gain: f64, on: f64| ((1.0 + gain / on).max(0.0).powf(1.0 / years) - 1.0) * 100.0;
    let apy = gain.zip(own).filter(|(_, o)| *o > 0.0).map(|(g, o)| yearly(g, o));
    let plain = first["fixedApyAllInPct"].as_f64();
    // The borrow rate at which the loop earns nothing more than what was put in.
    let even = own.zip(end).zip(worth).map(|((o, e), w)| (((e - o) / w).max(0.0).powf(1.0 / years) - 1.0) * 100.0);
    Some(json!({ "ownUsd": own.map(r2), "ptAtMaturityUsd": end.map(r2), "debt": loan["debt"], "debtAmount": debt, "rounds": buys.len() - 1, "maturity": first["maturityText"], "daysLeft": days, "borrowApyPct": rate, "gainAtMaturityUsd": gain.map(r2), "apyPct": apy.map(r2), "withoutLoopApyPct": plain, "zeroGainBorrowApyPct": even.map(r2), "btbFeesUsd": fees.map(r2) }))
}

pub fn fact_rows(f: &Value) -> Vec<Value> {
    let row = |k: &str, v: String| json!({ "label": k, "value": v });
    let x = |k: &str| f[k].as_f64();
    vec![
        row("If held to the end", match (x("gainAtMaturityUsd"), x("apyPct")) { (Some(g), Some(a)) => format!("about {}{} by {}, {a:.2}% a year if the borrow rate stays, before network fees", if g < 0.0 { "-" } else { "" }, money(g.abs()), f["maturity"].as_str().unwrap_or("?")), _ => "not known".into() }),
        row("Without the loop", x("withoutLoopApyPct").map_or("not known".into(), |a| format!("{a:.2}% a year"))),
        row("Loop loses above", x("zeroGainBorrowApyPct").map_or("not known".into(), |a| format!("a borrow rate of {a:.2}% a year"))),
        row("BTB fees in the loop", x("btbFeesUsd").map_or("not known".into(), |a| if a > 0.0 { money(a) } else { "none, no swap is needed".into() })),
    ]
}

fn money(x: f64) -> String {
    if x < 100.0 { format!("${x:.2}") } else { crate::preview::usd(x) }
}

pub fn loop_warnings(f: &Value) -> Vec<String> {
    let mut w = vec![
        "The borrow rate can rise above the fixed rate. The loop then costs money every day.".to_string(),
        "The PT can fall in price before maturity, and Morpho can sell the collateral.".to_string(),
        "Leaving early costs Pendle's fee and the price impact on the whole position, not only on your own money.".to_string(),
    ];
    let (apy, plain) = (f["apyPct"].as_f64(), f["withoutLoopApyPct"].as_f64());
    if apy.is_some_and(|a| a <= 0.0) { w.insert(0, "At today's rates this loop loses money.".into()); } else if apy.zip(plain).is_some_and(|(a, p)| a <= p) { w.insert(0, "At today's rates the PT without a loan earns more than this loop.".into()); }
    w
}

/// Morpho's market for a PT and a loan token on a chain: the one with the most left to borrow.
async fn market_for(ctx: &Ctx<'_>, chain: i64, pt: &str, debt: &str) -> Result<String, ToolError> {
    let all = crate::morpho_blue::markets(ctx.http).await.unwrap_or_default();
    let of_pt: Vec<&Value> = all.iter().filter(|m| m["chain"]["id"].as_i64() == Some(chain) && m["collateralAsset"]["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(pt))).collect();
    let fits = |m: &&&Value| m["loanAsset"]["symbol"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(debt)) || m["loanAsset"]["address"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(debt));
    of_pt.iter().filter(fits).max_by(|a, b| { let f = |m: &Value| m["state"]["liquidityAssetsUsd"].as_f64().unwrap_or(0.0); f(a).total_cmp(&f(b)) }).and_then(|m| m["marketId"].as_str().map(String::from)).ok_or_else(|| {
        let others: Vec<&str> = of_pt.iter().filter_map(|m| m["loanAsset"]["symbol"].as_str()).collect();
        ToolError(if others.is_empty() { "No market Morpho lists takes this PT as collateral, so it cannot be looped here.".into() } else { format!("Morpho lends no {debt} against this PT. It lends {}.", others.join(", ")) })
    })
}

/// How much is borrowed each round: a share of what the round before put in, all in loan base units. `kept`: the oracle value a
/// loan unit turns into when it buys PT.
fn borrows(first: f64, ltv: f64, kept: f64, rounds: usize) -> Vec<f64> {
    let mut value = first * kept;
    (0..rounds).map(|_| { let b = value * ltv; value = b * kept; b }).collect()
}

/// The rounds of a close: (collateral to take out, loan paid with it). The last one pays the rest. `k`: loan units a collateral
/// unit really sells for. None when it does not fit in `most` rounds.
fn unwind(mut coll: f64, mut debt: f64, price: f64, lltv: f64, k: f64, most: usize) -> Option<Vec<(f64, bool)>> {
    let mut out = Vec::new();
    while debt >= 1.0 {
        if out.len() == most { return None; }
        let free = (coll - debt / (price * lltv * CLOSE)).max(0.0);
        let need = debt * 1.01 / k;
        if need <= free { out.push((need, true)); return Some(out); }
        if free * k < debt * 0.02 { return None; }
        out.push((free, false));
        coll -= free;
        // Counted on for less than it should bring, so the next round never takes out too much.
        debt -= free * k * 0.99;
    }
    Some(out)
}

pub async fn recipe(name: &str, a: &Map<String, Value>, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<(String, Vec<Value>), ToolError> {
    let q = opt_str(a, "collateral")?.ok_or_else(|| bad("collateral is required: the PT or its Pendle market, by address, or a name such as \"USD3\""))?;
    let debt = opt_str(a, "debt")?.unwrap_or_else(|| "USDC".into());
    let p = crate::pendle_build::open(ctx.http, chain, &q).await?;
    let id = match opt_str(a, "marketId")? { Some(id) => id, None => market_for(ctx, chain, &p.pt.address, &debt).await? };
    let m = open(ctx.http, chain, &id, wallet).await?;
    if !m.coll.0.eq_ignore_ascii_case(&p.pt.address) { return Err(bad(format!("This Morpho market takes {}, not {}", m.coll.1, p.pt.symbol))); }
    let pendle_at = p.market.clone().unwrap_or_else(|| p.pt.address.clone());
    let slippage = a.get("slippageBps").cloned();
    let pendle = |act: &str, token: &str, amount: Value| { let mut x = json!({ "action": act, "market": pendle_at, "token": token, "amount": amount }); if let Some(s) = &slippage { x["slippageBps"] = s.clone(); } json!({ "do": "pendle", "args": x }) };
    let loan = |act: &str, amount: Value| json!({ "do": "morpho_loan", "args": { "action": act, "marketId": m.id, "amount": amount } });
    let quote = |act: &'static str, x: f64, d: u32| { let (c, at, tok) = (chain.to_string(), pendle_at.clone(), m.loan.0.clone()); async move {
        let q = json!({ "chain": c, "market": at, "action": act, "token": tok, "amount": units(x as u128, d) });
        crate::pendle_build::quote(q.as_object().unwrap(), None, ctx).await
    } };
    if name == "pt_loop_open" {
        let amount = opt_str(a, "amount")?.ok_or_else(|| bad(format!("amount is required: how much {} to start with", m.loan.1)))?;
        let own = if amount.trim().eq_ignore_ascii_case("max") { crate::builders::balance_of(ctx.http, chain, &m.loan.0, wallet).await? } else if crate::builders::is_decimal(amount.trim()) { crate::builders::parse_units(amount.trim(), m.loan.2)? } else { return Err(bad("amount must be a plain number or \"max\"")) };
        if own == 0 { return Err(ToolError(format!("The wallet holds no {}.", m.loan.1))); }
        let rounds = opt_num(a, "rounds")?.unwrap_or(2.0).clamp(1.0, 3.0) as usize;
        let ltv = opt_num(a, "ltvPct")?.unwrap_or(60.0) / 100.0;
        if !(0.05..=m.lltv * 0.9).contains(&ltv) { return Err(ToolError(format!("ltvPct must be between 5 and {:.0} here: Morpho sells the collateral at {:.1}%.", (m.lltv * 90.0).floor(), m.lltv * 100.0))); }
        // Priced as one purchase of everything, so later rounds never count on a better price than they get.
        let all = own as f64 * (1.0 + borrows(1.0, ltv, 1.0, rounds).iter().sum::<f64>());
        let got = quote("buy", all, m.loan.2).await?["fixed"]["get"]["atLeast"].as_str().and_then(|x| x.parse::<f64>().ok()).ok_or_else(|| ToolError("Pendle gives no price for this size.".into()))?;
        let kept = got * 10f64.powi(m.coll.2 as i32) * m.price / all;
        let plan = borrows(own as f64, ltv, kept, rounds);
        let total: f64 = plan.iter().sum();
        if total > m.free * 0.95 { return Err(ToolError(format!("This loop borrows {} {}, but the market has {} left. Start with less.", crate::pendle_build::exact(m.whole(total)), m.loan.1, crate::pendle_build::exact(m.whole(m.free))))); }
        let mut l = vec![pendle("buy", &m.loan.0, json!(units(own, m.loan.2))), loan("supply", json!("$1.PT"))];
        for b in plan {
            l.push(loan("borrow", json!(units(b as u128, m.loan.2))));
            l.push(pendle("buy", &m.loan.0, json!(format!("${}.{}", l.len(), m.loan.0))));
            l.push(loan("supply", json!(format!("${}.PT", l.len()))));
        }
        return Ok((format!("Loop {} with a {} loan", p.pt.symbol, m.loan.1), l));
    }
    if m.collateral == 0 { return Err(ToolError(format!("This wallet has no {} in Morpho's {} market.", m.coll.1, m.loan.1))); }
    let act = if p.expiry <= chrono::Utc::now().timestamp() { "redeem" } else { "sell" };
    let mut l = vec![];
    if m.shares > 0 {
        let sold = quote(act, m.collateral as f64, m.coll.2).await?;
        let g = &sold["fixed"]["get"];
        let got = g["atLeast"].as_str().or(g["amount"].as_str()).and_then(|x| x.parse::<f64>().ok()).filter(|x| *x > 0.0).ok_or_else(|| ToolError("There is no price to sell this PT for right now.".into()))?;
        let k = got * 10f64.powi(m.loan.2 as i32) / m.collateral as f64 * if sold["fixed"]["swap"].is_null() { 1.0 } else { 0.995 };
        let steps = unwind(m.collateral as f64, m.debt, m.price, m.lltv, k, 3).ok_or_else(|| ToolError(format!("This loan cannot be closed from its own collateral in one list. Repay part of it with {} from the wallet first (build_morpho_loan, action repay).", m.loan.1)))?;
        for (x, last) in steps {
            l.push(loan("withdraw", json!(units((x as u128).min(m.collateral), m.coll.2))));
            l.push(pendle(act, &m.loan.0, json!(format!("${}.PT", l.len()))));
            l.push(loan("repay", if last { json!("max") } else { json!(format!("${}.{}", l.len(), m.loan.0)) }));
        }
    }
    l.push(loan("withdraw", json!("max")));
    l.push(pendle(act, &m.loan.0, json!(format!("${}.PT", l.len()))));
    Ok((format!("Close the {} loop", p.pt.symbol), l))
}

pub fn definition(write: &Value) -> Value {
    json!({ "name": "build_morpho_loan", "title": "Morpho Blue loan (unsigned)",
        "description": "One move of a loan in a Morpho Blue market: supply collateral, borrow, repay or withdraw collateral. Shows the loan's size against the collateral, the price at which it is liquidated and the borrow rate after it. Dry run and sign link, exact approval, no BTB fee. Only markets Morpho lists; borrow_options gives the market ids. For a Pendle PT loop use build_bundle with the recipes pt_loop_open and pt_loop_close.",
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string" }, "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
            "marketId": { "type": "string", "description": "Morpho's market id, 0x and 64 hex digits." },
            "action": { "type": "string", "enum": ["supply", "borrow", "repay", "withdraw"], "description": "supply and withdraw move the collateral; borrow and repay the loan token." },
            "amount": { "type": "string", "description": "Whole units, or \"max\" (not for borrow). repay max closes the loan, interest included." }
        }, "required": ["chain", "wallet", "marketId", "action", "amount"] },
        "annotations": write.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loan_row_names_the_coin_given() {
        let l = json!({ "debt": { "amount": 100.0, "symbol": "USDC" }, "ltvPct": 40, "liquidatedIfCollateralFallsPct": 53.5, "liquidationPrice": { "of": "WETH", "in": "USDC", "price": 742.1, "now": 1595.0 } });
        let rows = loan_rows(&l);
        assert_eq!(rows[1]["value"], "1 WETH = 742.1000 USDC, now 1595.0000 (53.5% lower)");
    }

    #[test]
    fn calls_are_encoded_as_morpho_reads_them() {
        let (m, w) = ("ab".repeat(160), "0x55fe002aeff02f77364de339a1292923a15844b8");
        let words = |d: &str| (d.len() - 10) / 64;
        let s = supply_data(&m, 7, w);
        assert!(s.starts_with("0x238d6579") && words(&s) == 9 && s[10 + 7 * 64..].starts_with(&pad_u(256)));
        let b = borrow_data(&m, 7, w);
        assert!(b.starts_with("0x50d8cd4b") && words(&b) == 9);
        let r = repay_data(&m, 0, 9, w);
        assert!(r.starts_with("0x20b76e81") && words(&r) == 10 && r[10 + 8 * 64..].starts_with(&pad_u(288)));
        let x = withdraw_data(&m, 7, w);
        assert!(x.starts_with("0x8720316d") && words(&x) == 8);
    }

    #[test]
    fn each_round_borrows_against_the_one_before() {
        let b = borrows(1000.0, 0.6, 0.95, 3);
        assert_eq!(b.len(), 3);
        assert!((b[0] - 570.0).abs() < 1e-9 && b[1] < b[0] * 0.6 && b[2] < b[1]);
        let coll: f64 = (1000.0 + b.iter().sum::<f64>()) * 0.95;
        assert!(b.iter().sum::<f64>() / coll < 0.6, "the whole loan stays under the chosen share");
    }

    #[test]
    fn a_close_never_passes_the_line() {
        for (coll, debt) in [(2176.0, 1176.0), (1600.0, 600.0), (2800.0, 1900.0)] {
            let (price, lltv, k) = (0.95, 0.86, 0.94);
            let Some(l) = unwind(coll, debt * price, price, lltv, k, 4) else { continue };
            let (mut c, mut d) = (coll, debt * price);
            for (x, last) in &l {
                c -= x;
                assert!(c >= 0.0 && d / (c * price) <= lltv * 0.97, "{coll} {debt}");
                d = if *last { assert!(x * k >= d); 0.0 } else { d - x * k };
            }
            assert_eq!(d, 0.0);
        }
        // Under water: said, not tried.
        assert!(unwind(1000.0, 940.0, 1.0, 0.86, 0.99, 3).is_none());
    }

    #[test]
    fn a_loop_that_loses_says_so() {
        let buy = |usd: f64, end: f64| ("build_pendle", json!({ "fixed": { "action": "buy", "pay": { "usd": usd }, "atMaturity": { "usdNow": end }, "daysLeft": 365.0, "fixedApyAllInPct": 5.0, "swap": null, "maturityText": "1 May 2027" } }));
        let loan = |r: Value| ("build_morpho_loan", json!({ "loan": { "debt": { "amount": 600.0, "symbol": "USDC" }, "borrowApyPct": r } }));
        let l = [buy(1000.0, 1050.0), loan(json!(3.0)), buy(600.0, 630.0), loan(json!(3.0))];
        let f = facts(&l.iter().collect::<Vec<_>>()).unwrap();
        assert!((f["apyPct"].as_f64().unwrap() - 6.2).abs() < 0.01, "{f}");
        assert!(!loop_warnings(&f)[0].contains("loses money"));
        let l = [buy(1000.0, 1050.0), buy(600.0, 630.0), loan(json!(20.0))];
        assert!(loop_warnings(&facts(&l.iter().collect::<Vec<_>>()).unwrap())[0].contains("loses money"));
        // No rate known: no result made up.
        let l = [buy(1000.0, 1050.0), buy(600.0, 630.0), loan(Value::Null)];
        assert!(facts(&l.iter().collect::<Vec<_>>()).unwrap()["apyPct"].is_null());
        assert!(facts(&[&buy(1.0, 1.0)]).is_none());
    }

    /// Live: every market that takes a PT as collateral, from the contracts: cargo test pt_markets_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn pt_markets_live() {
        let http = reqwest::Client::builder().user_agent("btb-rates").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let (live, pooled) = futures::join!(crate::pendle::markets(&http), crate::ownrates::markets(&http));
        let rate = |chain: i64, a: &str| live.iter().find(|m| m.0 == chain && m.1["pt"].as_str().is_some_and(|p| p.to_lowercase().ends_with(&a.to_lowercase()))).map(|m| m.1["details"]["impliedApy"].as_f64().unwrap_or(0.0) * 100.0);
        for m in pooled.iter() {
            let assets = || m["assets"].as_array().into_iter().flatten();
            for c in assets().filter(|a| a["symbol"].as_str().is_some_and(|s| s.starts_with("PT"))) {
                let fixed = rate(m["chainId"].as_i64().unwrap_or(0), c["address"].as_str().unwrap_or("-"));
                let loans: Vec<String> = assets().filter(|b| b["borrowable"] == true && b["availableUsd"].as_f64().unwrap_or(0.0) > 1000.0).map(|b| format!("{} {:.2}% ${:.0}", b["symbol"], b["borrowApy"].as_f64().unwrap_or(0.0), b["availableUsd"].as_f64().unwrap_or(0.0))).collect();
                println!("{} {} {} {} ltv {} fixed {fixed:?} loans {loans:?}", m["project"], m["chain"], m["market"], c["symbol"], c["ltv"]);
            }
        }
        println!("{} pooled markets read, {} live PTs", pooled.len(), live.len());
    }
}
