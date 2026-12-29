use super::*;
use std::io::Read;

const POOL: &str = "5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6";
const POSITION: &str = "JDqd7nm9djKuSC83vUdr172rUdgymP648DYey6xprWKS";
const OWNER: &str = "BbzpFKJLvermz4AnqPRfFkagbQbkoWSRENiiH4ASy3Jv";

/// The SOL-USDC pool (904 bytes), one position in it (8,120) and its two bin accounts (10,136 each), read at one moment.
fn real() -> (Pool, Pos, HashMap<i64, Vec<u8>>, Vec<u8>) {
    let mut d = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("fixtures/position.bin.gz")[..]).read_to_end(&mut d).unwrap();
    let mut p = decode_pool(POOL, &d[..904]).unwrap();
    p.dec = [9, 6];
    p.unit = [1e9, 1e6];
    p.prog = [crate::solana::TOKEN_PROGRAM, crate::solana::TOKEN_PROGRAM].map(String::from);
    let pos = decode_position(POSITION, &d[904..9024]).unwrap();
    let bins = [(-74, d[9024..19160].to_vec()), (-73, d[19160..29296].to_vec())].into();
    (p, pos, bins, d)
}

#[test]
fn addresses() {
    assert_eq!([array_of(-7027), array_of(-70), array_of(-1), array_of(0), array_of(70)], [-101, -1, -1, 0, 1]);
    assert_eq!([array_address(POOL, -74), array_address(POOL, -73)], ["CU8ZSJ7nxD3aqsk6mJYreN4gXWqnrw8jJtNM3yeBAejo", "2LvfMtyZrPNRMQ8CmmWSmZZYgk9idpCkFQjRhDnNShkh"]);
    assert_eq!(event_authority(), "D1ZN9Wj1fRSUQfCjhvnu1hqDMT7hzjzBBpi12nVniYD6");
    assert!(bitmap(POOL, -512 * 70, 511 * 70 + 69).is_none());
    assert!(bitmap(POOL, -512 * 70 - 1, 0).is_some() && bitmap(POOL, 0, 512 * 70).is_some());
}

#[test]
fn reads_a_real_pool_and_position() {
    let (p, pos, bins, d) = real();
    assert_eq!((p.step, p.open, p.mint[0].as_str(), p.mint[1].as_str()), (4, true, SOL_MINT, "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"));
    assert!((p.fee_pct - 0.04).abs() < 1e-9 && p.rewards.iter().all(|r| r.is_none()));
    assert!(p.price() > 50.0 && p.price() < 70.0, "{}", p.price());
    assert_eq!((pos.pool.as_str(), pos.owner.as_str(), pos.lo, pos.hi, pos.shares.len(), pos.lock), (POOL, OWNER, -5153, -5104, 50, 0));
    assert!(pos.fee_owner.is_none());
    // The same position collected in a dry run on Solana paid out exactly these amounts.
    let h = hold(&pos, &bins);
    assert_eq!(h.fee, [159_661_343.0, 20_658_810.0]);
    assert_eq!((h.amount[1], h.reward), (0.0, [0.0; 2]));
    assert!((h.amount[0] - 592_584_000.0).abs() < 1_000.0, "{:?}", h.amount);
    let r = row(&pos, &p, &h, &HashMap::from([(p.mint[0].clone(), "SOL".into())]), &HashMap::new());
    assert!(r["valueUsd"].is_null() && r["uncollectedFeesUsd"].is_null(), "no price is not zero dollars");
    assert_eq!((r["inRange"].as_bool(), r["closed"].as_bool()), (Some(false), Some(false)));
    // Wrong or short bytes are refused, never read as something else.
    assert!(decode_pool(POOL, &d[904..9024]).is_none() && decode_pool(POOL, &d[..900]).is_none() && decode_pool(POOL, &[]).is_none());
    assert!(decode_position(POSITION, &d[..904]).is_none() && decode_position(POSITION, &d[904..9000]).is_none());
    let mut bad = d[904..9024].to_vec();
    bad[7916..7920].copy_from_slice(&(-9000i32).to_le_bytes());
    assert!(decode_position(POSITION, &bad).is_none(), "upper bin below the lower one");
    let mut long = d[904..9024].to_vec();
    long[7916..7920].copy_from_slice(&(-5153 + 99i32).to_le_bytes());
    assert!(decode_position(POSITION, &long).is_none(), "100 bins need bytes for 30 more");
    long.extend(vec![0; 30 * 112]);
    assert_eq!(decode_position(POSITION, &long).unwrap().shares.len(), 100);
}

