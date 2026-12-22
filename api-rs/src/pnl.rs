//! Wallet LP P&L and fee earnings tracker: combines live on-chain LP positions & unclaimed fees with pool fee APRs
//! and persisted daily wallet snapshots (`btb-pnl.json.gz`) to report projected earnings and historical P&L.

use crate::pools::{headline_apr, num, pool_key, round2};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SnapPoint {
    day: String,
    ts: i64,
    position_usd: f64,
    unclaimed_fees_usd: f64,
}

fn history() -> &'static Mutex<HashMap<String, Vec<SnapPoint>>> {
    static H: OnceLock<Mutex<HashMap<String, Vec<SnapPoint>>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(crate::persist::load::<HashMap<String, Vec<SnapPoint>>>("pnl").unwrap_or_default()))
}

fn record_point(wallet: &str, position_usd: f64, unclaimed_fees_usd: f64) -> Vec<SnapPoint> {
    let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let ts = chrono::Utc::now().timestamp();
    let mut map = history().lock().unwrap();
    let pts = map.entry(wallet.to_lowercase()).or_default();
    if let Some(last) = pts.last_mut().filter(|p| p.day == day) {
        last.ts = ts;
        last.position_usd = position_usd;
        last.unclaimed_fees_usd = unclaimed_fees_usd;
    } else {
        pts.push(SnapPoint { day, ts, position_usd, unclaimed_fees_usd });
        if pts.len() > 90 {
            pts.drain(0..pts.len() - 90);
        }
    }
    let cloned = pts.clone();
    crate::persist::save("pnl", &*map);
    cloned
}

/// Drops the daily history of wallets nobody asked for lately (see retention.rs). `keep` gets the wallet and the unix
/// time of its last point.
pub fn forget(keep: impl Fn(&str, i64) -> bool) {
    let mut map = history().lock().unwrap();
    let before = map.len();
    map.retain(|w, pts| keep(w, pts.last().map(|p| p.ts).unwrap_or(0)));
    if map.len() != before {
        crate::persist::save("pnl", &*map);
    }
}

pub async fn wallet_pnl(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required (0x...)"))?;
    let w = wallet.trim().to_lowercase();
    if w.len() != 42 || !w.starts_with("0x") {
        return Err(bad("wallet must be a 0x EVM address"));
    }
    let chain = opt_str(a, "chain")?;
    let mut pa = Map::new();
    pa.insert("address".into(), json!(w));
    if let Some(c) = chain {
        pa.insert("chain".into(), json!(c));
    }
    let pos = crate::positions::wallet_positions(&pa, ctx).await?;
    let rows = pos["positions"].as_array().cloned().unwrap_or_default();

    let mut total_val = 0.0;
    let mut total_fees = 0.0;
    let mut daily_fee_est = 0.0;
    let mut in_range = 0usize;
    let mut out_of_range = 0usize;
    let mut breakdown: Vec<Value> = Vec::new();

    for p in &rows {
        let val = p["valueUsd"].as_f64().unwrap_or(0.0);
        let fees = p["unclaimedFeesUsd"].as_f64().unwrap_or(0.0);
        let is_in = p["inRange"].as_bool().unwrap_or(true);
        total_val += val;
        total_fees += fees;
        if is_in {
            in_range += 1;
        } else {
            out_of_range += 1;
        }
        let pkey = p["pool"].as_str().unwrap_or("").to_lowercase();
        let matched = ctx.snap.pools.iter().find(|sp| pool_key(sp).to_lowercase() == pkey || sp.id.eq_ignore_ascii_case(&pkey));
        let apr = matched.map(headline_apr).unwrap_or(0.0).clamp(0.0, 500.0);
        let daily = if is_in && val > 0.0 { val * (apr / 100.0) / 365.0 } else { 0.0 };
        daily_fee_est += daily;
        breakdown.push(json!({
            "pair": p["pair"],
            "chain": p["chain"],
            "dex": p["dex"],
            "tokenId": p["tokenId"],
            "inRange": is_in,
            "valueUsd": num(round2(val)),
            "unclaimedFeesUsd": num(round2(fees)),
            "poolAprPct": num(round2(apr)),
            "estDailyFeesUsd": num(round2(daily)),
            "estMonthlyFeesUsd": num(round2(daily * 30.0)),
        }));
    }

    let pts = record_point(&w, round2(total_val), round2(total_fees));
    let delta = if pts.len() >= 2 {
        let first = &pts[0];
        let start = first.position_usd + first.unclaimed_fees_usd;
        let now_tot = total_val + total_fees;
        let diff = now_tot - start;
        let pct = if start > 0.0 { Some(round2(diff / start * 100.0)) } else { None };
        json!({
            "since": first.day,
            "daysTracked": pts.len(),
            "startValueUsd": num(round2(start)),
            "currentValueUsd": num(round2(now_tot)),
            "changeUsd": num(round2(diff)),
            "changePct": pct.map(num),
        })
    } else {
        json!({
            "since": pts.first().map(|p| p.day.as_str()).unwrap_or(""),
            "daysTracked": pts.len(),
            "note": "First snapshot recorded today. Re-check on future days to see historical P&L change."
        })
    };

    Ok(json!({
        "wallet": w,
        "positionsCount": rows.len(),
        "inRangeCount": in_range,
        "outOfRangeCount": out_of_range,
        "totalPositionUsd": num(round2(total_val)),
        "unclaimedFeesUsd": num(round2(total_fees)),
        "projectedFees": {
            "dailyUsd": num(round2(daily_fee_est)),
            "weeklyUsd": num(round2(daily_fee_est * 7.0)),
            "monthlyUsd": num(round2(daily_fee_est * 30.0)),
            "yearlyUsd": num(round2(daily_fee_est * 365.0)),
        },
        "history": delta,
        "positions": breakdown,
        "note": "Projected fees use each in-range position's live pool APR (out-of-range positions earn $0 until rebalanced). Not financial advice."
    }))
}

pub fn definition(read: &Value) -> Value {
    json!({
        "name": "wallet_pnl",
        "title": "LP P&L and projected fee earnings",
        "description": "Read a wallet's LP positions, unclaimed fees, projected daily/weekly/monthly/yearly fee income (based on live pool APRs and in-range status), and tracked historical value change.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
                "chain": { "type": "string", "description": "Optional chain filter." }
            },
            "required": ["wallet"]
        },
        "annotations": read
    })
}
