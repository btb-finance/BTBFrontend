//! What each page can answer in words: questions people type into a search engine, answered in full sentences from the
//! numbers the page itself shows (drawn by `ui::answers`). A number that is not known gives no sentence, never a guess.

use super::*;

pub(super) type Qa = Vec<(String, String)>;

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn join(l: &[String]) -> String {
    match l {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}
fn known(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x > 0.0)
}
/// Zeros and minus signs as people read them.
fn rate(x: f64) -> String {
    if x.abs() < 0.005 { "0%".into() } else if x < 0.0 { format!("-{}", pct_short(-x)) } else { pct_short(x) }
}

pub(super) fn pool(d: &Value) -> Qa {
    let mut out = Qa::new();
    let (pair, chain, dex) = (s(d, "pair"), s(d, "chain"), shown_dex(s(d, "dex")));
    if pair.is_empty() {
        return out;
    }
    let what = format!("the {pair} pool on {dex} ({chain})");
    let mut a = String::new();
    for (k, days) in [("realApr", 30), ("realApr7d", 7)] {
        let r = &d[k];
        if let Some(apr) = r["aprPct"].as_f64() {
            let range = if s(r, "range") == "full range" { "the full range".to_string() } else { format!("a range of {}", s(r, "range")) };
            a.push_str(&format!("In the last {} days {range} earned {} a year in fees{}. ", r["days"].as_f64().map_or(days, |x| x.round() as i64), rate(apr), r["vsHoldPct"].as_f64().map(|x| format!(", and ended {} {} just holding the two coins", rate(x.abs()), if x < 0.0 { "behind" } else { "ahead of" })).unwrap_or_default()));
        }
    }
    if a.is_empty() && let Some(x) = known(&d["aprPct"]) {
        a = format!("About {} a year now, an estimate from the latest day. ", rate(x));
    }
    if !a.is_empty() {
        out.push((format!("What does {what} pay?"), format!("{a}Rates change every day and price moves can cost more than the fees.")));
    }
    if let Some(tvl) = known(&d["tvlUsd"]) {
        let day = known(&d["volume24hUsd"]).zip(known(&d["fees24hUsd"])).map(|(v, f)| format!(" In 24 hours people traded {} there and paid {} in fees.", usd(v), usd(f))).unwrap_or_default();
        out.push((format!("How much money is in {what}?"), format!("{} is in the pool.{day}{}", usd(tvl), known(&d["feePct"]).map(|f| format!(" Each trade pays {}%.", pct_plain(f))).unwrap_or_default())));
    }
    if !s(d, "risk").is_empty() {
        let why: Vec<String> = pool_page::reasons(d).iter().take(4).map(|r| r.trim_end_matches('.').to_string()).collect();
        out.push((format!("Is {what} safe?"), format!("BTB grades it {}, where A is the safest and E the least safe.{} The grade is made from data and is no promise.", s(d, "risk"), if why.is_empty() { String::new() } else { format!(" Why: {}.", why.join("; ")) })));
    }
    let coins: Vec<String> = list(&d["tokens"]).take(4).filter(|t| !s(t, "address").is_empty()).map(|t| format!("{} is {}", s(t, "symbol"), s(t, "address"))).collect();
    if !s(d, "poolAddressOrId").is_empty() {
        out.push((format!("What is the address of {what}?"), format!("The pool is {} on {chain}.{}", s(d, "poolAddressOrId"), if coins.is_empty() { String::new() } else { format!(" Its coins: {}.", coins.join("; ")) })));
    }
    out
}

