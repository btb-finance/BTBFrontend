//! The BTB balance a wallet keeps inside the app (moved from Convex): top ups fill it, auto management spends it, and the
//! first actions are free. It is bookkeeping only: the BTB itself sits in the BTB Safe.
//!
//! - Every change is one row in bal_log with its own `ref`, written in the same step as the balance, so a payment or a
//!   charge that arrives twice counts once.
//! - Off until the balances were imported, which needs BTB_BALANCE_MOVED in Convex: from then on Convex spends nothing,
//!   passes on what the old site credits, and only keeps a copy to show.

use crate::rewards::now_ms;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::Duration;

static DB: OnceLock<PgPool> = OnceLock::new();
static LIVE: AtomicBool = AtomicBool::new(false);

/// Rebalances and compounds every owner may try for free.
pub const FREE_ACTIONS: i64 = 10;
/// BTB is priced at this many USD in the app, for now.
pub const BTB_USD: f64 = 0.00003;
/// Every payment goes here: the BTB Safe, at one address on each chain.
const SAFE: &str = "0x98834162fe037a3d213a908162db5e2ded8cba77";
const MIN_USD: f64 = 1.0;
const MAX_AGE_MS: i64 = 86_400_000;
const TRANSFER: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
const WETH: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";

/// (chain, name, tokens it takes besides ETH: symbol, address, decimals). BTB counts one for one, the others as dollars.
type Accepted = (i64, &'static str, &'static [(&'static str, &'static str, i32)]);
const ACCEPTED: [Accepted; 3] = [
    (8453, "Base", &[("USDC", "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", 6)]),
    (4663, "Robinhood Chain", &[("USDG", "0x5fc5360d0400a0fd4f2af552add042d716f1d168", 6)]),
    (1, "Ethereum", &[("USDC", "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", 6), ("USDT", "0xdac17f958d2ee523a2206206994597c13d831ec7", 6), ("BTB", "0x88888888c90cd71b35830dabfd24743dbc135b51", 18)]),
];

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS bal_accounts (address text PRIMARY KEY, btb double precision NOT NULL DEFAULT 0 CHECK (btb >= 0), free_used bigint NOT NULL DEFAULT 0,
  dirty boolean NOT NULL DEFAULT false, updated_at bigint NOT NULL);
CREATE TABLE IF NOT EXISTS bal_log (ref text PRIMARY KEY, address text NOT NULL, kind text NOT NULL, btb double precision NOT NULL, paid boolean NOT NULL DEFAULT true,
  detail jsonb, created_at bigint NOT NULL);
CREATE INDEX IF NOT EXISTS bal_log_address ON bal_log (address, created_at);
CREATE TABLE IF NOT EXISTS bal_meta (key text PRIMARY KEY, value jsonb NOT NULL)
"#;

fn se(e: sqlx::Error) -> String {
    e.to_string()
}

pub async fn init(db: &Option<PgPool>) {
    let Some(pool) = db.clone() else { return };
    for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = sqlx::query(stmt).execute(&pool).await {
            tracing::warn!(error = %e, "balance schema");
            return;
        }
    }
    reload_live(&pool).await;
    let _ = DB.set(pool);
}

/// Reads again whether the balances live here (at the start, and after a restore from a backup).
pub async fn reload_live(db: &PgPool) {
    let v: Option<Value> = sqlx::query_scalar("SELECT value FROM bal_meta WHERE key = 'live'").fetch_optional(db).await.ok().flatten();
    LIVE.store(v == Some(json!(true)), Relaxed);
}

/// The database, once the balances live here.
pub fn live() -> Option<&'static PgPool> {
    DB.get().filter(|_| LIVE.load(Relaxed))
}

/// (free actions left, BTB) of a wallet.
pub async fn account(db: &PgPool, address: &str) -> Result<(i64, f64), String> {
    let r: Option<(i64, f64)> = sqlx::query_as("SELECT free_used, btb FROM bal_accounts WHERE address = $1").bind(address.to_lowercase()).fetch_optional(db).await.map_err(se)?;
    Ok(r.map_or((FREE_ACTIONS, 0.0), |(used, btb)| ((FREE_ACTIONS - used).max(0), btb)))
}

