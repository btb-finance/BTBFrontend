//! The Discover pool snapshot, read the way btb.finance reads it (Convex `discover:index` plus one gzip JSON file
//! per chain) and kept in memory. A background task refreshes it every few minutes, so requests never wait on it.

use crate::pools::{pool_key, Pool};
use base64::Engine;
use flate2::read::GzDecoder;
use indexmap::IndexMap;
use serde::Deserialize;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct Snapshot {
    pub pools: Vec<Pool>,
    /// Unix milliseconds of the snapshot's last refresh.
    pub updated_at: Option<f64>,
    pub chains: Vec<String>,
}

pub type Shared = Arc<RwLock<Option<Arc<Snapshot>>>>;

#[derive(Deserialize)]
struct IndexChain {
    url: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    top: String,
    updated_at: Option<f64>,
    chains: Vec<IndexChain>,
}
#[derive(Deserialize)]
struct PoolList {
    pools: Vec<Pool>,
}

fn gunzip(bytes: &[u8]) -> anyhow::Result<String> {
    let mut s = String::new();
    GzDecoder::new(bytes).read_to_string(&mut s)?;
    Ok(s)
}

/// "gz:" + base64(gzip(json)), or plain JSON for older rows (src/lib/snapshotCodec.ts).
fn unpack(s: &str) -> anyhow::Result<PoolList> {
    match s.strip_prefix("gz:") {
        Some(b64) => {
            let bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
            Ok(serde_json::from_str(&gunzip(&bytes)?)?)
        }
        None => Ok(serde_json::from_str(s)?),
    }
}

async fn chain_file(http: &reqwest::Client, url: &str) -> anyhow::Result<Vec<Pool>> {
    let bytes = http.get(url).timeout(Duration::from_secs(15)).send().await?.error_for_status()?.bytes().await?;
    // Convex storage serves the file as stored (gzip); a proxy may already have decoded it.
    let text = if bytes.starts_with(&[0x1f, 0x8b]) { gunzip(&bytes)? } else { String::from_utf8(bytes.to_vec())? };
    Ok(serde_json::from_str::<PoolList>(&text)?.pools)
}

/// No real pool holds $1T or more: such a row is a broken token price (one WETH-XUSD pool once reported $4.7e31 and
/// made Ethereum's TVL absurd). Left out before the duplicate check, so a broken twin never beats the real row.
const MAX_POOL_TVL_USD: f64 = 1e12;

fn sane_tvl(p: &Pool) -> bool {
    p.tvl_usd.is_some_and(|t| t.is_finite() && (0.0..MAX_POOL_TVL_USD).contains(&t))
}

pub async fn load(http: &reqwest::Client, convex_url: &str) -> anyhow::Result<Snapshot> {
    #[derive(Deserialize)]
    struct Reply {
        status: String,
        value: Option<Index>,
        #[serde(rename = "errorMessage")]
        error_message: Option<String>,
    }
    let reply: Reply = http
        .post(format!("{convex_url}/api/query"))
        .json(&serde_json::json!({ "path": "discover:index", "args": {}, "format": "json" }))
        .timeout(Duration::from_secs(15))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if reply.status != "success" {
        return Err(anyhow::anyhow!(reply.error_message.unwrap_or_else(|| "query failed".into())));
    }
    let index = reply.value.ok_or_else(|| anyhow::anyhow!("The pool snapshot is not available yet."))?;
    let top = unpack(&index.top)?;
    let files = futures::future::join_all(index.chains.iter().map(|c| chain_file(http, &c.url))).await;
    // Chain files are the full lists; the top list fills in for a chain whose file could not be read.
    let mut by_key: IndexMap<String, Pool> = IndexMap::new();
    for p in files.into_iter().flat_map(|f| f.unwrap_or_default()).chain(top.pools).filter(sane_tvl) {
        let k = pool_key(&p);
        // A few pools are listed twice under two DEX labels: keep the row with more TVL.
        match by_key.get(&k) {
            Some(had) if had.tvl() >= p.tvl() => {}
            _ => {
                by_key.insert(k, p);
            }
        }
    }
    let mut pools: Vec<Pool> = by_key.into_values().collect();
    merkl_overlay(http, &mut pools).await;
    real_aprs(&mut pools, &crate::realapr::results());
    let mut chains: Vec<String> = pools.iter().map(|p| p.chain.clone()).collect();
    chains.sort();
    chains.dedup();
    Ok(Snapshot { pools, updated_at: index.updated_at, chains })
}

