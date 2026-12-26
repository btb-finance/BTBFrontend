//! The bundle recipe `split`: one token and one amount across several pools on one chain, each with its own share and range.
//!
//! Every pool gets a pot of its own (bundle.rs): its swaps and its deposit see only the money put in for that pool and what
//! it became. The shares are cut in whole units of the token, so the parts add up to the amount to the last unit.

use crate::bundle::{MAX_ACTIONS, RANGE};
use crate::outcome::COIN;
use crate::tools::{bad, opt_str, Ctx, ToolError};
use indexmap::IndexMap;
use serde_json::{json, Map, Value};

/// Shares in hundredths of a percent. None given: equal ones.
fn shares(pools: &[Value]) -> Result<Vec<u32>, ToolError> {
    let n = pools.len() as u32;
    let given: Vec<Option<f64>> = pools.iter().map(|p| p["sharePct"].as_f64().or_else(|| p["sharePct"].as_str().and_then(|s| s.trim().parse().ok()))).collect();
    if pools.iter().all(|p| p["sharePct"].is_null()) {
        return Ok((0..n).map(|i| 10_000 / n + u32::from(i < 10_000 % n)).collect());
    }
    let mut out = vec![];
    for (i, s) in given.iter().enumerate() {
        let x = s.filter(|x| *x > 0.0 && *x <= 100.0).ok_or_else(|| bad(format!("Pool {}: sharePct must be above 0 and at most 100", i + 1)))?;
        let h = (x * 100.0).round();
        if (h - x * 100.0).abs() > 1e-6 { return Err(bad(format!("Pool {}: sharePct takes at most two decimals", i + 1))); }
        out.push(h as u32);
    }
    let sum: u32 = out.iter().sum();
    if sum != 10_000 { return Err(bad(format!("The shares add up to {}%, not 100%", sum as f64 / 100.0))); }
    Ok(out)
}

/// The amount cut by the shares. The last pool takes what the rounding leaves, so nothing is lost or counted twice.
fn cut(total: u128, shares: &[u32]) -> Vec<u128> {
    // In two steps, so a very large amount cannot overflow.
    let mut out: Vec<u128> = shares.iter().map(|s| total / 10_000 * *s as u128 + total % 10_000 * *s as u128 / 10_000).collect();
    let rest = total - out.iter().sum::<u128>();
    if let Some(l) = out.last_mut() { *l += rest; }
    out
}

/// How many of the pools fit in one bundle: two actions each, and one more for each that is staked.
fn fitting(staked: &[bool]) -> usize {
    let mut used = 0;
    staked.iter().take_while(|s| { used += 2 + usize::from(**s); used <= MAX_ACTIONS }).count()
}

/// The actions, all deposits before all stakes: staking waits for the positions to exist, so it is one more confirmation in
/// all and not one per pool.
fn actions(token: &str, parts: &[(Map<String, Value>, String, bool)]) -> Vec<Value> {
    let mut l = vec![];
    let mut stakes = vec![];
    for (i, (range, amount, stake)) in parts.iter().enumerate() {
        let pot = json!((i + 1).to_string());
        let mut add = range.clone();
        add.insert("pot".into(), pot.clone());
        let mut first = add.clone();
        first.insert("funds".into(), json!({ "token": token, "amount": amount }));
        add.insert("amount".into(), json!("$net"));
        l.push(json!({ "do": "balance", "args": first }));
        l.push(json!({ "do": "add_liquidity", "args": add }));
        if *stake {
            let n = l.len();
            stakes.push(json!({ "do": "manage_position", "args": { "tokenId": format!("${n}.tokenId"), "positionManager": format!("${n}.positionManager"), "action": "stake", "pot": pot } }));
        }
    }
    l.extend(stakes);
    l
}

