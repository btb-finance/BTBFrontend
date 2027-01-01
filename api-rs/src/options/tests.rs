use super::*;

const W: &str = "0xbbbbbbbbbb9cc5e90e3b3af64bdaf62c37eeffcb";
const O: &str = "0x14d58b98a9aad8e048c805dd84a253a830fc64c4";
const ONE: u128 = 1_000_000_000_000_000_000;
/// While the saved quote was good.
const THEN: i64 = 1798719340;

/// A firm quote as the venue sent it on 2026-12-31 for one WETH.
fn quote() -> Value {
    serde_json::from_str(include_str!("quote_fixture.json")).unwrap()
}
/// The same quote with one word of its call changed.
fn with(i: usize, word: &str) -> Value {
    let mut q = quote();
    let mut d = q["tx"]["data"].as_str().unwrap().to_string();
    d.replace_range(10 + i * 64..74 + i * 64, &format!("{word:0>64}"));
    q["tx"]["data"] = json!(d);
    q
}

#[test]
fn addresses_are_whole() {
    for a in [FACTORY, FACTORY_OLD, SETTLEMENT, USDC_BASE] { assert!(crate::launchpads::is_addr(a) && a == a.to_lowercase(), "{a}"); }
    assert_eq!(crate::launchpads::selector("addPermissions(address,uint256)").trim_start_matches("0x"), "a2b18e84");
}

#[test]
fn a_real_quote_is_read() {
    let f = check_quote(&quote(), W, O, ONE, THEN).unwrap();
    assert_eq!((f.premium, f.expiry), (9_835_365, 1798719389));
    // The wallet may be written in any case.
    assert!(check_quote(&quote(), &W.to_uppercase().replace("0X", "0x"), O, ONE, THEN).is_ok());
}

#[test]
fn a_quote_that_differs_anywhere_is_refused() {
    let no = |q: &Value, what: &str| { let e = check_quote(q, W, O, ONE, THEN).unwrap_err(); assert!(e.contains(what), "{e} / {what}"); };
    let other = "9ed69b738c0247b09f22d3adefa0f609103a7e65";
    no(&with(1, other), "wallet");
    no(&with(8, other), "who is paid");
    no(&with(4, other), "option");
    no(&with(5, other), "coin paid");
    no(&with(6, "de0b6b3a7640001"), "size");
    no(&with(12, "1"), "size");
    no(&with(7, "1"), "premium");
    no(&with(7, "0"), "premium");
    no(&with(9, "1"), "commands");
    no(&with(10, "1"), "commands");
    no(&with(11, "1c0"), "signature");
    no(&with(0, &"f".repeat(64)), "time");
    let mut q = quote();
    q["tx"]["to"] = json!(FACTORY);
    no(&q, "contract");
    let mut q = quote();
    q["tx"]["value"] = json!("1");
    no(&q, "coin sent");
    let mut q = quote();
    q["premium"] = json!("99999999");
    no(&q, "premium");
    let mut q = quote();
    q["tx"]["data"] = json!("0xa9059cbb");
    no(&q, "function");
    no(&json!({}), "contract");
    // Another size or wallet than the quote was made for, and a quote past its minute.
    assert!(check_quote(&quote(), W, O, ONE * 2, THEN).is_err() && check_quote(&quote(), O, O, ONE, THEN).is_err());
    assert!(check_quote(&quote(), W, O, ONE, 1798719389).unwrap_err().contains("ran out"));
}

#[test]
fn a_dry_run_must_move_the_sale_and_nothing_else() {
    let (weth, rec) = ("0x4200000000000000000000000000000000000006", "0x5603a3300365044bc14614627aad833a4794e1ca");
    let ok = vec![(weth.to_string(), -5i128), (USDC_BASE.to_string(), 7), (rec.to_string(), 5), (O.to_string(), 0)];
    assert!(sale_moved(&ok, weth, rec, 5, 7));
    let mut more = ok.clone();
    more.push((FACTORY.into(), -1));
    assert!(!sale_moved(&more, weth, rec, 5, 7) && !sale_moved(&ok, weth, rec, 5, 8) && !sale_moved(&ok[..2], weth, rec, 5, 7) && !sale_moved(&[], weth, rec, 5, 7));
    // A put locks the coin the premium is paid in.
    assert!(sale_moved(&[(USDC_BASE.into(), -93), (rec.into(), 100)], USDC_BASE, rec, 100, 7));
}

fn opt(put: bool) -> Opt {
    let (c, d) = (("WETH", 18, "0x4200000000000000000000000000000000000006"), ("USDC", 6, USDC_BASE));
    let (l, s) = if put { (d, c) } else { (c, d) };
    parse(&json!({ "instrument": O, "receipt": "0x5603a3300365044bc14614627aad833a4794e1ca", "symbol": "OPTE", "underlying": c.2, "collateral": l.2, "collateralSymbol": l.0, "settlementSymbol": s.0,
        "decimals": l.1, "collateralDecimals": l.1, "settlementDecimals": s.1, "optionType": if put { "put" } else { "call" }, "strike": "2000", "expiration": 1000, "exerciseDeadline": 4600, "canSell": true, "maxUnderlyingAmount": "952380952380952000000" })).unwrap()
}