/// The newest measured ranges (realapr.rs) on every pool, whichever list the rows came from and however old it is.
/// True when a pool got something it did not have.
fn real_aprs(pools: &mut [Pool], real: &std::collections::HashMap<i64, std::collections::HashMap<String, serde_json::Value>>) -> bool {
    let mut new = false;
    for p in pools {
        if p.project.contains("aero") {
            let mut row = [serde_json::json!({ "key": pool_key(p) })];
            crate::aerostaked::with_staked(&mut row);
            if let Some(s) = row[0].get("stakedMeasured").filter(|s| p.staked_measured.as_ref() != Some(s)) {
                new = true;
                p.staked_measured = Some(s.clone());
            }
        }
        let Some(m) = p.chain_id.and_then(|c| real.get(&(c as i64))) else { continue };
        if let Some(r) = m.get(&p.id.to_lowercase()).filter(|r| p.measured.as_ref() != Some(r)) {
            new = true;
            p.measured = Some(r.clone());
        }
    }
    new
}

/// Puts ranges measured since on the list being served: they come in all day, a new list only every few hours.
async fn renew(state: &Shared) {
    let Some(now) = state.read().await.clone() else { return };
    let mut s = (*now).clone();
    if real_aprs(&mut s.pools, &crate::realapr::results()) {
        let mut w = state.write().await;
        // Not over a list published in the meantime.
        if w.as_ref().is_some_and(|x| Arc::ptr_eq(x, &now)) {
            *w = Some(Arc::new(s));
        }
    }
}

#[cfg(test)]
#[test]
fn real_aprs_reach_the_list() {
    let row = serde_json::json!({ "id": "0xAB", "chain": "Base", "chainId": 8453, "pair": "A-B", "project": "uniswap-v3", "tvlUsd": 1e6 });
    let mut s = build_snapshot(&[row], 0.0);
    let real = |c: i64| std::collections::HashMap::from([(c, std::collections::HashMap::from([("0xab".to_string(), serde_json::json!([{ "aprPct": 5.0 }]))]))]);
    assert!(!real_aprs(&mut s.pools, &real(1)));
    assert!(s.pools.len() == 1 && s.pools[0].measured.is_none());
    assert!(real_aprs(&mut s.pools, &real(8453)) && !real_aprs(&mut s.pools, &real(8453)));
    assert_eq!(s.pools[0].measured.as_ref().unwrap()[0]["aprPct"], 5.0);
}

fn build_snapshot(rows: &[serde_json::Value], updated_ms: f64) -> Snapshot {
    let mut by_key: IndexMap<String, Pool> = IndexMap::new();
    for r in rows {
        let Ok(p) = serde_json::from_value::<Pool>(r.clone()) else { continue };
        if !sane_tvl(&p) {
            continue;
        }
        let k = pool_key(&p);
        match by_key.get(&k) {
            Some(had) if had.tvl() >= p.tvl() => {}
            _ => {
                by_key.insert(k, p);
            }
        }
    }
    let pools: Vec<Pool> = by_key.into_values().collect();
    let mut chains: Vec<String> = pools.iter().map(|p| p.chain.clone()).collect();
    chains.sort();
    chains.dedup();
    Snapshot { pools, updated_at: Some(updated_ms), chains }
}

/// A snapshot from rows the Rust pool pipeline built (poolsync.rs), the same shape Convex's chain files hold.
pub async fn from_rows(http: &reqwest::Client, rows: &[serde_json::Value], updated_ms: f64) -> Snapshot {
    let mut snap = build_snapshot(rows, updated_ms);
    merkl_overlay(http, &mut snap.pools).await;
    real_aprs(&mut snap.pools, &crate::realapr::results());
    snap
}

