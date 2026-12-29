use super::*;
use std::io::Read;

const POOL: &str = "Ft8FD9gg1TdawhWijNzdkpYTiVL8ETfY6gAwS24bwYio";
const NFT: &str = "H27nxKsSN6knbYa647UWyJDtHYaYGLiEjKuoiDCXoeoA";

/// A SOL-USDC pool of DAMM v2 (1,112 bytes) with one position (408), a Raydium pool (1,544) with one of its positions
/// (281), read at one moment.
fn bytes() -> Vec<u8> {
    let mut d = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("fixtures/positions.bin.gz")[..]).read_to_end(&mut d).unwrap();
    d
}

fn real() -> (Pool, Pos) {
    let d = bytes();
    let mut p = decode_pool(POOL, &d[..1112]).unwrap();
    p.dec = [9, 6];
    (p, decode_position(&d[1112..1520]).unwrap())
}

#[test]
fn reads_a_real_pool_and_position() {
    let (p, pos) = real();
    assert_eq!((p.mint[0].as_str(), p.mint[1].as_str(), p.open, p.compounds), (SOL_MINT, "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", true, false));
    assert!((p.price() - 60.1765).abs() < 0.001 && p.all_prices() && p.rewards.iter().all(|r| r.is_none()));
    assert_eq!((pos.pool.as_str(), pos.nft.as_str(), pos.liquidity), (POOL, NFT, [10554597145418673780584620139, 0, 0]));
    assert_eq!(position_address(NFT), "3CcNqpPJdeKtMCHfKsGdpA7XSMHgQbGdyrLiS5jP3EtX");
    // A dry run of closing this position minutes before paid 2.33334 SOL and 140.30 USDC next to 33.8786 USDC of fees.
    let h = p.worth(pos.all());
    assert!((h[0] / 1e9 - 2.33243).abs() < 1e-4 && (h[1] / 1e6 - 140.357).abs() < 1e-3, "{h:?}");
    assert_eq!(pos.fees(&p), [0.0, 33_878_698.0]);
    let r = row(&pos, &p, "w", &HashMap::new(), &HashMap::new());
    assert!(r["valueUsd"].is_null() && r["uncollectedFeesUsd"].is_null(), "no price is not zero dollars");
    assert!(r["lockedPct"].is_null() && r["closed"] == false);
}

#[test]
fn wrong_bytes_are_refused() {
    let d = bytes();
    assert!(decode_pool(POOL, &[]).is_none() && decode_pool(POOL, &d[..1111]).is_none() && decode_pool(POOL, &d[1112..]).is_none());
    assert!(decode_position(&d[..408]).is_none() && decode_position(&d[1112..1500]).is_none() && decode_position(&[]).is_none());
    let mut zero = d[..1112].to_vec();
    zero[456..472].fill(0);
    assert!(decode_pool(POOL, &zero).is_none(), "a price of zero");
}

#[test]
fn liquidity_never_takes_more_than_asked() {
    let (p, _) = real();
    for side in 0..2 {
        let l = p.liquidity_of(side, 1e8).unwrap();
        let w = p.worth(l)[side];
        assert!(w <= 1e8 + 1.0 && w > 1e8 - 2.0, "{w}");
    }
    assert!(p.liquidity_of(0, 0.0).is_none() && p.liquidity_of(1, 1e40).is_none());
    // Above its range a pool holds only the second token.
    let above = Pool { now: p.hi, ..p.clone() };
    assert!(above.liquidity_of(0, 1e9).is_none() && above.liquidity_of(1, 1e9).is_some());
    // Fees that go back into the pool: a share of what it holds.
    let own = Pool { compounds: true, holds: [1000.0, 500.0], liquidity: 100, ..p };
    assert_eq!(own.worth(25), [250.0, 125.0]);
}

#[test]
fn a_locked_part_counts_as_value_not_as_free() {
    let (p, mut pos) = real();
    pos.liquidity[2] = pos.liquidity[0];
    let r = row(&pos, &p, "w", &HashMap::new(), &HashMap::new());
    assert_eq!(r["lockedPct"], 50.0);
    assert_eq!(cut(pos.liquidity[0], 1.0) * 2, pos.all());
}