/// `whole`: nothing is filtered, so the first rows are the biggest of all.
pub(super) fn pools(rows: &[Value], chains: &[Value], total: u64) -> Qa {
    let mut out = Qa::new();
    let name = |p: &Value| format!("{} on {} ({})", s(p, "pair"), shown_dex(s(p, "dex")), s(p, "chain"));
    let top: Vec<String> = rows.iter().take(3).map(|p| format!("{} with {} in fees in 24 hours and {} in the pool", name(p), usd_v(&p["fees24hUsd"]), usd_v(&p["tvlUsd"]))).collect();
    if !top.is_empty() {
        out.push(("Which liquidity pools earn the most fees today?".into(), format!("The leaders now are {}.", join(&top))));
    }
    let mut real: Vec<&Value> = rows.iter().filter(|p| p["realApr"]["aprPct"].is_number() && matches!(s(p, "risk"), "A" | "B")).collect();
    real.sort_by(|a, b| b["realApr"]["aprPct"].as_f64().unwrap_or(0.0).total_cmp(&a["realApr"]["aprPct"].as_f64().unwrap_or(0.0)));
    if let Some(p) = real.first() {
        out.push(("Which big pool with a good safety grade paid the most?".into(), format!("Of the pools on this page graded A or B, {} paid the most in the last 30 days: {} a year in fees for a range of {}. That is before price moves, which can cost more than the fees.", name(p), pct(&p["realApr"]["aprPct"]), s(&p["realApr"], "range"))));
    }
    let on: Vec<String> = chains.iter().take(5).map(|c| s(c, "chain").to_string()).filter(|c| !c.is_empty()).collect();
    if total > 0 && !on.is_empty() {
        out.push(("How many pools does BTB follow?".into(), format!("{} pools match this list, on {} networks such as {}.", thousands(total), chains.len(), join(&on))));
    }
    out
}