/// Serves the Rust pipeline's pools: the last list saved on disk at start, then each new build. Only when there is no
/// Rust list at all yet (a brand new server) is Convex's stored snapshot read, as a stopgap.
pub fn keep_fresh(state: Shared, http: reqwest::Client, convex_url: String, every: Duration) {
    tokio::spawn(async move {
        let mut served_at: i64 = 0;
        // What was measured before a restart is loaded a moment after the list: looked at again soon.
        let mut soon = 5;
        let disk = tokio::task::spawn_blocking(|| {
            let rows = crate::persist::load::<Vec<serde_json::Value>>("pools").filter(|r| !r.is_empty())?;
            let at = std::fs::metadata(std::env::var("BTB_DATA_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir()).join("btb-pools.json.gz")).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as f64).unwrap_or(0.0);
            let snap = build_snapshot(&rows, at);
            Some((snap, at))
        }).await.ok().flatten();
        if let Some((mut s, _)) = disk {
            real_aprs(&mut s.pools, &crate::realapr::results());
            tracing::info!(pools = s.pools.len(), "snapshot published immediately from disk");
            *state.write().await = Some(Arc::new(s.clone()));
            served_at = 1;
            // Overlay live Merkl rewards asynchronously so requests never wait 12s on startup.
            let (st2, h2) = (state.clone(), http.clone());
            tokio::spawn(async move {
                merkl_overlay(&h2, &mut s.pools).await;
                *st2.write().await = Some(Arc::new(s));
            });
        }
        loop {
            if let Some(built) = crate::poolsync::built_at() {
                if built != served_at && let Some((b2, rows)) = crate::poolsync::rows() {
                    let s = from_rows(&http, &rows, b2 as f64 * 1000.0).await;
                    tracing::info!(pools = s.pools.len(), "snapshot from the Rust pool pipeline");
                    *state.write().await = Some(Arc::new(s));
                    served_at = b2;
                } else {
                    renew(&state).await;
                }
                tokio::time::sleep(every).await;
                continue;
            }
            if served_at != 0 {
                renew(&state).await;
                soon = if soon > 0 { soon - 1 } else { 0 };
                tokio::time::sleep(if soon > 0 { Duration::from_secs(20) } else { every }).await;
                continue;
            }
            let started = std::time::Instant::now();
            match load(&http, &convex_url).await {
                Ok(s) => {
                    tracing::info!(pools = s.pools.len(), ms = started.elapsed().as_millis() as u64, "snapshot loaded");
                    *state.write().await = Some(Arc::new(s));
                }
                Err(e) => tracing::warn!(error = %e, "snapshot refresh failed; keeping the last one"),
            }
            tokio::time::sleep(every).await;
        }
    });
}

/// Live Merkl incentives (reward APR, reward tokens, daily rewards) on the pools they pay, by pool address or V4 id.
/// The snapshot does not always carry them, and on chains like Robinhood they are most of the yield.
async fn merkl_overlay(http: &reqwest::Client, pools: &mut [Pool]) {
    use std::collections::HashMap;
    const CHAINS: &[i64] = &[1, 8453, 56, 4663, 42161, 10, 130, 137, 5042];
    let pages = futures::future::join_all(CHAINS.iter().flat_map(|c| (0..3).map(move |page| (*c, page))).map(|(c, page)| async move {
        let url = format!("https://api.merkl.xyz/v4/opportunities?chainId={c}&action=POOL&status=LIVE&items=100&page={page}");
        let rows: Vec<serde_json::Value> = http.get(url).timeout(Duration::from_secs(12)).send().await.ok()?.json().await.ok()?;
        Some((c, rows))
    }))
    .await;
    let mut by: HashMap<(i64, String), (f64, f64, Vec<String>)> = HashMap::new();
    for (c, rows) in pages.into_iter().flatten() {
        for o in rows {
            let apr = o["apr"].as_f64().unwrap_or(0.0);
            let Some(id) = o["identifier"].as_str() else { continue };
            if !(apr > 0.0 && apr.is_finite()) {
                continue;
            }
            let e = by.entry((c, id.to_lowercase())).or_default();
            e.0 += apr;
            e.1 += o["dailyRewards"].as_f64().unwrap_or(0.0);
            for b in o["rewardsRecord"]["breakdowns"].as_array().into_iter().flatten() {
                if let Some(sym) = b["token"]["symbol"].as_str() && !e.2.iter().any(|x| x == sym) {
                    e.2.push(sym.to_string());
                }
            }
        }
    }
    if by.is_empty() {
        return;
    }
    for p in pools.iter_mut() {
        let Some(c) = p.chain_id.map(|c| c as i64) else { continue };
        if let Some((apr, daily, syms)) = by.get(&(c, p.id.to_lowercase())) {
            p.merkl = Some(crate::pools::Merkl { apr: Some(*apr), reward_symbols: syms.clone(), daily_rewards_usd: Some(*daily) });
            if p.apy_reward.unwrap_or(0.0) == 0.0 {
                p.apy_reward = Some(*apr);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn broken_tvl_rows_are_left_out() {
        let rows = vec![
            json!({ "id": "0xAA", "project": "uniswap-v3", "chain": "Ethereum", "pair": "WETH-XUSD", "tvlUsd": 4.7e31 }),
            json!({ "id": "0xbb", "project": "uniswap-v3", "chain": "Ethereum", "pair": "WETH-USDC", "tvlUsd": 2.5e8 }),
            json!({ "id": "0xcc", "project": "uniswap-v3", "chain": "Ethereum", "pair": "A-B", "tvlUsd": -5.0 }),
        ];
        let snap = build_snapshot(&rows, 0.0);
        assert_eq!(snap.pools.len(), 1);
        assert_eq!(snap.pools[0].pair, "WETH-USDC");
    }

    #[test]
    fn broken_twin_does_not_beat_the_real_row() {
        let rows = vec![
            json!({ "id": "0xAA", "project": "uniswap-v3", "chain": "Ethereum", "pair": "WETH-USDC", "tvlUsd": 2.5e8 }),
            json!({ "id": "0xaa", "project": "uniswap", "chain": "Ethereum", "pair": "WETH-USDC", "tvlUsd": 9e30 }),
        ];
        let snap = build_snapshot(&rows, 0.0);
        assert_eq!(snap.pools.len(), 1);
        assert_eq!(snap.pools[0].tvl(), 2.5e8);
    }
}
