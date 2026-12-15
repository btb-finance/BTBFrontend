//! A counter that goes up whenever a market feed or indexer stores fresh data (Llama yields and lend/borrow, Morpho,
//! Pendle, Merkl, the Aave/Morpho/Llama indexers). Finished answers built on those feeds stay good while it is unchanged.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static GEN: AtomicU64 = AtomicU64::new(1);

pub fn bump() {
    GEN.fetch_add(1, Relaxed);
}

pub fn current() -> u64 {
    GEN.load(Relaxed)
}