pub async fn recipe(a: &Map<String, Value>, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<(String, Vec<Value>), ToolError> {
    let want = opt_str(a, "token")?.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).ok_or_else(|| bad("token is required: what to pay with"))?;
    let amount = a.get("amount").and_then(|v| v.as_str().map(String::from).or_else(|| v.is_number().then(|| v.to_string()))).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| bad("amount is required: the total for all pools"))?;
    let pools: Vec<Value> = a.get("pools").and_then(|v| v.as_array()).filter(|l| !l.is_empty()).ok_or_else(|| bad("pools is required: a list such as [{\"pool\":\"base:0x...\",\"sharePct\":50,\"rangePct\":5}, ...]"))?
        .iter().map(|p| if let Some(k) = p.as_str() { json!({ "pool": k }) } else { p.clone() }).collect();
    let limit = MAX_ACTIONS / 2;
    if pools.len() > limit { return Err(bad(format!("{} pools are too many for one signature: up to {limit} fit. Split the rest in a second one.", pools.len()))); }
    let shares = shares(&pools)?;
    let label = crate::portfolio::chain_label(chain);

    // The pools: on this chain, and ones a deposit can be built for.
    let mut parts: Vec<(Map<String, Value>, String, Option<String>)> = vec![];
    for (i, p) in pools.iter().enumerate() {
        let key = p["pool"].as_str().map(str::trim).filter(|k| !k.is_empty()).ok_or_else(|| bad(format!("Pool {}: pool is required, the key from the pool list", i + 1)))?;
        if let Some((on, _)) = key.split_once(':') && crate::lite::rpc_chain_id(on) != Some(chain) {
            return Err(bad(format!("Pool {} is not on {label}: all pools of a split are on one network", i + 1)));
        }
        let known = crate::pools::find_pool(&ctx.snap.pools, Some(&chain.to_string()), key);
        if let Some(k) = known && !crate::pools::addable(k) {
            return Err(ToolError(format!("Pool {} ({} on {}) cannot take deposits here yet.", i + 1, k.pair, crate::tools::dex_label(k))));
        }
        // A list can name a pool by an id of its own; only an address or a V4 id is found without the list.
        let id = key.rsplit(':').next().unwrap_or("");
        if known.is_none() && !(id.starts_with("0x") && matches!(id.len(), 42 | 66)) {
            return Err(ToolError(format!("Pool {} ({key}) was not found on {label}. Pick it from the pool list again.", i + 1)));
        }
        let mut range: Map<String, Value> = RANGE.iter().filter(|k| **k != "slippageBps").filter_map(|k| p.get(*k).filter(|v| !v.is_null()).map(|v| (k.to_string(), v.clone()))).collect();
        if let Some(s) = a.get("slippageBps").filter(|v| !v.is_null()) { range.insert("slippageBps".into(), s.clone()); }
        range.insert("pool".into(), json!(key));
        let protocol = known.and_then(|k| crate::builders::lp_candidates(k).first().map(|d| d.protocol.clone()));
        parts.push((range, key.rsplit(':').next().unwrap_or(key).to_string(), protocol));
    }
    let stakes = if crate::bundle::yes(a, "stake", false) {
        futures::future::join_all(parts.iter().map(|(_, at, p)| async move { match p { Some(p) => crate::positions::manage::can_stake(ctx.http, chain, p, at).await, None => false } })).await
    } else { vec![false; parts.len()] };
    let fit = fitting(&stakes);
    if fit < parts.len() {
        return Err(bad(format!("{} pools with staking are too many for one signature: the first {fit} fit. Leave a pool out, or stake later.", parts.len())));
    }

    // The paying token, as an address or as the network's own coin.
    let coin = crate::swap::native_symbol(chain);
    if want.eq_ignore_ascii_case("eth") && coin != "ETH" {
        return Err(bad(format!("On {label} the network's own coin is {coin}. Give {coin}, or the address of the token you mean.")));
    }
    let at = if want.eq_ignore_ascii_case(coin) || crate::builders::is_native_name(&want) { "ETH".to_string() } else { crate::swap::resolve_token(ctx.http, ctx.tokens, &want, &chain.to_string()).await? };
    let native = !crate::builders::is_addr(&at);
    let (symbol, dec, held) = if native {
        (coin.to_string(), 18, crate::builders::native_balance(ctx.http, chain, wallet).await)
    } else {
        let (d, b, s) = futures::join!(crate::builders::decimals(ctx.http, chain, &at), crate::builders::balance_of(ctx.http, chain, &at, wallet), crate::builders::symbol(ctx.http, chain, &at));
        (s, d?, b?)
    };
    // The coin also pays the network fees, so not all of it can go in.
    let most = if native { crate::builders::parse_units(&crate::builders::spend_max(&chain.to_string(), "native", &crate::builders::units(held, 18)), 18)? } else { held };
    let total = if amount.eq_ignore_ascii_case("max") { most } else if crate::builders::is_decimal(&amount) { crate::builders::parse_units(&amount, dec)? } else { return Err(bad("amount must be a plain number or \"max\"")) };
    let units = |x: u128| crate::builders::units(x, dec);
    if total > most {
        let why = if native && total <= held { " and some of it pays the network fees" } else { "" };
        return Err(ToolError(format!("The wallet holds {} {symbol}{why}: at most {} can go in, not {}.", units(held), units(most), units(total))));
    }
    let cuts = cut(total, &shares);
    if cuts.contains(&0) { return Err(bad("The amount is too small to split over these pools")); }
    let parts: Vec<_> = parts.into_iter().zip(cuts).zip(stakes).map(|(((range, _, _), n), s)| (range, units(n), s)).collect();
    let n = parts.len();
    // Only a plain name goes in the title: a token can call itself anything.
    let name = if !symbol.is_empty() && symbol.len() <= 20 && symbol.chars().all(|c| c.is_ascii_alphanumeric() || ".-+$".contains(c)) { symbol.as_str() } else { "of a token" };
    let mut l = actions(if native { "ETH" } else { &at }, &parts);
    if crate::bundle::yes(a, "stake", false) { for x in l.iter_mut().filter(|x| x["do"] == "balance") { x["args"]["stakeAsked"] = json!(true); } }
    Ok((format!("Put {} {name} into {n} pool{}", units(total), if n == 1 { "" } else { "s" }), l))
}