pub(super) fn dexes(v: &Value, chain: &str) -> Qa {
    let on = if chain.is_empty() { String::new() } else { format!(" on {chain}") };
    let mut l: Vec<&Value> = list(&v["dexes"]).filter(|d| known(&d["tvlUsd"]).is_some()).collect();
    let mut out = Qa::new();
    l.sort_by(|a, b| b["tvlUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["tvlUsd"].as_f64().unwrap_or(0.0)));
    let big: Vec<String> = l.iter().take(5).map(|d| format!("{} with {}", shown_dex(s(d, "dex")), usd_v(&d["tvlUsd"]))).collect();
    if big.is_empty() {
        return out;
    }
    out.push((format!("What are the biggest DEXes{on}?"), format!("By money in the pools BTB follows{on}: {}.", join(&big))));
    l.retain(|d| known(&d["tvlUsd"]).is_some_and(|x| x >= 10_000_000.0) && known(&d["feeAprPct"]).is_some());
    l.sort_by(|a, b| b["feeAprPct"].as_f64().unwrap_or(0.0).total_cmp(&a["feeAprPct"].as_f64().unwrap_or(0.0)));
    let pay: Vec<String> = l.iter().take(3).map(|d| format!("{} at {}", shown_dex(s(d, "dex")), pct(&d["feeAprPct"]))).collect();
    if !pay.is_empty() {
        out.push((format!("Which DEX{on} pays liquidity providers the most?"), format!("Of the DEXes with $10M or more, {} a year in fees, from the last day's fees against all the money in their pools.", join(&pay))));
    }
    out
}

pub(super) fn borrow(coll: &str, take: &str, v: &Value) -> Qa {
    let mut out = Qa::new();
    let l: Vec<&Value> = list(&v["markets"]).filter(|m| m["borrowApyPct"].is_number()).collect();
    let name = |m: &Value| format!("{} on {}", s(m, "protocol"), s(m, "chainName"));
    let Some(first) = l.first() else { return out };
    let next: Vec<String> = l.iter().skip(1).take(3).map(|m| format!("{} at {}", name(m), pct(&m["borrowApyPct"]))).collect();
    out.push((format!("Where is it cheapest to borrow {take} against {coll}?"), format!("{} at {} a year now, with {} left to lend.{} {} places lend it in all.", name(first), pct(&first["borrowApyPct"]), usd_v(&first["availableToBorrowUsd"]), if next.is_empty() { String::new() } else { format!(" Next: {}.", join(&next)) }, v["matches"].as_u64().unwrap_or(l.len() as u64))));
    if let Some(deep) = l.iter().filter(|m| known(&m["availableToBorrowUsd"]).is_some()).max_by(|a, b| a["availableToBorrowUsd"].as_f64().unwrap_or(0.0).total_cmp(&b["availableToBorrowUsd"].as_f64().unwrap_or(0.0))) {
        out.push((format!("Which place has the most {take} left to lend against {coll}?"), format!("{}, with {} left at {} a year.", name(deep), usd_v(&deep["availableToBorrowUsd"]), pct(&deep["borrowApyPct"]))));
    }
    if let Some(x) = known(&first["liquidationLtvPct"]) {
        out.push((format!("When is my {coll} sold?"), format!("On {} when the loan reaches {} of what your {coll} is worth. Every place has its own line, and part or all of the {coll} is then sold with a penalty.", name(first), pct_short(x))));
    }
    out
}

/// The alerts form: how to be told, by what, and for how much.
pub(super) fn alerts(telegram: bool) -> Qa {
    vec![
        ("How do I know when my LP is out of range?".into(), "Choose My LPs, paste the wallet that holds the position and press Create alert. All open positions of that wallet are watched, and a message comes 5 to 10 minutes after the price leaves the range. You can also be warned before it happens, when the price is 1%, 2% or 5% away from the edge.".into()),
        ("What does out of range mean?".into(), "You chose a lowest and a highest price for your position. While the market price is outside them, your position earns no trading fees and holds only one of the two coins.".into()),
        ("Where do I get the messages?".into(), if telegram { "In Telegram when you connect it, and on this page. Developers can have them sent to their own server through the API." } else { "On this page. Developers can have them sent to their own server through the API." }.into()),
        ("Do I have to connect my wallet?".into(), "No. The address is enough, and an address is public. Alerts only read: they cannot move your position or your coins.".into()),
        ("Are the alerts free?".into(), "Yes. They cost nothing and need no account.".into()),
    ]
}

/// Weekly rewards: the same rules as in Docs, with the numbers the payout itself uses.
pub(super) fn rewards() -> Qa {
    use crate::rewards as r;
    let n = |x: f64| thousands(x as u64);
    vec![
        ("How do I earn BTB every Friday?".into(), "Collect points, called XP, from Friday to Friday. Your part of all XP is your part of the week's BTB. The pot comes from trading fees, so some weeks are small, and the price of BTB can fall.".into()),
        ("What should I do each day?".into(), "Check in, finish 3 of the 5 quests, and open the chest. It takes about two minutes and costs nothing. The day starts again at 00:00 UTC.".into()),
        ("What gives the most XP?".into(), format!("Holding BTB: 1 XP a day for every 100 BTB in your wallet on Ethereum, up to {} XP a day, from your second check in day in a row. A swap or bridge made with BTB gives {} XP each, up to {} a day. These are the same at every level. A daily check in also gives XP when you have $1 or more in a pool.", n(r::HOLD_COUNTS_TO / 100.0), n(r::TX_XP), r::TX_XP_DAILY_CAP)),
        ("What does my level do?".into(), "It decides how much the XP from quests, chests, Market Calls and check ins counts: a quarter at level 1, all of it at level 3, two and a half times at level 8.".into()),
        ("Can I lose my level?".into(), "If you do nothing for a whole week you go down one level, unless you have a shield. From level 4 you also go down if you sell the BTB or Bears that level needs. If only the price of BTB falls, you keep your level.".into()),
        ("Do I risk money in a Market Call?".into(), "No. You only guess if the price will be higher or lower in 24 hours. Right gives more XP, wrong costs nothing. If the price is the same after 24 hours (a move under 0.01%), the call is flat: no more XP, and nothing lost.".into()),
        ("When is my BTB sent?".into(), format!("On Friday, once you have {} BTB. Smaller amounts wait and grow. If you do nothing for a whole week, the waiting amount goes back to everyone.", n(r::MIN_PAYOUT_BTB))),
        ("Can my AI app play for me?".into(), "Yes. Add btb.finance/api/mcp to Claude, Claude Code or another AI app, and say: play BTB Mining for me and tell me what is new. It checks in and opens the chest, and with each quest it tells you something useful: the news of the market, hacks, how your wallet is doing, and where your coins could earn more. It asks you for the Market Call, and only you can sign a transaction.".into()),
    ]
}

/// A list of yields: the best one now, and what the number does and does not promise.
pub(super) fn earn(first: String, best: &str, staking: bool, fixed: bool) -> Qa {
    let source = if staking { "From the network itself: it pays the people who stake to keep it running. The staking service keeps a part." } else if fixed { "You buy a coin below its full value and get the full value on the day shown. The difference is your rate, and it is set when you buy." } else { "Mostly from people who borrow your coin and pay interest. Some places add reward coins on top, which can end at any time." };
    vec![
        (first, best.to_string()),
        ("Where does the yield come from?".into(), source.into()),
        ("What does APY mean?".into(), "What you would earn in a year at the rate of now, with the earnings added back in. At 5% APY, $1,000 becomes about $1,050 after a year if the rate stays the same.".into()),
        ("Can I lose money?".into(), "Yes. A contract can have a fault or be attacked, a coin can lose its value, and a place can be short of coins when you want yours back. A very high rate is usually a sign of more risk.".into()),
    ]
}

/// The LP check: what the words on it mean.
pub(super) fn range() -> Qa {
    vec![
        ("What does out of range mean?".into(), "You chose a lowest and a highest price for your position. While the market price is outside them, your position earns no trading fees and holds only one of the two coins.".into()),
        ("What can I do when my LP is out of range?".into(), "Wait until the price comes back, or close the position and open one around the price of today. Moving costs network fees and fixes the loss against holding, so it is not always better.".into()),
        ("Is it safe to paste my wallet address?".into(), "Yes. An address is public, and this page only reads. It never asks for a signature or a secret phrase.".into()),
    ]
}

pub(super) fn smart(v: &Value) -> Qa {
    let mut out = Qa::new();
    let mut seen = std::collections::HashSet::new();
    // A sliver of a range is a bet on one moment, not something to copy.
    let wide = |p: &&Value| p["lowPct"].as_f64().zip(p["highPct"].as_f64()).is_some_and(|(a, b)| b - a >= 2.0);
    let l: Vec<String> = list(&v["lps"]).filter(wide).filter(|p| seen.insert(s(p, "pool"))).take(3).map(|p| format!("one in {} on {} ({}) is {} ahead of holding after {} days, with a range of {} to {}", s(p, "pair"), shown_dex(s(p, "dex")), s(p, "chain"), pct(&p["netPct"]), p["days"], signed(&p["lowPct"]), signed(&p["highPct"]))).collect();
    if l.is_empty() {
        return out;
    }
    out.push(("What is a smart LP?".into(), format!("A liquidity provider whose range stayed in use and who made more than by just holding the two coins. BTB lists {} of them now.", thousands(v["matches"].as_u64().unwrap_or(0)))));
    out.push(("Which ranges do the best liquidity providers use?".into(), format!("From this list: {}. The past is no promise.", join(&l))));
    out
}
fn signed(v: &Value) -> String {
    v.as_f64().map(|x| if x.abs() >= 10.0 { format!("{x:+.0}%") } else { format!("{x:+.1}%") }).unwrap_or_default()
}

pub(super) fn gas(v: &Value) -> Qa {
    let cost = |x: f64| if x < 0.01 { "less than $0.01".to_string() } else { format!("${x:.2}") };
    let mut l: Vec<(&str, &Value, f64)> = list(&v["chains"]).filter_map(|c| Some((s(c, "chain"), c, c["estCostUsd"]["swap"].as_f64()?))).collect();
    l.sort_by(|a, b| a.2.total_cmp(&b.2));
    let mut out = Qa::new();
    if let Some((_, e, swap)) = l.iter().find(|x| x.0 == "Ethereum") {
        out.push(("What is the gas price on Ethereum now?".into(), format!("{} gwei. A swap costs about {}{}.", crate::pools::num_text((e["gasPriceGwei"].as_f64().unwrap_or(0.0) * 100.0).round() / 100.0), cost(*swap), e["estCostUsd"]["transfer"].as_f64().map(|t| format!(" and sending ETH about {}", cost(t))).unwrap_or_default())));
    }
    if l.len() > 2 {
        out.push(("Which chain has the cheapest gas?".into(), format!("For a swap now, from cheapest to dearest: {}.", join(&l.iter().map(|x| format!("{} ({})", x.0, cost(x.2))).collect::<Vec<_>>()))));
    }
    out
}

pub(super) fn stablecoins(v: &Value, pegs: &Value) -> Qa {
    let mut out = Qa::new();
    let l: Vec<String> = list(&v["stablecoins"]).take(5).map(|c| format!("{} with {}", s(c, "symbol"), usd_v(&c["mcapUsd"]))).collect();
    if !l.is_empty() {
        out.push(("What are the biggest stablecoins?".into(), format!("{}.{}", join(&l), known(&v["totalStablecoinMcapUsd"]).map(|t| format!(" All stablecoins together are worth {}.", usd(t))).unwrap_or_default())));
    }
    if pegs["reporting"].as_u64().unwrap_or(0) > 0 {
        let off: Vec<String> = list(&pegs["alerts"]).take(4).map(|a| format!("{} on {} is {:.1}% {}", s(a, "symbol"), s(a, "chain"), a["deviationPct"].as_f64().unwrap_or(0.0).abs(), if a["deviationPct"].as_f64().unwrap_or(0.0) < 0.0 { "under its value" } else { "over its value" })).collect();
        out.push(("Has a stablecoin or a staked coin lost its peg?".into(), if off.is_empty() { format!("No. {}.", s(pegs, "coverage")) } else { format!("{}. A small gap in a small pool is normal; {}.", join(&off), s(pegs, "coverage")) }));
    }
    out
}

pub(super) fn gaps(v: &Value) -> Qa {
    let l: Vec<String> = list(&v["opportunities"]).take(3).map(|o| format!("{} costs {:.1}% more on {} than on {}", s(o, "symbol"), o["gapPct"].as_f64().unwrap_or(0.0), s(&o["sell"], "chain"), s(&o["buy"], "chain"))).collect();
    if l.is_empty() { Qa::new() } else { vec![("Which tokens cost more on one chain than on another?".into(), format!("Now {}. Big gaps are mostly in small pools, where a trade moves the price and a gap may be impossible to use.", join(&l)))] }
}

pub(super) fn hacks(v: &Value) -> Qa {
    let l: Vec<String> = list(&v["hacks"]).take(4).map(|h| format!("{} on {}{}", s(h, "protocol"), s(h, "date"), known(&h["amountUsd"]).map(|a| format!(", {} lost", usd(a))).unwrap_or_default())).collect();
    if l.is_empty() { Qa::new() } else { vec![("What was the latest crypto hack?".into(), format!("The newest first: {}.", l.join("; ")))] }
}

/// Funding of one coin over the exchanges, dearest first. None: no exchange lists it.
pub(super) fn funding(r: &Value, coin: &str) -> Option<(String, String)> {
    let mut l: Vec<(&str, f64, &Value)> = list(&r["rates"]).filter(|x| s(x, "symbol").eq_ignore_ascii_case(coin)).filter_map(|x| Some((s(x, "venue"), x["aprPct"].as_f64()?, x))).collect();
    l.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (hi, lo) = (l.first()?, l.last()?);
    let q = format!("What is the {coin} funding rate now?");
    if l.len() == 1 {
        return Some((q, format!("{} a year on {}, the only exchange that has it here.", rate(hi.1), hi.0)));
    }
    let main = l.iter().max_by(|a, b| a.2["openInterestUsd"].as_f64().unwrap_or(0.0).total_cmp(&b.2["openInterestUsd"].as_f64().unwrap_or(0.0)))?;
    Some((q, format!("On {}, the biggest {coin} market here, {} a year. The highest is {} on {} and the lowest {} on {}, over {} markets. Above zero, buyers (long) pay sellers (short); below zero, sellers pay buyers.", main.0, rate(main.1), rate(hi.1), hi.0, rate(lo.1), lo.0, l.len())))
}

/// One line per asset of a list of tokenized stocks, metals or bonds.
pub(super) fn assets(v: &Value, view: &str) -> Qa {
    let kind = match view { "gold" => "tokenized gold and silver", "bonds" => "tokenized bonds and funds", "stocks" => "tokenized stocks", _ => "tokenized stocks, gold and bonds" };
    let l: Vec<&Value> = list(&v["assets"]).collect();
    let main: Vec<String> = l.iter().take(5).map(|a| format!("{}{}", s(a, "plainName"), known(&a["priceUsd"]).map(|p| format!(" at {}", usd(p))).unwrap_or_default())).collect();
    let mut out = Qa::new();
    if main.is_empty() {
        return out;
    }
    out.push((format!("Which {kind} have the most money in pools?"), format!("{}. BTB follows {} of them.", join(&main), thousands(v["matchedAssets"].as_u64().unwrap_or(l.len() as u64)))));
    let us: Vec<String> = l.iter().filter(|a| s(a, "usAllowed") == "yes").take(4).map(|a| s(a, "plainName").to_string()).collect();
    out.push((format!("Can people in the US buy {kind}?"), if us.is_empty() { "Most issuers do not offer them to US people. Each entry says who may buy; read the issuer's terms first.".into() } else { format!("Some, such as {}. Each entry says who may buy; read the issuer's terms first.", join(&us)) }));
    out
}

/// One stock: `a` its entry in `rwa_tokens` (every issuer's version), `r` its perps in `funding_rates`.
pub(super) fn stock(a: &Value, r: &Value, ticker: &str) -> Qa {
    let name = s(a, "plainName");
    let v: Vec<&Value> = list(&a["versions"]).collect();
    let mut out = Qa::new();
    let Some(first) = v.first() else { return out };
    let chain = |c: &str| crate::overview::chain_name(c);
    if let Some(p) = known(&a["priceUsd"]) {
        out.push((format!("What does the {name} ({ticker}) token cost?"), format!("{} for {} by {} on {}. A token's price can differ a little from the share on the stock exchange.", usd(p), s(first, "symbol"), s(first, "issuer"), chain(s(&first["mainChain"], "chain")))));
    }
    let by: Vec<String> = v.iter().filter(|x| !s(x, "issuer").is_empty()).take(8).map(|x| format!("{} by {} on {}", s(x, "symbol"), s(x, "issuer"), chain(s(&x["mainChain"], "chain")))).collect();
    if !by.is_empty() {
        out.push((format!("Where can I buy {name} ({ticker}) as a token?"), format!("{}: {}.{}", ui::count(v.len(), "version"), join(&by), known(&a["inPoolsUsd"]).map(|x| format!(" {} is in {} with it.", usd(x), ui::count(a["poolCount"].as_u64().unwrap_or(1) as usize, "pool"))).unwrap_or_default())));
    }
    let main = &first["mainChain"];
    if !s(main, "address").is_empty() {
        out.push((format!("What is the contract address of the {name} token?"), format!("{} on {}: {}.", s(first, "symbol"), chain(s(main, "chain")), s(main, "address"))));
    }
    if let Some(t) = first["access"]["usPersons"].as_str() {
        out.push((format!("Can people in the US buy the {name} token?"), format!("{} by {}: {}. Other versions can have other rules.", s(first, "symbol"), s(first, "issuer"), t.trim_end_matches('.'))));
    }
    out.extend(funding(r, ticker));
    out
}

/// Perps on stocks and indexes (`stock_markets`).
pub(super) fn stock_perps(p: &Value) -> Qa {
    let mut l: Vec<&Value> = list(&p["underlyings"]).filter(|u| known(&u["openInterestUsd"]).is_some()).collect();
    l.sort_by(|a, b| b["openInterestUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["openInterestUsd"].as_f64().unwrap_or(0.0)));
    let mut out = Qa::new();
    let Some(first) = l.first() else { return out };
    let big: Vec<String> = l.iter().take(5).map(|u| format!("{} with {}", s(u, "symbol"), usd_v(&u["openInterestUsd"]))).collect();
    out.push(("Which stock perps are the biggest?".into(), format!("By open interest now: {}. {} stocks and indexes trade as perps on {} exchanges BTB reads.", join(&big), l.len(), p["reportingVenues"])));
    let on: Vec<String> = list(&first["venues"]).filter_map(|x| x.as_str()).take(8).map(String::from).collect();
    if !on.is_empty() {
        out.push((format!("Where can I trade {} perps?", s(first, "symbol")), format!("On {}. A perp is a bet on the price; you do not own the stock.", join(&on))));
    }
    out
}

/// A loop shown with an example amount (`loop_preview`).
pub(super) fn looped(v: &Value, amount: &str) -> Qa {
    if v["possible"] != true {
        return Qa::new();
    }
    let (a, liq) = (&v["args"], &v["liquidation"]);
    let mut out = Qa::new();
    if let Some(y) = v["year"]["firstYearAfterFeesUsd"].as_f64() {
        out.push((format!("What does a {} loop on Aave earn?", s(a, "collateral")), format!("With {amount} {}, one round and half of it borrowed as {}, the first year after all fees comes to {} on {}, at today's rates.", s(a, "collateral"), s(a, "debt"), usd(y), s(v, "chainName"))));
    }
    if let Some(d) = known(&liq["distancePct"]) {
        out.push(("When is this loop liquidated?".into(), format!("When the price {} by {} from now.", if s(liq, "when") == "rises" { "rises" } else { "falls" }, pct_short(d))));
    }
    out
}

pub(super) fn votes(v: &Value) -> Qa {
    let l: Vec<String> = list(&v["ranked"]).take(3).map(|p| format!("{} on {} ({} a year that lasted, {} a day for all votes)", s(p, "pair"), crate::overview::chain_name(s(p, "chain")), pct(&p["lastingAprPct"]), usd_v(&p["poolPaysUsdPerDay"]))).collect();
    if l.is_empty() { Qa::new() } else { vec![("Which Aero pools pay the most for sAERO votes?".into(), format!("Now {}. {} pools pay votes in this list. Rewards change every hour and with every new vote.", join(&l), v["matches"]))] }
}

pub(super) fn btb_pairs(r: &Value) -> Qa {
    let l: Vec<String> = list(&r["list"]).take(5).map(|p| format!("BTB / {}", s(p, "symbol"))).collect();
    if l.is_empty() { Qa::new() } else { vec![("Which BTB pairs exist?".into(), format!("{} pairs on Ethereum. The biggest are {}.", r["pairs"], join(&l)))] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_known_gives_no_sentence() {
        for l in [pool(&json!({})), pools(&[], &[], 0), dexes(&json!({}), ""), borrow("ETH", "USDC", &json!({})), smart(&json!({})), gas(&json!({})), stablecoins(&json!({}), &json!({})), gaps(&json!({})), hacks(&json!({})), assets(&json!({}), ""), stock(&json!({}), &json!({}), "X"), votes(&json!({})), stock_perps(&json!({})), looped(&json!({}), "1"), btb_pairs(&json!({}))] {
            assert!(l.is_empty(), "{l:?}");
        }
        assert!(funding(&json!({}), "BTC").is_none());
        assert_eq!(ui::answers("x", &[]), "");
    }

    #[test]
    fn the_sentences_carry_the_numbers() {
        let d = json!({ "pair": "WETH-USDC", "chain": "Base", "dex": "Uniswap V3", "tvlUsd": 72_705_597, "volume24hUsd": 30_741_400, "fees24hUsd": 76_850, "feePct": 0.3, "risk": "A", "riskReasons": [], "poolAddressOrId": "0x6c56",
            "realApr": { "aprPct": 33.25, "range": "±5%", "vsHoldPct": -0.35, "days": 30.0 }, "tokens": [{ "symbol": "WETH", "address": "0x42" }] });
        let t = pool(&d).iter().map(|x| format!("{} {}", x.0, x.1)).collect::<String>();
        for want in ["What does the WETH-USDC pool on Uniswap V3 (Base) pay?", "33.2", "0.35% behind", "$72.71M is in the pool", "Each trade pays 0.3%", "grades it A", "The pool is 0x6c56 on Base", "WETH is 0x42"] {
            assert!(t.contains(want), "missing {want}: {t}");
        }
        let r = json!({ "rates": [{ "venue": "A", "symbol": "BTC", "aprPct": 10.0, "openInterestUsd": 5 }, { "venue": "B", "symbol": "BTC", "aprPct": -3.0, "openInterestUsd": 9 }, { "venue": "C", "symbol": "BTCDOM", "aprPct": 99.0 }] });
        let a = funding(&r, "BTC").unwrap().1;
        assert!(a.contains("On B, the biggest BTC market here, -3.00% a year. The highest is 10.0% on A") && a.contains("over 2 markets") && !a.contains("99"), "{a}");
        let h = ui::answers("About it", &[("Is <b> safe?".into(), "Yes & no".into())]);
        assert!(h.contains("Is &lt;b&gt; safe?") && h.contains("FAQPage") && h.contains("\\u003cb>") && h.contains("Yes &amp; no"), "{h}");
    }
}