async fn lock_row(c: &mut PgConnection, a: &str) -> Result<(i64, f64), String> {
    sqlx::query("INSERT INTO bal_accounts (address, updated_at) VALUES ($1, $2) ON CONFLICT DO NOTHING").bind(a).bind(now_ms()).execute(&mut *c).await.map_err(se)?;
    sqlx::query_as("SELECT free_used, btb FROM bal_accounts WHERE address = $1 FOR UPDATE").bind(a).fetch_one(c).await.map_err(se)
}

/// What a charge came to.
#[derive(Debug, PartialEq)]
pub struct Charged {
    pub paid: bool,
    pub btb: f64,
    pub free_left: i64,
}

/// Takes the cost of a check or an action, once per `reference`, inside the caller's step. An action uses a free one
/// first; checks cost nothing while free actions are left. When the balance is short nothing is taken.
pub async fn charge(c: &mut PgConnection, reference: &str, address: &str, action: bool, cost: f64) -> Result<Charged, String> {
    let a = address.to_lowercase();
    let (used, btb) = lock_row(c, &a).await?;
    let left = (FREE_ACTIONS - used).max(0);
    let before: Option<(bool, f64)> = sqlx::query_as("SELECT paid, btb FROM bal_log WHERE ref = $1").bind(reference).fetch_optional(&mut *c).await.map_err(se)?;
    if let Some((paid, x)) = before {
        return Ok(Charged { paid, btb: -x, free_left: left });
    }
    let free = left > 0;
    let paid = free || btb >= cost;
    let take = if paid && !free { cost } else { 0.0 };
    let use_one = (free && action) as i64;
    sqlx::query("INSERT INTO bal_log (ref, address, kind, btb, paid, created_at) VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(reference).bind(&a).bind(if action { "action" } else { "check" }).bind(0.0 - take).bind(paid).bind(now_ms()).execute(&mut *c).await.map_err(se)?;
    sqlx::query("UPDATE bal_accounts SET btb = btb - $2, free_used = free_used + $3, dirty = true, updated_at = $4 WHERE address = $1").bind(&a).bind(take).bind(use_one).bind(now_ms()).execute(c).await.map_err(se)?;
    Ok(Charged { paid, btb: take, free_left: left - use_one })
}

/// Adds BTB to a wallet once per `reference`. False when that one was already counted.
pub async fn credit(db: &PgPool, reference: &str, address: &str, btb: f64, kind: &str, detail: Value) -> Result<bool, String> {
    let a = address.to_lowercase();
    if !(crate::launchpads::is_addr(&a) && btb.is_finite() && btb > 0.0) {
        return Err("bad credit".into());
    }
    let mut tx = db.begin().await.map_err(se)?;
    lock_row(&mut tx, &a).await?;
    let new = sqlx::query("INSERT INTO bal_log (ref, address, kind, btb, detail, created_at) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (ref) DO NOTHING")
        .bind(reference).bind(&a).bind(kind).bind(btb).bind(detail).bind(now_ms()).execute(&mut *tx).await.map_err(se)?.rows_affected() == 1;
    if new {
        sqlx::query("UPDATE bal_accounts SET btb = btb + $2, dirty = true, updated_at = $3 WHERE address = $1").bind(&a).bind(btb).bind(now_ms()).execute(&mut *tx).await.map_err(se)?;
    }
    tx.commit().await.map_err(se)?;
    if new {
        // Positions waiting for BTB are looked at again now.
        crate::autolp::wake(&a).await;
    }
    Ok(new)
}

// ---- top ups ----

/// One transfer to the BTB Safe that pays for BTB.
#[derive(Debug)]
pub struct Payment {
    pub to: String,
    pub data: String,
    pub value: u128,
    pub symbol: &'static str,
    pub amount: String,
    pub usd: f64,
    /// About what it credits; the price when it is mined counts.
    pub btb: f64,
}

/// The transfer for `amount` of an accepted token (its symbol or address).
pub fn payment(chain: i64, token: &str, amount: &str) -> Result<Payment, String> {
    let eth = crate::prices::usd_of(&[(1, WETH.into())]).into_values().next().filter(|p| *p > 0.0);
    payment_at(chain, token, amount, eth)
}

fn payment_at(chain: i64, token: &str, amount: &str, eth_usd: Option<f64>) -> Result<Payment, String> {
    let c = ACCEPTED.iter().find(|c| c.0 == chain).ok_or("Payments are accepted on Base, Robinhood Chain and Ethereum.")?;
    let (token, amount) = (token.trim(), amount.trim().replace(',', ""));
    let coin = token.eq_ignore_ascii_case("ETH");
    let t = c.2.iter().find(|t| t.0.eq_ignore_ascii_case(token) || t.1.eq_ignore_ascii_case(token));
    let (symbol, decimals) = match t { Some(t) => (t.0, t.2), None if coin => ("ETH", 18), None => return Err(format!("On {} you can pay with {}.", c.1, std::iter::once("ETH").chain(c.2.iter().map(|t| t.0)).collect::<Vec<_>>().join(", "))) };
    let raw = Some(&amount).filter(|a| crate::builders::is_decimal(a)).and_then(|a| crate::builders::parse_units(a, decimals as u32).ok()).filter(|r| *r > 0).ok_or("Enter an amount.")?;
    let n = raw as f64 / 10f64.powi(decimals);
    let usd = match symbol { "ETH" => n * eth_usd.ok_or("Could not price ETH right now. Try again in a minute.")?, "BTB" => n * BTB_USD, _ => n };
    if usd < MIN_USD {
        return Err(format!("Pay at least ${MIN_USD}."));
    }
    let btb = if symbol == "BTB" { n.floor() } else { (usd / BTB_USD).floor() };
    let (to, data, value) = match t {
        Some(t) => (t.1.to_string(), crate::launchpads::calldata("transfer(address,uint256)", &[crate::launchpads::T::Addr(SAFE.into()), crate::launchpads::T::U(raw)]), 0),
        None => (SAFE.to_string(), "0x".to_string(), raw),
    };
    Ok(Payment { to, data, value, symbol, amount, usd, btb })
}

/// What can be paid where, for a form.
pub fn accepted() -> Value {
    json!({ "to": SAFE, "minUsd": MIN_USD, "btbUsd": BTB_USD, "chains": ACCEPTED.iter().map(|c| json!({ "chainId": c.0, "chain": c.1, "tokens": std::iter::once("ETH").chain(c.2.iter().map(|t| t.0)).collect::<Vec<_>>() })).collect::<Vec<_>>() })
}

fn hex_u(v: &Value) -> Option<u128> {
    let h = v.as_str()?.trim_start_matches("0x").trim_start_matches('0');
    if h.is_empty() { Some(0) } else { u128::from_str_radix(h, 16).ok() }
}

/// What a mined transaction paid into the Safe.
#[derive(Debug)]
struct Paid {
    payer: String,
    usd: f64,
    btb: f64,
    what: Vec<String>,
}

/// Reads a payment out of a transaction and its receipt. The money has to come from the wallet that sent the transaction,
/// so nobody can claim another wallet's payment.
fn read_payment(chain: &Accepted, tx: &Value, receipt: &Value, eth_usd: Option<f64>) -> Result<Paid, String> {
    let low = |v: &Value| v.as_str().unwrap_or("").to_lowercase();
    let from = low(&tx["from"]);
    let mut p = Paid { payer: from.clone(), usd: 0.0, btb: 0.0, what: vec![] };
    let wei = hex_u(&tx["value"]).unwrap_or(0);
    if low(&tx["to"]) == SAFE && wei > 0 {
        let eth = wei as f64 / 1e18;
        p.usd += eth * eth_usd.ok_or("Could not price ETH right now. Try again in a minute.")?;
        p.what.push(format!("{eth} ETH"));
    }
    let person = |t: &Value| low(t).get(26..).map(|a| format!("0x{a}")).unwrap_or_default();
    for (symbol, token, decimals) in chain.2 {
        let mut raw = 0u128;
        for l in receipt["logs"].as_array().into_iter().flatten() {
            let t = &l["topics"];
            if low(&l["address"]) != *token || low(&t[0]) != TRANSFER || person(&t[2]) != SAFE {
                continue;
            }
            if person(&t[1]) != from {
                return Err("Pay straight from your own wallet: the money has to come from the wallet that sends the transaction.".into());
            }
            raw += hex_u(&l["data"]).ok_or("That amount cannot be read.")?;
        }
        if raw == 0 {
            continue;
        }
        let n = raw as f64 / 10f64.powi(*decimals);
        if *symbol == "BTB" { p.btb += n } else { p.usd += n }
        p.what.push(format!("{n} {symbol}"));
    }
    if p.what.is_empty() {
        let names: Vec<&str> = std::iter::once("ETH").chain(chain.2.iter().map(|t| t.0)).collect();
        return Err(format!("No {} was sent to the BTB Safe in that transaction.", names.join(", ")));
    }
    if p.usd + p.btb * BTB_USD < MIN_USD {
        return Err(format!("Pay at least ${MIN_USD} ({} BTB).", grouped((MIN_USD / BTB_USD).ceil())));
    }
    Ok(p)
}

/// Credits a payment to the BTB Safe to the wallet that sent it: once per transaction, within a day.
pub async fn topup(http: &reqwest::Client, chain: i64, hash: &str) -> Result<Value, String> {
    let db = live().ok_or("The BTB balance is not reachable right now. Try again in a few minutes; the payment is not lost.")?;
    let c = ACCEPTED.iter().find(|c| c.0 == chain).ok_or("Payments are accepted on Base, Robinhood Chain and Ethereum.")?;
    let hash = hash.trim().to_lowercase();
    if !(hash.len() == 66 && hash.starts_with("0x") && hash[2..].bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err("That is not a transaction hash.".into());
    }
    let ask = |method: &'static str, params: Value| async move { crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }), Duration::from_secs(12)).await.map(|v| v["result"].clone()) };
    let (receipt, tx) = futures::try_join!(ask("eth_getTransactionReceipt", json!([hash])), ask("eth_getTransactionByHash", json!([hash])))?;
    if receipt.is_null() || tx.is_null() {
        return Err(format!("Transaction not found on {} yet. Try again in a moment.", c.1));
    }
    if receipt["status"] != "0x1" {
        return Err("That transaction failed on chain.".into());
    }
    let block = ask("eth_getBlockByNumber", json!([receipt["blockNumber"], false])).await?;
    let at = hex_u(&block["timestamp"]).filter(|t| *t > 0).ok_or("Could not read when that was paid. Try again in a moment.")? as i64 * 1000;
    if now_ms() - at > MAX_AGE_MS {
        return Err("This payment is more than a day old and can no longer be credited.".into());
    }
    let eth = crate::prices::usd_of(&[(1, WETH.into())]).into_values().next().filter(|p| *p > 0.0);
    let p = read_payment(c, &tx, &receipt, eth)?;
    let btb = (p.usd / BTB_USD + p.btb).floor();
    let usd = p.usd + p.btb * BTB_USD;
    let detail = json!({ "chainId": chain, "tx": hash, "usd": usd, "btbPrice": BTB_USD, "paid": p.what.join(" + "), "bought": false });
    if !credit(db, &format!("pay:{chain}:{hash}"), &p.payer, btb, "payment", detail).await? {
        return Err("That payment was already credited.".into());
    }
    let (_, balance) = account(db, &p.payer).await?;
    Ok(json!({ "ok": true, "address": p.payer, "creditedBtb": btb, "usd": (usd * 100.0).round() / 100.0, "btbBalance": balance }))
}

/// 3333 as "3,333".
pub fn grouped(n: f64) -> String {
    let s = format!("{:.0}", n.abs());
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

// ---- moving from Convex ----

/// Copies every balance, free action, payment and charge from Convex and turns this module on. `v` is one answer of
/// autoMove:balances, so all of it is from the same moment.
pub async fn load(db: &PgPool, v: &Value) -> Result<Value, String> {
    if v["moved"] != true {
        return Err("Set BTB_BALANCE_MOVED=1 in Convex first, so it stops spending these balances.".into());
    }
    let list = |k: &str| v[k].as_array().cloned().ok_or(format!("the export has no {k}"));
    let (credits, trials, deposits, payments, charges) = (list("credits")?, list("trials")?, list("deposits")?, list("payments")?, list("charges")?);
    let text = |r: &Value, k: &str| r[k].as_str().map(String::from).ok_or(format!("a row without {k}"));
    let num = |r: &Value, k: &str| r[k].as_f64().ok_or(format!("a row without {k}"));
    let mut tx = db.begin().await.map_err(se)?;
    // Two imports at once: the second waits here, then stops.
    sqlx::query("LOCK TABLE bal_accounts IN EXCLUSIVE MODE").execute(&mut *tx).await.map_err(se)?;
    if sqlx::query_scalar::<_, i64>("SELECT count(*) FROM bal_meta WHERE key = 'live'").fetch_one(&mut *tx).await.map_err(se)? > 0 {
        return Err("The balances already live here.".into());
    }
    for r in &credits {
        sqlx::query("INSERT INTO bal_accounts (address, btb, updated_at) VALUES ($1,$2,$3)").bind(text(r, "address")?.to_lowercase()).bind(num(r, "balance")?).bind(now_ms()).execute(&mut *tx).await.map_err(se)?;
    }
    for r in &trials {
        sqlx::query("INSERT INTO bal_accounts (address, free_used, updated_at) VALUES ($1,$2,$3) ON CONFLICT (address) DO UPDATE SET free_used = EXCLUDED.free_used").bind(text(r, "address")?.to_lowercase()).bind(num(r, "used")? as i64).bind(now_ms()).execute(&mut *tx).await.map_err(se)?;
    }
    for r in &deposits {
        let reference = text(r, "ref")?;
        let detail = payments.iter().find(|p| reference == format!("pay:{}:{}", p["chainId"].as_f64().unwrap_or(0.0), p["txHash"].as_str().unwrap_or(""))).map(|p| {
            json!({ "chainId": p["chainId"].as_f64().map(|x| x as i64), "tx": p["txHash"], "usd": p["usd"], "btbPrice": p["btbPrice"], "paid": p["paid"], "bought": p["bought"] })
        });
        sqlx::query("INSERT INTO bal_log (ref, address, kind, btb, detail, created_at) VALUES ($1,$2,$3,$4,$5,$6)").bind(reference).bind(text(r, "address")?.to_lowercase()).bind(r["source"].as_str().unwrap_or("tx")).bind(num(r, "amount")?).bind(detail).bind(num(r, "createdAt")? as i64).execute(&mut *tx).await.map_err(se)?;
    }
    for r in &charges {
        let kind = if r["ref"].as_str().is_some_and(|x| x.starts_with("check:")) { "check" } else { "action" };
        sqlx::query("INSERT INTO bal_log (ref, address, kind, btb, paid, created_at) VALUES ($1,$2,$3,$4,$5,$6)").bind(text(r, "ref")?).bind(text(r, "address")?.to_lowercase()).bind(kind).bind(0.0 - num(r, "btb")?).bind(r["paid"].as_bool().unwrap_or(true)).bind(num(r, "createdAt")? as i64).execute(&mut *tx).await.map_err(se)?;
    }
    // The copy has to match to the last BTB, or nothing is kept.
    let want: f64 = credits.iter().filter_map(|r| r["balance"].as_f64()).sum();
    let (wallets, have): (i64, f64) = sqlx::query_as("SELECT count(*), coalesce(sum(btb), 0) FROM bal_accounts").fetch_one(&mut *tx).await.map_err(se)?;
    if (want - have).abs() > 0.001 {
        return Err(format!("the copy does not match: {want} BTB there, {have} here"));
    }
    sqlx::query("INSERT INTO bal_meta (key, value) VALUES ('live', 'true'), ('imported', $1)").bind(json!({ "at": now_ms(), "wallets": wallets, "btb": have })).execute(&mut *tx).await.map_err(se)?;
    tx.commit().await.map_err(se)?;
    LIVE.store(true, Relaxed);
    Ok(json!({ "ok": true, "wallets": wallets, "totalBtb": have, "payments": deposits.len(), "charges": charges.len() }))
}

/// Balances that changed since Convex's copy was written: (address, BTB, free actions used, when).
pub async fn changed(db: &PgPool) -> Result<Vec<(String, f64, i64, i64)>, String> {
    sqlx::query_as("SELECT address, btb, free_used, updated_at FROM bal_accounts WHERE dirty LIMIT 100").fetch_all(db).await.map_err(se)
}

/// The copy has it. Changed again meanwhile: it stays marked.
pub async fn copied(db: &PgPool, address: &str, updated_at: i64) -> Result<(), String> {
    sqlx::query("UPDATE bal_accounts SET dirty = false WHERE address = $1 AND updated_at = $2").bind(address).bind(updated_at).execute(db).await.map(|_| ()).map_err(se)
}

/// For /health: totals only.
pub async fn health() -> Value {
    let Some(db) = DB.get() else { return json!({ "database": false }) };
    let (n, btb): (i64, f64) = sqlx::query_as("SELECT count(*), coalesce(sum(btb), 0) FROM bal_accounts").fetch_one(db).await.unwrap_or_default();
    json!({ "live": live().is_some(), "wallets": n, "totalBtb": btb.round() })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const A: &str = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    pub(crate) fn export() -> Value {
        json!({ "moved": true, "credits": [{ "address": A, "balance": 3400.5 }], "trials": [{ "address": A, "used": 9.0 }],
            "deposits": [{ "ref": "pay:8453:0xabc", "address": A, "amount": 5000.0, "source": "payment", "createdAt": 1.0 }],
            "payments": [{ "chainId": 8453.0, "txHash": "0xabc", "usd": 0.15, "btbPrice": 0.00003, "paid": "0.15 USDC", "bought": false }],
            "charges": [{ "ref": "check:x:1", "address": A, "paid": true, "btb": 1.0, "createdAt": 2.0 }] })
    }

    fn pad(a: &str) -> String {
        format!("0x{:0>64}", a.trim_start_matches("0x"))
    }

    #[test]
    fn a_payment_goes_to_the_safe() {
        let p = payment_at(8453, "usdc", "5", None).unwrap();
        assert!(p.data.starts_with("0xa9059cbb") && p.data.contains(SAFE.trim_start_matches("0x").to_lowercase().as_str()) && p.data.ends_with("4c4b40"));
        assert_eq!((p.value, p.symbol, p.btb), (0, "USDC", (5.0 / BTB_USD).floor()));
        let p = payment_at(1, "ETH", "0.01", Some(3000.0)).unwrap();
        assert_eq!((p.to.as_str(), p.data.as_str(), p.value), (SAFE, "0x", 10_000_000_000_000_000));
        for (chain, token, amount) in [(8453, "USDC", "0.5"), (8453, "USDC", "abc"), (8453, "USDC", "-5"), (8453, "DAI", "5"), (10, "ETH", "1"), (8453, "ETH", "1")] {
            assert!(payment_at(chain, token, amount, None).is_err(), "{chain} {token} {amount}");
        }
    }

    #[test]
    fn a_payment_counts_only_from_its_sender() {
        let base = &ACCEPTED[0];
        let log = |from: &str, to: &str, raw: &str| json!({ "address": base.2[0].1, "topics": [TRANSFER, pad(from), pad(to)], "data": raw });
        let tx = json!({ "from": A, "to": base.2[0].1, "value": "0x0" });
        let p = read_payment(base, &tx, &json!({ "logs": [log(A, SAFE, "0x4c4b40"), log(A, A, "0x4c4b40")] }), None).unwrap();
        assert_eq!((p.payer.as_str(), p.usd, p.btb), (A, 5.0, 0.0));
        assert!(read_payment(base, &tx, &json!({ "logs": [log("0xbb", SAFE, "0x4c4b40")] }), None).is_err());
        assert!(read_payment(base, &tx, &json!({ "logs": [log(A, SAFE, "0x1")] }), None).unwrap_err().contains("33,334"));
        assert!(read_payment(base, &tx, &json!({ "logs": [] }), None).is_err());
        let mut fake = log(A, SAFE, "0x4c4b40");
        fake["address"] = json!("0xdead");
        assert!(read_payment(base, &tx, &json!({ "logs": [fake] }), None).is_err());
        let eth = json!({ "from": A, "to": SAFE, "value": "0x16345785d8a0000" });
        assert_eq!(read_payment(base, &eth, &json!({ "logs": [] }), Some(3000.0)).unwrap().usd, 300.0);
        assert!(read_payment(base, &eth, &json!({ "logs": [] }), None).is_err());
        let btb = json!({ "logs": [{ "address": ACCEPTED[2].2[2].1, "topics": [TRANSFER, pad(A), pad(SAFE)], "data": "0xd3c21bcecceda1000000" }] });
        assert_eq!(read_payment(&ACCEPTED[2], &tx, &btb, None).unwrap().btb, 1_000_000.0);
        assert_eq!((grouped(3333.0), grouped(1_219_648.0), grouped(12.0)), ("3,333".into(), "1,219,648".into(), "12".into()));
    }

    /// Real Postgres, an empty database: BALANCE_TEST_DB=postgres://... cargo test balances_count -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn balances_count_once() {
        let db = PgPool::connect(&std::env::var("BALANCE_TEST_DB").unwrap()).await.unwrap();
        init(&Some(db.clone())).await;
        assert!(live().is_none());
        let mut early = export();
        early["moved"] = json!(false);
        assert!(load(&db, &early).await.is_err() && live().is_none());
        load(&db, &export()).await.unwrap();
        assert!(load(&db, &export()).await.is_err(), "once");
        assert_eq!(account(&db, &A.to_uppercase().replace("0X", "0x")).await.unwrap(), (1, 3400.5));
        let go = |r: &'static str, action: bool, cost: f64| { let db = db.clone(); async move {
            let mut tx = db.begin().await.unwrap();
            let c = charge(&mut tx, r, A, action, cost).await.unwrap();
            tx.commit().await.unwrap();
            (c.paid, c.btb, c.free_left)
        } };
        // One free action left: a check is free, the action uses it, then both cost.
        assert_eq!(go("c0", false, 1.0).await, (true, 0.0, 1));
        assert_eq!(go("a1", true, 3333.0).await, (true, 0.0, 0));
        assert_eq!(go("c1", false, 1.0).await, (true, 1.0, 0));
        for _ in 0..2 {
            assert_eq!(go("a2", true, 3333.0).await, (true, 3333.0, 0));
        }
        assert_eq!(go("a3", true, 3333.0).await, (false, 0.0, 0));
        assert_eq!(go("check:x:1", false, 1.0).await, (true, 1.0, 0), "charged in Convex already");
        assert_eq!(account(&db, A).await.unwrap(), (0, 66.5));
        // A payment twice, also one Convex counted; many charges at once never go below zero.
        assert!(credit(&db, "pay:1:0x1", A, 10.0, "payment", json!({})).await.unwrap());
        assert!(!credit(&db, "pay:1:0x1", A, 10.0, "payment", json!({})).await.unwrap());
        assert!(!credit(&db, "pay:8453:0xabc", A, 5000.0, "payment", json!({})).await.unwrap());
        let all = futures::future::join_all((0..20).map(|i| { let db = db.clone(); async move {
            let mut tx = db.begin().await.unwrap();
            let c = charge(&mut tx, &format!("many:{i}"), A, true, 10.0).await.unwrap();
            tx.commit().await.unwrap();
            c.paid
        } })).await;
        assert_eq!(all.iter().filter(|p| **p).count(), 7);
        assert_eq!(account(&db, A).await.unwrap(), (0, 6.5));
        let c = changed(&db).await.unwrap();
        assert_eq!(c.len(), 1);
        copied(&db, A, c[0].3).await.unwrap();
        assert!(changed(&db).await.unwrap().is_empty());
    }
}