#[test]
fn a_list_row_is_read_and_a_broken_one_is_left_out() {
    let (c, p) = (opt(false), opt(true));
    assert_eq!((c.under_symbol.as_str(), c.locked_symbol.as_str(), c.dec), ("WETH", "WETH", 18));
    assert_eq!((p.under_symbol.as_str(), p.locked_symbol.as_str(), p.dec, p.under_dec), ("WETH", "USDC", 6, 18));
    assert!((p.max.unwrap() - 952.38).abs() < 0.01);
    assert!(parse(&json!({})).is_none() && parse(&json!({ "optionType": "swap" })).is_none());
}

#[test]
fn a_sold_option_is_worth_its_collateral_less_the_option() {
    let w = sold_worth(&opt(false), 2.0, 0.0, Some(1900.0), Some(50.0), 10);
    assert_eq!(w.usd, Some(3700.0));
    // No list price: what exercise would take. No spot: not known, never zero.
    assert_eq!(sold_worth(&opt(false), 2.0, 0.0, Some(2100.0), None, 10).usd, Some(4000.0));
    assert_eq!(sold_worth(&opt(false), 2.0, 0.0, None, Some(50.0), 10).usd, None);
    // A put of 4,000 dollars at 2,000 is two coins.
    assert_eq!(sold_worth(&opt(true), 4000.0, 0.0, Some(1900.0), None, 10).usd, Some(3800.0));
    assert_eq!(sold_worth(&opt(true), 4000.0, 0.0, Some(1900.0), Some(150.0), 10).usd, Some(3700.0));
}

#[test]
fn after_the_end_what_buyers_paid_comes_first() {
    let w = sold_worth(&opt(false), 2.0, 0.5, Some(3000.0), None, 5000);
    assert_eq!((w.paid, w.left, w.usd), (1000.0, 1.5, Some(5500.0)));
    // All exercised: dollars only, so no price is needed.
    assert_eq!(sold_worth(&opt(false), 2.0, 9.0, None, None, 5000).usd, Some(4000.0));
    let p = sold_worth(&opt(true), 4000.0, 1000.0, Some(1000.0), None, 5000);
    assert_eq!((p.paid, p.left, p.usd), (0.5, 3000.0, Some(3500.0)));
    assert!(sold_worth(&opt(false), 1.0, 0.0, Some(1.0), None, 2000).how.contains("still open"));
}

#[test]
fn chains_come_from_the_projects_list() {
    let v = read_venues(&json!({ "chains": [{ "chainId": 8453, "segment": "base", "source": "maker", "canSign": true }, { "chainId": 1, "segment": "ethereum", "source": "bebop", "canSign": null }, { "chainId": 5, "segment": "../x" }] }));
    assert_eq!(v.iter().map(|v| (v.chain, v.firm)).collect::<Vec<_>>(), [(8453, true), (1, false)]);
}

#[test]
fn prices_are_marked_unknown_when_absent() {
    let p = read_prices(&json!({ "spot": 1636.26, "computedAt": 5, "expiries": [{ "instruments": [{ "instrument": O, "pricingStatus": "available", "pricing": { "netPremiumUsd": 1.35, "sellToOpenApr": 0.0243, "impliedItmProbability": 0.19 } }, { "instrument": W, "pricingStatus": "near_expiry", "pricing": null }] }] })).unwrap();
    assert!((p.by[O].yearly.unwrap() - 2.43).abs() < 1e-9 && p.by[O].mark.is_none() && p.by[W].net.is_none());
    let v = Venue { chain: 1, slug: "ethereum".into(), base: GREEK, firm: false };
    let mut o = opt(false);
    o.option = W.into();
    let x = row(&v, &o, Some(&p), 0);
    assert!(x["indicativePremiumUsd"].is_null() && x["priceStatus"] == "near_expiry" && x["restricted"].is_null());
    o.underlying = "0xb20000000000000000000016e38fd364d271ba28".into();
    assert!(row(&v, &o, None, 0)["restricted"].is_string());
}

#[test]
fn a_lower_premium_asks_again() {
    assert!(fell(1_000_000, 995_000).is_none() && fell(1_000_000, 1_200_000).is_none() && fell(1_000_000, 980_000).unwrap().contains("0.98"));
}

#[test]
fn a_refusal_by_place_is_said_plainly() {
    assert!(refusal(451, &json!({})).contains("United States"));
    assert!(refusal(409, &json!({ "error": { "code": "InactiveInstrument" } })).contains("does not buy"));
}

/// Reads and builds against the real venue and a public node; the wallet is a contract that holds a lot of WETH and USDC.
#[tokio::test]
#[ignore = "asks the venue and public nodes"]
async fn sells_and_reads_live() {
    let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
    crate::rpcpool::rank(&http).await;
    let t = terms(&http, O).await.ok().unwrap();
    assert!((t.strike - 1800.0).abs() < 1e-6 && !t.put && t.symbol == "WETH" && t.other == USDC_BASE);
    assert!(terms(&http, USDC_BASE).await.is_err());
    for (w, chain) in [("0xc5531177169b4576553df6d4b4e176d0d7c3c826", BASE), ("0xb8e14505cbb275f4e1f5b27c0bc79f94fa35722a", BASE)] {
        let (rows, gaps, _) = read(&http, w, Some(&HashSet::from([chain])), Duration::from_secs(90)).await;
        println!("{w} {gaps:?} {}", serde_json::to_string_pretty(&rows).unwrap());
    }
}