/// How far a deposit's pool is from the market price, in percent. None without a price of both tokens.
pub fn off_market(r: &Value, px: &IndexMap<String, f64>) -> Option<f64> {
    let usd: Vec<f64> = r["deposit"].as_object()?.values().filter_map(|t| {
        let a = t["address"].as_str()?.to_lowercase();
        px.get(if a.trim_start_matches("0x").chars().all(|c| c == '0') { COIN } else { &a }).copied().filter(|p| *p > 0.0)
    }).collect();
    let [a, b] = usd[..] else { return None };
    let ratio = r["price1Per0"].as_f64().filter(|p| *p > 0.0)? / (a / b);
    Some((ratio.max(1.0 / ratio) - 1.0) * 100.0)
}

/// A range in words: "1,650 to 1,820 USDC per WETH".
pub fn range_text(r: &Value) -> String {
    if r["kind"] == "full" { return "Full range".into(); }
    match (r["priceLow"].as_f64(), r["priceHigh"].as_f64()) {
        (Some(lo), Some(hi)) => format!("{} to {} {}", crate::swap::locale_sig(lo, 5), crate::swap::locale_sig(hi, 5), r["unit"].as_str().unwrap_or("")).trim().to_string(),
        _ => "not known".into(),
    }
}

/// Every pool of the split: what goes in, what the position takes, its range and what is left over, from the dry run.
/// `moved`: what each action moved. `built`: each deposit's answer, by action number.
/// `scope`: the plan step the split is (0 outside a plan).
pub fn report(actions: &[Value], scope: usize, moved: &[IndexMap<String, i128>], names: &IndexMap<String, (String, u32)>, px: &IndexMap<String, f64>, built: &[(usize, &Value)]) -> Value {
    let whole = |t: &str, v: i128| v as f64 / 10f64.powi(names.get(t).map_or(18, |n| n.1) as i32);
    let cents = |x: f64| (x * 100.0).round() / 100.0;
    let line = |t: &str, v: i128| {
        let (sym, dec) = names.get(t).cloned().unwrap_or(("?".into(), 18));
        json!({ "symbol": sym, "address": if t == COIN { "ETH" } else { t }, "amount": crate::builders::units(v.unsigned_abs(), dec), "usd": px.get(t).map(|p| cents(whole(t, v) * p)) })
    };
    // Dollars of a list, or None as soon as one price is missing: a sum with a gap would be a wrong number.
    let worth = |l: &[(String, i128)]| l.iter().map(|(t, v)| px.get(t).map(|p| whole(t, *v) * p)).sum::<Option<f64>>();
    use crate::bundle::pot;
    let puts = |x: &Value| x["args"]["funds"].is_object() && !pot(x).is_empty() && crate::bundle::scope(x) == scope;
    let mut total = 0i128;
    let mut paid = String::new();
    let pays: Vec<(String, i128)> = actions.iter().filter(|x| puts(x)).map(|x| {
        let f = &x["args"]["funds"];
        let t = f["token"].as_str().filter(|t| *t != "ETH").map_or(COIN.to_string(), str::to_lowercase);
        let v = crate::builders::parse_units(f["amount"].as_str().unwrap_or("0"), names.get(&t).map_or(18, |n| n.1)).unwrap_or(0) as i128;
        total += v;
        paid = t.clone();
        (t, v)
    }).collect();
    let rows: Vec<Value> = actions.iter().enumerate().filter(|(_, x)| puts(x)).zip(&pays).map(|((i, x), (t, v))| {
        let p = pot(x);
        let deposit = actions.iter().position(|y| y["do"] == "add_liquidity" && pot(y) == p);
        let put: Vec<(String, i128)> = deposit.and_then(|d| moved.get(d)).into_iter().flatten().filter(|(_, v)| **v < 0).map(|(t, v)| (t.clone(), -v)).collect();
        let mut left: IndexMap<String, i128> = [(t.clone(), *v)].into_iter().collect();
        for m in actions.iter().zip(moved).filter(|(y, _)| pot(y) == p && y["do"] != "manage_position").map(|x| x.1) {
            for (t, v) in m { *left.entry(t.clone()).or_default() += v; }
        }
        let left: Vec<(String, i128)> = left.into_iter().filter(|x| x.1 != 0).collect();
        let r = built.iter().find(|b| Some(b.0) == deposit).map(|b| b.1).unwrap_or(&Value::Null);
        let staked = actions.iter().any(|y| y["do"] == "manage_position" && pot(y) == p);
        let (inn, pos, rest) = (worth(&[(t.clone(), *v)]), worth(&put), worth(&left));
        let mut o = json!({
            "pool": x["args"]["pool"], "pair": r["pair"], "dex": r["dex"], "steps": [i + 1, deposit.map(|d| d + 1)],
            "sharePct": (*v as f64 / total.max(1) as f64 * 10_000.0).round() / 100.0,
            "amountIn": line(t, *v), "position": put.iter().map(|(t, v)| line(t, *v)).collect::<Vec<_>>(), "positionUsd": pos.map(cents),
            "range": r["range"], "rangeText": range_text(&r["range"]),
            "leftOver": left.iter().map(|(t, v)| line(t, *v)).collect::<Vec<_>>(), "leftOverUsd": rest.map(cents),
            "swapCostUsd": inn.zip(pos).zip(rest).map(|((a, b), c)| cents(a - b - c)), "staked": staked,
        });
        if x["args"]["stakeAsked"] == true && !staked { o["stakeNote"] = json!("This pool has no staking here, so its position stays in the wallet."); }
        o
    }).collect();
    json!({
        "total": line(&paid, total), "pools": rows,
        "note": "Each pool only uses its own share. Amounts are from the dry run and move with the price until you sign. leftOver stays in your wallet. swapCostUsd is what the swaps cost at market prices: BTB's fee, the pool fees and the price impact.",
    })
}

