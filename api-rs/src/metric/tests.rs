use super::*;

/// The WETH/USDC pool on Base at one block, with what Metric's own SDK planned for it at the same block.
fn fixture() -> (Pool, W, Value) {
    let v: Value = serde_json::from_str(include_str!("base_weth_usdc.json")).unwrap();
    let b = |k: &str| unhex(v[k].as_str().unwrap());
    let mut p = decode(8453, "0xadfBb8ce464997eB3d432e7f1aDEA4c8E3b0f621", &b("immutables"), &b("slot0"), &[]).unwrap();
    fill(&mut p, &b("states"), &b("shares")).unwrap();
    (p.sym, p.dec) = (["WETH".into(), "USDC".into()], [18, 6]);
    let price = W::from_str_radix(v["price"].as_str().unwrap(), 10).unwrap();
    (p, price, v)
}
fn args(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

#[test]
fn reads_the_pool_from_real_bytes() {
    let (p, price, _) = fixture();
    assert_eq!((p.low, p.high(), p.bins.len()), (-40, 39, 80));
    assert_eq!(p.token[0], "0x4200000000000000000000000000000000000006");
    assert!(!p.paused && p.takes(p.cur + 1) == [true, false] && p.takes(p.cur - 1) == [false, true]);
    let x = price_of(&p, price);
    assert!((500.0..10_000.0).contains(&x), "{x}");
    // Neighbours touch, and the price is inside the current bin.
    assert!((p.edges(3).1 - p.edges(4).0).abs() < 1e-12 && (p.edges(-9).1 - p.edges(-8).0).abs() < 1e-12);
    let (lo, hi) = p.edges(p.cur);
    assert!(lo <= p.here() && p.here() <= hi && p.widest_pct() > 0.0);
}

#[test]
fn plans_the_same_deposit_as_metrics_sdk() {
    let (p, price, v) = fixture();
    for plan in v["plans"].as_array().unwrap() {
        let bins: Vec<i32> = plan["bins"].as_array().unwrap().iter().map(|b| b.as_i64().unwrap() as i32).collect();
        let (shares, need) = spread(&p, &bins, price, plan["side"].as_u64().unwrap() as usize, W::from_str_radix(plan["per"].as_str().unwrap(), 10).unwrap()).unwrap();
        let theirs: Vec<W> = plan["shares"].as_array().unwrap().iter().map(|x| W::from_str_radix(x.as_str().unwrap(), 10).unwrap()).collect();
        // The SDK rounds the value of a bin to whole units of the other token first (USDC has only 6 decimals), we do not.
        for (a, b) in shares.iter().zip(&theirs) {
            assert!(a.abs_diff(*b) <= *b / w(1_000_000), "{bins:?}: {a} and {b}");
        }
        for k in 0..2 {
            let t = W::from_str_radix(plan["need"][k].as_str().unwrap(), 10).unwrap();
            assert!(need[k].abs_diff(t) <= t / w(1_000_000) + w(bins.len() as u128), "{bins:?} token{k}: {} and {t}", need[k]);
        }
        let ends = bounds(&p, 500);
        let their_shares = theirs;
        let theirs = &plan["bounds"];
        assert_eq!((ends[0].0 as i64, ends[1].0 as i64), (theirs[0].as_i64().unwrap(), theirs[2].as_i64().unwrap()));
        for (e, i) in ends.iter().zip([1, 3]) {
            assert!(e.1.abs_diff(W::from_str_radix(theirs[i].as_str().unwrap(), 10).unwrap()) <= w(1));
        }
        if let Some(remove) = plan["remove"].as_str() {
            let mine = calldata("removeLiquidity(address,uint80,(int256[],uint256[]),bytes)", &[T::Addr("0x66785681718679b233246bd4423f741fb313db7e".into()), T::U(12345), delta(&bins, &their_shares), T::Bytes(vec![])]);
            assert_eq!(mine.to_lowercase(), remove.to_lowercase());
            let max = [small(W::from_str_radix(plan["need"][0].as_str().unwrap(), 10).unwrap()), small(W::from_str_radix(plan["need"][1].as_str().unwrap(), 10).unwrap())];
            let ends = [(theirs[0].as_i64().unwrap() as i32, W::from_str_radix(theirs[1].as_str().unwrap(), 10).unwrap()), (theirs[2].as_i64().unwrap() as i32, W::from_str_radix(theirs[3].as_str().unwrap(), 10).unwrap())];
            assert_eq!(add_call(&p.id, 12345, &bins, &their_shares, max, ends).to_lowercase(), plan["add"].as_str().unwrap().to_lowercase());
        }
    }
}

#[test]
fn chooses_bins_and_refuses_wrong_ranges() {
    let (p, price, _) = fixture();
    let now = price_of(&p, price);
    let pick = |v: Value| choose(&args(v), &p, now).map(|x| x.0);
    assert_eq!(pick(json!({ "rangePct": null })).unwrap().len(), p.bins.iter().filter(|b| b.width > 0).count());
    assert_eq!(pick(json!({ "rangeTicks": 1 })).unwrap(), vec![p.cur]);
    assert_eq!(pick(json!({ "rangeTicks": 3 })).unwrap(), vec![p.cur - 1, p.cur, p.cur + 1]);
    let narrow = pick(json!({ "rangePct": 0.1 })).unwrap();
    assert!(narrow.contains(&p.cur) && narrow.len() < pick(json!({ "rangePct": 0.5 })).unwrap().len());
    assert!(pick(json!({ "rangePct": 0.2, "oneSide": "above" })).unwrap().iter().all(|i| *i > p.cur));
    assert!(pick(json!({ "rangePct": 0.2, "oneSide": "below" })).unwrap().iter().all(|i| *i < p.cur));
    assert_eq!(pick(json!({ "rangePct": 0.001, "oneSide": "above" })).unwrap(), vec![p.cur + 1]);
    assert!(pick(json!({ "minPrice": now * 0.999, "maxPrice": now * 1.001 })).unwrap().contains(&p.cur));
    for bad in [json!({ "oneSide": "left" }), json!({ "minPrice": 5 }), json!({ "minPrice": 9, "maxPrice": 5 }), json!({ "minPrice": now * 3.0, "maxPrice": now * 4.0 })] {
        assert!(pick(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn takes_out_a_part_and_never_leaves_dust() {
    let (mut p, ..) = fixture();
    p.least = w(100);
    let held = [(0, w(1000)), (1, w(150)), (2, w(90))];
    assert_eq!(portion(&p, &held, 100.0), held.to_vec());
    // Half of 150 leaves less than the least, so that bin is emptied.
    assert_eq!(portion(&p, &held, 50.0), vec![(0, w(500)), (1, w(150)), (2, w(90))]);
    assert!(portion(&p, &[], 50.0).is_empty());
}

#[test]
fn refuses_what_is_not_a_metric_pool() {
    let v = fixture().2;
    let b = |k: &str| unhex(v[k].as_str().unwrap());
    let mut other = b("immutables");
    other[31] ^= 1;
    assert!(decode(8453, "0x1", &other, &b("slot0"), &[]).is_err());
    assert!(decode(8453, "0x1", &[], &[], &[]).is_err());
    let mut p = fixture().0;
    assert!(fill(&mut p, &b("states")[..640], &b("shares")).is_err());
    assert!(spread(&p, &[0], W::ZERO, 0, w(5)).is_err() && spread(&p, &[0], w(1) << 64, 0, W::ZERO).is_err());
}