fn ask(l: &[(&str, Value)]) -> Map<String, Value> {
    l.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

#[test]
fn ranges_become_bins() {
    let mut p = real().0;
    p.step = 20;
    p.active = 100;
    let ok = |l: &[(&str, Value)]| bins_of(&ask(l), &p).map(|(a, b, ..)| (a - 100, b - 100));
    assert_eq!(ok(&[]).unwrap(), (-26, 24));
    assert_eq!(ok(&[("rangePct", json!(10))]).unwrap(), (-53, 48));
    assert_eq!(ok(&[("rangePct", json!(5)), ("oneSide", json!("above"))]).unwrap(), (1, 24));
    assert_eq!(ok(&[("rangePct", json!(5)), ("oneSide", json!("below"))]).unwrap(), (-26, -1));
    assert_eq!(ok(&[("rangeTicks", json!(1))]).unwrap(), (0, 0));
    assert_eq!(ok(&[("rangeTicks", json!(4))]).unwrap(), (-1, 2));
    let (lo, hi) = (p.price_at(90), p.price_at(110));
    assert_eq!(ok(&[("minPrice", json!(lo)), ("maxPrice", json!(hi))]).unwrap(), (-10, 10));
    assert_eq!(ok(&[("rangePct", json!(p.widest_pct()))]).map(|(a, b)| b - a + 1 <= MAX_BINS), Ok(true));
    // A pool with steps too small for 5% opens with the widest there is.
    let mut fine = p.clone();
    fine.step = 1;
    let (a, b, ..) = bins_of(&ask(&[]), &fine).unwrap();
    assert!(b - a + 1 <= MAX_BINS && fine.widest_pct() == 0.7, "{}", fine.widest_pct());
    for (l, says) in [
        (vec![("rangePct", json!(0))], "no full range"), (vec![("rangePct", Value::Null)], "no full range"), (vec![("rangePct", json!(30))], "at most 161"), (vec![("rangePct", json!(-5))], "above zero"),
        (vec![("rangePct", json!("x"))], "above zero"), (vec![("rangePct", json!(100))], "at most 161"), (vec![("minPrice", json!(5))], "both"), (vec![("minPrice", json!(9)), ("maxPrice", json!(5))], "both"),
        (vec![("oneSide", json!("left"))], "oneSide"), (vec![("rangeTicks", json!(5000))], "1 to 1000"),
    ] {
        assert!(bins_of(&ask(&l), &p).unwrap_err().contains(says), "{l:?}");
    }
    p.max_bin = 110;
    assert!(bins_of(&ask(&[]), &p).unwrap_err().contains("edge"));
}

#[test]
fn even_value_in_every_bin() {
    let (p, ..) = real();
    let a = p.active;
    // The price's bin holds only the second token: a side below and that bin take only that one.
    let now = Bin { x: 0, y: 500, ..Default::default() };
    let [x, y] = spread(&p, a - 2, a + 1, now, 1, 3_000.0).unwrap();
    assert!((y - 3_000.0).abs() < 1e-9 && (x * p.raw(a + 1) - 1_000.0).abs() < 1e-6, "three bins of y, one of x, each worth the same");
    // An empty bin is filled half and half by value.
    let [x, y] = spread(&p, a, a, Bin::default(), 1, 100.0).unwrap();
    assert!((x * p.raw(a) - 100.0).abs() < 1e-6 && y == 100.0);
    // A range on one side takes nothing of the other, and cannot be sized by it.
    assert_eq!(spread(&p, a + 1, a + 9, now, 0, 7.0).unwrap()[1], 0.0);
    assert!(spread(&p, a + 1, a + 9, now, 1, 7.0).is_none() && spread(&p, a, a, now, 0, 7.0).is_none() && spread(&p, a, a, now, 1, 0.0).is_none());
}

#[test]
fn slippage_is_bounded_in_bins() {
    assert_eq!([bins_of_slippage(100, 4), bins_of_slippage(100, 20), bins_of_slippage(100, 80), bins_of_slippage(1, 100), bins_of_slippage(50, 20)], [25, 5, 2, 1, 3]);
}

#[test]
fn instructions_match_the_interface() {
    let (p, pos, ..) = real();
    let w = OWNER;
    let d = deposit_ix(w, POSITION, &p, -7050, -7000, [5, 6], 25, 3);
    assert_eq!(d.data[..8], [3, 221, 149, 218, 111, 141, 118, 213]);
    // Tag, two amounts, four bins numbers, the kind, 64 bytes of parameters, an empty list.
    assert_eq!((d.data.len(), d.accounts.len(), d.data[40]), (8 + 16 + 16 + 1 + 64 + 4, 14 + 2, 3));
    let r = remove_ix(w, POSITION, &p, pos.lo, pos.hi, 5_000);
    assert_eq!((r.data[..8].to_vec(), r.data.len(), r.accounts.len()), (vec![204, 2, 195, 145, 53, 145, 145, 205], 8 + 8 + 2 + 4, 15 + 2));
    let c = claim_ix(w, POSITION, &p, pos.lo, pos.hi);
    assert_eq!((c.data[..8].to_vec(), c.accounts.len()), (vec![112, 191, 101, 171, 28, 144, 127, 187], 14 + 2));
    let x = reward_ix(w, POSITION, &p, 1, &[p.mint[1].clone(), p.reserve[1].clone(), p.prog[1].clone()], pos.lo, pos.hi);
    assert_eq!((x.data[..8].to_vec(), x.data[8], x.accounts.len()), (vec![190, 3, 127, 119, 178, 87, 157, 183], 1, 10 + 2));
    assert_eq!(close_ix(w, POSITION).data, [59, 124, 212, 118, 91, 152, 110, 157]);
}

#[test]
fn long_positions_go_in_parts() {
    let (_, mut pos, ..) = real();
    assert_eq!(parts(&pos, true), [(-5153, -5104)]);
    let one = Share { liquidity: 1, ..Default::default() };
    pos.shares = vec![one; 300];
    pos.hi = pos.lo + 299;
    let l = parts(&pos, true);
    assert_eq!((l.len(), l[0].0, l[2].1), (3, pos.lo, pos.hi));
    assert!(l.windows(2).all(|w| w[0].1 + 1 == w[1].0) && l.iter().all(|(a, b)| b - a < MAX_OUT));
    // Empty ends are left out; fees kept from before still count when everything is collected.
    pos.shares = vec![Share::default(); 300];
    assert!(parts(&pos, true).is_empty() && parts(&pos, false).is_empty());
    pos.shares[299].fee_kept = [5, 0];
    assert_eq!((parts(&pos, true).len(), parts(&pos, false)), (0, vec![(pos.hi, pos.hi)]));
}