pub fn schema() -> Value {
    json!({ "type": "array", "maxItems": MAX_ACTIONS / 2, "description": "split: the pools, all on this chain. The shares add up to 100; leave all of them out for equal ones. Without a range: 5% each way.",
        "items": { "type": "object", "required": ["pool"], "properties": {
            "pool": { "type": "string", "description": "The pool key, such as base:0x..." }, "sharePct": { "type": "number", "description": "Part of the amount, in percent, up to two decimals." },
            "rangePct": { "type": "number", "description": "Percent each way; 0 is full range." }, "minPrice": { "type": "number" }, "maxPrice": { "type": "number" }, "rangeTicks": { "type": "integer" }, "oneSide": { "type": "string", "enum": ["above", "below"] }
        } } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_add_up_or_are_refused() {
        let p = |l: &[Value]| l.iter().map(|s| json!({ "pool": "base:0x1", "sharePct": s })).collect::<Vec<_>>();
        assert_eq!(shares(&p(&[json!(40), json!("60")])).ok().unwrap(), [4000, 6000]);
        assert_eq!(shares(&p(&[Value::Null, Value::Null, Value::Null])).ok().unwrap(), [3334, 3333, 3333]);
        assert_eq!(shares(&p(&[json!(33.34), json!(33.33), json!(33.33)])).ok().unwrap(), [3334, 3333, 3333]);
        assert!(shares(&p(&[json!(40), json!(50)])).err().unwrap().0.contains("90%"));
        for l in [vec![json!(100), json!(0)], vec![json!(120), json!(-20)], vec![json!(50), Value::Null], vec![json!(33.333), json!(66.667)]] { assert!(shares(&p(&l)).is_err(), "{l:?}"); }
    }

    #[test]
    fn the_cuts_are_the_amount_to_the_last_unit() {
        for t in [3u128, 1_000_000_001, 999_999_999_999_999_999_999, u128::MAX] {
            for s in [vec![3334, 3333, 3333], vec![1, 9999], vec![10_000], vec![1667, 1667, 1667, 1667, 1666, 1666]] {
                assert_eq!(cut(t, &s).iter().sum::<u128>(), t);
            }
        }
        assert_eq!(cut(1_000_000_000, &[4000, 6000]), [400_000_000, 600_000_000]);
    }

    #[test]
    fn a_pool_far_from_the_market_is_seen() {
        let px: IndexMap<String, f64> = [(COIN.to_string(), 1600.0), ("0xusdc".to_string(), 1.0)].into_iter().collect();
        let r = |p: f64| json!({ "price1Per0": p, "deposit": { "ETH": { "address": "0x0000000000000000000000000000000000000000" }, "USDC": { "address": "0xUSDC" } } });
        assert!(off_market(&r(1600.0), &px).unwrap() < 0.001);
        assert!(off_market(&r(2700.0), &px).unwrap() > 60.0 && off_market(&r(800.0), &px).unwrap() > 99.0);
        assert_eq!(off_market(&r(1600.0), &[("0xusdc".to_string(), 1.0)].into_iter().collect()), None);
    }

    #[test]
    fn staking_takes_room() {
        assert_eq!((fitting(&[false; 7]), fitting(&[true; 6]), fitting(&[true, true, false, false, false])), (6, 4, 5));
    }

    #[test]
    fn every_pool_has_its_own_pot_and_stakes_come_last() {
        let r = |p: &str| [("pool".to_string(), json!(p))].into_iter().collect::<Map<_, _>>();
        let l = actions("0xusdc", &[(r("a"), "4".into(), true), (r("b"), "6".into(), true)]);
        assert_eq!(l.iter().map(|x| (x["do"].as_str().unwrap(), x["args"]["pot"].as_str().unwrap())).collect::<Vec<_>>(), [("balance", "1"), ("add_liquidity", "1"), ("balance", "2"), ("add_liquidity", "2"), ("manage_position", "1"), ("manage_position", "2")]);
        assert_eq!((&l[0]["args"]["funds"]["amount"], &l[2]["args"]["funds"]["amount"]), (&json!("4"), &json!("6")));
        assert_eq!((&l[4]["args"]["tokenId"], &l[5]["args"]["positionManager"]), (&json!("$2.tokenId"), &json!("$4.positionManager")));
    }

    #[test]
    fn the_report_tells_what_is_left() {
        let r = |p: &str| [("pool".to_string(), json!(p))].into_iter().collect::<Map<_, _>>();
        let mut l = actions("0xusdc", &[(r("a"), "40".into(), false), (r("b"), "60".into(), false)]);
        l[2]["args"]["stakeAsked"] = json!(true);
        let m = |x: &[(&str, i128)]| x.iter().map(|x| (x.0.to_string(), x.1)).collect::<IndexMap<_, _>>();
        let names = [("0xusdc".to_string(), ("USDC".to_string(), 6)), ("0xweth".into(), ("WETH".into(), 18))].into_iter().collect();
        let px: IndexMap<String, f64> = [("0xusdc".to_string(), 1.0), ("0xweth".into(), 2000.0)].into_iter().collect();
        let moved = [m(&[("0xusdc", -20_000_000), ("0xweth", 9_900_000_000_000_000)]), m(&[("0xusdc", -19_000_000), ("0xweth", -9_500_000_000_000_000)]), m(&[]), m(&[("0xusdc", -60_000_000)])];
        let v = report(&l, 0, &moved, &names, &px, &[]);
        assert_eq!(v["total"]["amount"], "100");
        let a = &v["pools"][0];
        assert_eq!((&a["sharePct"], &a["amountIn"]["amount"], &a["positionUsd"], &a["leftOverUsd"], &a["swapCostUsd"]), (&json!(40.0), &json!("40"), &json!(38.0), &json!(1.8), &json!(0.2)));
        assert_eq!(v["pools"][1]["leftOver"], json!([]));
        // A price BTB does not have is not known, never zero.
        let v = report(&l, 0, &moved, &names, &px.iter().filter(|x| x.0 == "0xusdc").map(|x| (x.0.clone(), *x.1)).collect(), &[]);
        assert!(v["pools"][0]["positionUsd"].is_null() && v["pools"][0]["swapCostUsd"].is_null() && v["pools"][1]["stakeNote"].is_string());
        // In a plan each split is told on its own, and money put into another recipe is no part of it.
        for x in l.iter_mut() { x["from"] = json!(0); }
        l.push(json!({ "do": "balance", "from": 4, "args": { "pot": "2.1", "funds": { "token": "0xusdc", "amount": "7" } } }));
        l.push(json!({ "do": "balance", "from": 5, "args": { "funds": { "token": "0xusdc", "amount": "9" } } }));
        let moved: Vec<_> = moved.into_iter().chain([m(&[]), m(&[])]).collect();
        assert_eq!(report(&l, 0, &moved, &names, &px, &[])["total"]["amount"], "100");
        assert_eq!(report(&l, 4, &moved, &names, &px, &[])["total"]["amount"], "7");
    }
}
