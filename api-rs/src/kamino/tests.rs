use super::*;
use std::io::Read;

const OWNER: &str = "De9FHJjU74952KQHKKx3qA9eZXLMYU86pAQqAYVFNC3k";

/// Accounts of Kamino's main market as a dry run on Solana left them: the market, a loan in no group with its three
/// reserves, and one in an efficiency group with its two. A line of names and sizes, then the bytes.
fn real() -> Vec<(String, Vec<u8>)> {
    let mut d = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("fixtures/loans.bin.gz")[..]).read_to_end(&mut d).unwrap();
    let end = d.iter().position(|b| *b == b'\n').unwrap();
    let list: Vec<(String, usize)> = serde_json::from_slice(&d[..end]).unwrap();
    let mut at = end + 1;
    list.into_iter().map(|(k, n)| { at += n; (k, d[at - n..at].to_vec()) }).collect()
}

fn reserves(l: &[(String, Vec<u8>)]) -> HashMap<String, Reserve> {
    l.iter().map(|(k, d)| (k.clone(), decode_reserve(k, d).unwrap())).collect()
}

fn close(a: f64, b: f64, share: f64) {
    assert!((a - b).abs() <= b.abs() * share, "{a} is not {b}");
}

#[test]
fn reads_real_reserves() {
    let all = real();
    let r = reserves(&all[2..5]);
    let usdc = &r["D6q6wuQSrifJKZYpR1M8R4YawnLDtDsMmWM1NbBmgJ59"];
    assert_eq!((usdc.symbol().as_str(), usdc.mint.as_str(), usdc.dec, usdc.status, usdc.ltv, usdc.liq, usdc.borrow_factor), ("USDC", "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 6, 0, 0.8, 0.9, 1.0));
    close(usdc.price, 1.0, 0.01);
    assert!(usdc.per_receipt() > 1.0 && usdc.per_receipt() < 2.0, "{}", usdc.per_receipt());
    let sol = &r["d4A2prbA2whesmvHaL88BH6Ewn5N4bTSU2Ze8P6Bc4Q"];
    assert_eq!((sol.symbol().as_str(), sol.mint.as_str(), sol.dec, sol.ltv, sol.liq, sol.borrow_factor), ("SOL", SOL_MINT, 9, 0.74, 0.8, 1.25));
    for r in [usdc, sol] {
        let (lend, borrow) = r.rates();
        assert!(lend > 0.0 && lend < borrow && borrow < 100.0, "{lend} {borrow}");
    }
    // The oldest reserves keep their tokens at an address of their own.
    assert_ne!(usdc.vault, pda(&[b"reserve_liq_supply", &key(&usdc.id)], KLEND));
    let m = decode_market(&all[0].1).unwrap();
    assert!(!m.stopped && !m.no_borrow && !m.name.is_empty());
}

/// Kamino writes its own sums into the loan: ours must be the same.
#[test]
fn health_is_what_the_program_counts() {
    let all = real();
    let market = decode_market(&all[0].1).unwrap();
    let theirs = |d: &[u8], o: usize| frac(d, o).unwrap();
    let (d, r) = (&all[1].1, reserves(&all[2..5]));
    let o = decode_obligation(&all[1].0, d).unwrap();
    assert_eq!((o.owner.as_str(), o.market.as_str(), o.tag, o.group, o.lent.len(), o.owed.len()), (OWNER, MAIN, 0, 0, 2, 1));
    assert_eq!(o.id, obligation_address(OWNER, MAIN));
    let s = standing(&o, &r, group_of(&o, &market)).unwrap();
    close(s.lent, theirs(d, 1192), 1e-6);
    close(s.allowed, theirs(d, 2240), 1e-6);
    close(s.line, theirs(d, 2256), 1e-6);
    // The debt it wrote down is from just before the borrow of 10 USDC.
    close(s.counted, theirs(d, 2208) + if theirs(d, 2208) < s.counted - 5.0 { 10.0 } else { 0.0 }, 1e-4);
    close(s.health().unwrap(), 1.54, 0.01);

    // In an efficiency group the group's limits count, and no token weighs more than its value.
    let (d, r) = (&all[5].1, reserves(&all[6..8]));
    let o = decode_obligation(&all[5].0, d).unwrap();
    assert_eq!(o.group, 2);
    let s = standing(&o, &r, group_of(&o, &market)).unwrap();
    close(s.lent, theirs(d, 1192), 1e-6);
    close(s.allowed, theirs(d, 2240), 1e-6);
    close(s.line, theirs(d, 2256), 1e-6);
    close(s.counted, s.owed, 1e-12);
    close(s.owed, theirs(d, 2224), 1e-4);
    close(s.health().unwrap(), 1.08, 0.01);

    // One reserve not read: no number at all, never a smaller one.
    let mut part = r.clone();
    part.remove(&o.owed[0].0);
    assert!(standing(&o, &part, None).is_none());
    let mut old = r.clone();
    old.get_mut(&o.lent[0].0).unwrap().price = 0.0;
    assert!(standing(&o, &old, None).is_none());
    let row = loan_row(&o, &old, Some(&market));
    assert!(row["healthFactor"].is_null() && row["suppliedUsd"].is_null() && row["supplied"][0]["usd"].is_null());
}

#[test]
fn wrong_bytes_are_no_account() {
    let all = real();
    assert!(decode_reserve("x", &all[1].1).is_none() && decode_obligation("x", &all[2].1).is_none() && decode_market(&all[1].1).is_none());
    assert!(decode_reserve("x", &all[2].1[..8_000]).is_none() && decode_obligation("x", &[]).is_none() && decode_market(&[]).is_none());
}

#[test]
fn amounts() {
    let a = |v: Value| { let mut m = Map::new(); m.insert("amount".into(), v); amount_of(&m, "amount", 6) };
    assert_eq!(a(json!("12.5")), Ok(Some(12_500_000)));
    assert_eq!(a(json!(3)), Ok(Some(3_000_000)));
    assert_eq!(a(json!("max")), Ok(None));
    for bad in ["0", "-1", "1e9", "", ".", "1.2.3", "0.0000001", "ten", "99999999999999999999"] {
        assert!(a(json!(bad)).is_err(), "{bad}");
    }
}

#[test]
fn finds_reserves() {
    let mut l: Vec<Reserve> = reserves(&real()[2..5]).into_values().collect();
    let mut term = l.iter().find(|r| r.name == "USDC").unwrap().clone();
    (term.id, term.status) = ("hidden".into(), 2);
    l.insert(0, term);
    assert_eq!(find(&l, "usdc").unwrap().id, "D6q6wuQSrifJKZYpR1M8R4YawnLDtDsMmWM1NbBmgJ59");
    assert_eq!(find(&l, "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v").unwrap().status, 0);
    assert_eq!(find(&l, "wSOL").unwrap().mint, SOL_MINT);
    assert!(find(&l, "NOPE").unwrap_err().contains("no NOPE"));
}

#[test]
fn each_move_refreshes_the_whole_loan_first() {
    let all = real();
    let r = reserves(&all[2..5]);
    let o = decode_obligation(&all[1].0, &all[1].1).unwrap();
    let usdc = &r["D6q6wuQSrifJKZYpR1M8R4YawnLDtDsMmWM1NbBmgJ59"];
    let l = refresh(&o, &r, &[usdc]).unwrap();
    // Three reserves, each once, then the loan with all three.
    assert_eq!(l.len(), 4);
    assert!(l[..3].iter().all(|x| x.data == disc("refresh_reserve") && x.accounts.len() == 6));
    assert_eq!((l[3].data.clone(), l[3].accounts.len()), (disc("refresh_obligation"), 5));
    let mut part = r.clone();
    part.remove(&o.lent[0].0);
    assert!(refresh(&o, &part, &[usdc]).is_err());
    // Lending and borrowing count in different farms; the borrower signs, and the collateral follows a borrow.
    for (act, n) in [(Act::Lend, 17), (Act::Withdraw, 17), (Act::Borrow, 15 + 2), (Act::Repay, 13 + 2)] {
        let x = act_ix(act, OWNER, &o, usdc, 7);
        assert_eq!((x.accounts.len(), x.accounts[0].key.as_str(), x.accounts[0].signer, &x.data[8..]), (n, OWNER, true, &7u64.to_le_bytes()[..]), "{act:?}");
        assert_eq!(x.accounts.iter().filter(|a| a.signer).count(), 1);
    }
}

#[test]
fn health_in_words() {
    let s = Standing { lent: 100.0, owed: 40.0, counted: 50.0, allowed: 74.0, line: 80.0 };
    let j = s.json();
    assert_eq!((j["healthFactor"].as_f64(), j["collateralDropToLiquidationPct"].as_f64(), j["canBorrowMoreUsd"].as_f64()), (Some(1.6), Some(37.5), Some(24.0)));
    assert!(Standing::default().json()["healthFactor"].is_null());
    let loan = json!({ "canBuild": true, "position": "p", "supplied": [{ "symbol": "SOL", "address": SOL_MINT, "amount": 1.0, "usd": 60.0 }] });
    let l = receipts(&loan);
    assert_eq!((l.len(), l[0]["usd"].is_null(), l[0]["underlying"]["address"].as_str()), (1, true, Some(SOL_MINT)));
    assert!(receipts(&json!({ "canBuild": false, "supplied": loan["supplied"] })).is_empty());
}
