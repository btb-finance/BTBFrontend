//! Reads that got no answer. A wallet answer is built from hundreds of node reads, and one that fails must not look
//! like "nothing held here": an Aave debt that could not be read would otherwise just be left out of the total.
//! `collect` runs a wallet read and gathers every failure noted inside it, however deep; `note` does nothing outside one.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Mutex;

tokio::task_local! {
    static MISSED: Mutex<BTreeSet<(i64, String)>>;
}

/// Chain 0 stands for reads that belong to no single chain.
pub fn note(chain: i64, what: &str) {
    let _ = MISSED.try_with(|m| m.lock().unwrap().insert((chain, what.to_string())));
}

/// Everything noted so far in this read, in chain order.
pub fn so_far() -> Vec<(i64, String)> {
    MISSED.try_with(|m| m.lock().unwrap().iter().cloned().collect()).unwrap_or_default()
}

/// Runs `f` with its own list. A read inside another read passes what it missed on to the outer one.
pub async fn collect<F: Future>(f: F) -> F::Output {
    let (out, missed) = trial(f).await;
    for (c, w) in missed {
        note(c, &w);
    }
    out
}

/// Runs `f` and returns what it missed instead of passing it on: for a read that has another way to try.
pub async fn trial<F: Future>(f: F) -> (F::Output, Vec<(i64, String)>) {
    MISSED.scope(Mutex::default(), async { (f.await, so_far()) }).await
}

/// Whether a node's error means the contract refused the call (a real answer) and not that the read failed.
pub fn refused(e: &serde_json::Value) -> bool {
    let m = e["message"].as_str().unwrap_or("").to_lowercase();
    matches!(e["code"].as_i64(), Some(3 | -32015)) || ["revert", "opcode", "out of gas", "vm execution", "vm exception", "stack underflow", "invalid jump"].iter().any(|x| m.contains(x))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn failures_reach_the_read_that_asked() {
        note(1, "outside a read: ignored");
        assert!(so_far().is_empty());
        let seen = collect(async {
            futures::future::join_all((0..3).map(|i| async move { note(i, "x") })).await;
            collect(async { note(8453, "inner") }).await;
            note(1, "x");
            so_far()
        })
        .await;
        assert_eq!(seen, vec![(0, "x".into()), (1, "x".into()), (2, "x".into()), (8453, "inner".into())]);
        assert!(so_far().is_empty(), "nothing leaks into the next read");
    }

    #[test]
    fn a_revert_is_an_answer_and_a_limit_is_not() {
        assert!(refused(&json!({ "code": 3, "message": "execution reverted" })));
        assert!(refused(&json!({ "code": -32000, "message": "invalid opcode: PUSH0" })));
        assert!(!refused(&json!({ "code": 31, "message": "Batch of more than 3 requests are not allowed on free plan" })));
        assert!(!refused(&json!({ "code": -32005, "message": "rate limit exceeded" })));
    }
}
