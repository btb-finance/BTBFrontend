//! Followed pools: the pools a person wants to come back to, with their figures now and what changed since.
//!
//! - `pools_by_key` answers for any list of pools in one go and stores nothing. A browser that keeps its own list asks it.
//! - `follow_pools`, `unfollow_pools` and `followed_pools` keep the list in an account. Whose account is never an argument:
//!   it is the owner of the key or session the request came with (`as_owner`), and without one they refuse.
//! - A pool that left our list stays in a person's list and says so. A figure we do not have is null, never 0.
//!
//! Nothing is cached here: the lists live in Postgres (`followed_pools`, up to `LIMIT` rows an account), until unfollowed.

use crate::pools::{self, Pool};
use crate::snapshot::Snapshot;
use crate::tools::{bad, opt_str, Ctx, ToolError};
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Map, Value};
use sqlx::postgres::PgPool;
use std::collections::{HashMap, HashSet};

/// Pools an account, a browser or one call can hold.
pub const LIMIT: usize = 200;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS followed_pools (owner text NOT NULL, pool text NOT NULL, followed_at bigint NOT NULL, seen jsonb, PRIMARY KEY (owner, pool))";

tokio::task_local! {
    /// The account behind the request being answered.
    static OWNER: String;
}

/// Answers a request in the name of the account that has just proven itself, by its key or its session.
pub async fn as_owner<F: Future>(account: &str, f: F) -> F::Output {
    OWNER.scope(account.to_lowercase(), f).await
}

/// PSX Lens accounts are left out: their name here is an email address an app can set, so it proves nothing.
fn may_own(account: &str) -> bool {
    !account.is_empty() && !account.starts_with("psx:")
}

pub(crate) fn owner() -> Result<String, ToolError> {
    OWNER.try_with(|o| o.clone()).ok().filter(|o| may_own(o)).ok_or_else(|| ToolError("Followed pools belong to an account. Send your BTB key (btb_...) as x-api-key, or add it to the connector address: https://btb.finance/?key=btb_... Get a free key at https://btb.finance/account. Without an account, pools_by_key answers for any list of pools.".into()))
}

const NO_STORE: &str = "Followed pools cannot be saved on this server right now. pools_by_key still answers for any list of pools.";

fn failed(e: sqlx::Error) -> ToolError {
    tracing::warn!(error = %e, "followed pools");
    ToolError("Your followed pools did not load. Try again in a minute.".into())
}

pub async fn init(db: &Option<PgPool>) {
    if let Some(db) = db && let Err(e) = sqlx::query(SCHEMA).execute(db).await {
        tracing::error!(error = %e, "followed pools table");
    }
}

// ---- one followed pool ----

#[derive(Clone, Debug, PartialEq)]
struct Item {
    pool: String,
    /// Unix seconds; None for a pool only asked about.
    at: Option<i64>,
    /// The figures when it was followed (`figures`), or null.
    then: Value,
}

fn iso(at: i64) -> Value {
    chrono::DateTime::from_timestamp(at, 0).map_or(Value::Null, |d| json!(d.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
}

fn time(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|d| d.timestamp()))
}

/// "chain:id" in the one way we write it, or None when it cannot be a pool.
fn clean_key(raw: &str) -> Option<String> {
    let (chain, id) = raw.trim().split_once(':')?;
    let chain = pools::chain_key(chain);
    let fits = (1..=40).contains(&chain.len()) && (8..=100).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric());
    fits.then(|| if chain == "solana" { format!("{chain}:{id}") } else { format!("{chain}:{}", id.to_lowercase()) })
}

/// Figures handed back by a caller: only what `figures` writes, in the shape it writes it.
fn clean_then(v: &Value) -> Value {
    let n = |k: &str, min: f64| v[k].as_f64().filter(|x| x.is_finite() && *x >= min && x.abs() < 1e15).map_or(Value::Null, pools::num);
    let pair: String = v["pair"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(60).collect();
    let risk = v["risk"].as_str().filter(|r| matches!(*r, "A" | "B" | "C" | "D" | "E"));
    let out = json!({ "pair": if pair.is_empty() { Value::Null } else { json!(pair) }, "tvlUsd": n("tvlUsd", 0.0), "volume24hUsd": n("volume24hUsd", 0.0), "realAprPct": n("realAprPct", -1e9), "risk": risk });
    if out.as_object().is_some_and(|m| m.values().all(Value::is_null)) { Value::Null } else { out }
}

/// The list a caller sent: keys, or whole records as `followed_pools` gives them. Also what could not be read.
fn items(a: &Map<String, Value>, now: i64) -> Result<(Vec<Item>, Vec<String>), ToolError> {
    let list: Vec<Value> = match (a.get("pools"), a.get("pool")) {
        (Some(Value::Array(l)), _) => l.clone(),
        (Some(Value::String(s)), _) | (None, Some(Value::String(s))) => s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(|x| json!(x)).collect(),
        (None, Some(v @ Value::Object(_))) => vec![v.clone()],
        _ => return Err(bad("pools must be a list of pool keys like \"base:0x...\"")),
    };
    if list.is_empty() || list.len() > LIMIT {
        return Err(bad(format!("pools must list 1 to {LIMIT} pools")));
    }
    let (mut out, mut unread): (Vec<Item>, Vec<String>) = (vec![], vec![]);
    for v in &list {
        let raw = v.as_str().or_else(|| v["pool"].as_str()).unwrap_or("");
        let Some(pool) = clean_key(raw) else {
            unread.push(raw.chars().take(120).collect());
            continue;
        };
        let at = time(&v["followedAt"]).filter(|t| *t > 0).map(|t| t.min(now));
        let item = Item { pool, at, then: if v.is_object() { clean_then(&v["then"]) } else { Value::Null } };
        match out.iter_mut().find(|i| i.pool == item.pool) {
            // Named twice: the older record knows more.
            Some(i) => if item.at.is_some_and(|t| i.at.is_none_or(|o| t < o)) { *i = item },
            None => out.push(item),
        }
    }
    Ok((out, unread))
}

// ---- figures ----

/// Pools by key, found in one pass over the list. The biggest wins when two share a key, as in `find_pool`.
fn find<'a>(snap: &'a Snapshot, items: &[Item]) -> HashMap<String, &'a Pool> {
    let split = |k: &str| k.split_once(':').map(|(c, id)| (pools::chain_key(c), id.to_lowercase()));
    let want: HashMap<String, Vec<(String, &str)>> = items.iter().filter_map(|i| split(&i.pool).map(|(c, id)| (id, (c, i.pool.as_str())))).fold(HashMap::new(), |mut m, (id, x)| { m.entry(id).or_default().push(x); m });
    let mut out: HashMap<String, &Pool> = HashMap::new();
    for p in &snap.pools {
        let Some(l) = want.get(&p.id.to_lowercase()) else { continue };
        for (_, key) in l.iter().filter(|(c, _)| *c == pools::chain_key(&p.chain)) {
            if out.get(*key).is_none_or(|o| p.tvl() > o.tvl()) {
                out.insert(key.to_string(), p);
            }
        }
    }
    out
}

/// What is kept about a pool when it is followed, to say later what changed.
fn figures(row: &Value) -> Value {
    let real = [&row["realApr"]["aprPct"], &row["realStakedApr"]["aprPct"]].into_iter().filter_map(|v| v.as_f64()).reduce(f64::max);
    json!({ "pair": row["pair"], "tvlUsd": row["tvlUsd"], "volume24hUsd": row["volume24hUsd"], "realAprPct": pools::opt_num(real), "risk": row["risk"] })
}

/// The change from then to now. Null where one of the two is not known.
fn change(then: &Value, now: &Value) -> Value {
    let pct = |k: &str| match (then[k].as_f64(), now[k].as_f64()) {
        (Some(a), Some(b)) if a > 0.0 => pools::num(((b / a - 1.0) * 1000.0).round() / 10.0),
        _ => Value::Null,
    };
    let points = match (then["realAprPct"].as_f64(), now["realAprPct"].as_f64()) {
        (Some(a), Some(b)) => pools::num(((b - a) * 100.0).round() / 100.0),
        _ => Value::Null,
    };
    let risk = match (then["risk"].as_str(), now["risk"].as_str()) {
        (Some(a), Some(b)) => json!(if a == b { "same" } else if a < b { "worse" } else { "better" }),
        _ => Value::Null,
    };
    json!({ "tvlPct": pct("tvlUsd"), "volume24hPct": pct("volume24hUsd"), "realAprPoints": points, "risk": risk })
}

/// One pool as a short row: who it is and the figures now, each null when not known.
fn row(p: &Pool) -> Value {
    let b = pools::brief(p, pools::pool_risk_ref(p));
    let mut m = Map::new();
    for k in ["key", "pair", "tokenLogos", "chain", "chainLogo", "dex", "dexLogo", "feePct", "volume24hUsd", "fees24hUsd", "realApr", "realStakedApr", "risk", "riskScore", "stablePair", "canAddOnBtb", "statsUpdatedAt", "link"] {
        if let Some(v) = b.get(k) { m.insert(k.into(), v.clone()); }
    }
    // `brief` counts a missing size as 0.
    m.insert("tvlUsd".into(), p.tvl_usd.filter(|t| *t > 0.0).map_or(Value::Null, |_| b["tvlUsd"].clone()));
    Value::Object(m)
}

/// The name of a pool's chain as other pools there have it; the short one when we list none.
fn chain_name<'a>(snap: &'a Snapshot, key: &'a str) -> &'a str {
    let slug = key.split(':').next().unwrap_or("");
    snap.pools.iter().find(|p| pools::chain_slug(&p.chain) == slug).map_or(slug, |p| p.chain.as_str())
}

fn rows(snap: &Snapshot, items: &[Item]) -> Vec<Value> {
    let found = find(snap, items);
    items.iter().map(|i| {
        let mut r = match found.get(&i.pool) {
            Some(p) => {
                let mut r = row(p);
                r["listed"] = json!(true);
                r["now"] = figures(&r);
                r
            }
            None => json!({
                "key": i.pool, "pair": i.then["pair"], "chain": chain_name(snap, &i.pool), "listed": false, "now": null,
                "note": "This pool is not in our list now. It may be closed, or too small to be listed."
            }),
        };
        if let Some(at) = i.at {
            r["followedAt"] = iso(at);
            r["then"] = i.then.clone();
            r["change"] = if i.then.is_null() || r["now"].is_null() { Value::Null } else { change(&i.then, &r["now"]) };
        }
        r
    }).collect()
}

fn answer(snap: &Snapshot, items: &[Item]) -> Value {
    let list = rows(snap, items);
    let gone: Vec<&Value> = list.iter().filter(|r| r["listed"] == false).map(|r| &r["key"]).collect();
    json!({ "updatedAt": snap.updated_at.and_then(|ms| chrono::DateTime::from_timestamp_millis(ms as i64)).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()), "count": list.len(), "notListed": gone, "pools": list })
}

fn by_key(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let (list, unread) = items(a, now())?;
    if list.is_empty() {
        return Err(bad("no pool key could be read. A key is a chain and the pool's address or id, like \"base:0x...\""));
    }
    let mut v = answer(snap, &list);
    if !unread.is_empty() { v["notRead"] = json!(unread); }
    Ok(v)
}

// ---- the saved list ----

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

async fn load(db: &PgPool, owner: &str) -> Result<Vec<Item>, sqlx::Error> {
    let l: Vec<(String, i64, Option<Value>)> = sqlx::query_as("SELECT pool, followed_at, seen FROM followed_pools WHERE owner = $1 ORDER BY followed_at DESC, pool").bind(owner).fetch_all(db).await?;
    Ok(l.into_iter().map(|(pool, at, seen)| Item { pool, at: Some(at), then: seen.unwrap_or(Value::Null) }).collect())
}

#[derive(Default, Debug, PartialEq)]
struct Saved {
    new: Vec<String>,
    already: Vec<String>,
    /// No room left in the account.
    full: Vec<String>,
}

/// Adds to one account's list. A pool already there keeps the older of the two records.
async fn save(db: &PgPool, owner: &str, list: &[Item], now: i64) -> Result<Saved, sqlx::Error> {
    let mut tx = db.begin().await?;
    // One change at a time per account, so two devices together cannot pass the limit.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('followed:' || $1, 0))").bind(owner).execute(&mut *tx).await?;
    let have: HashSet<String> = sqlx::query_scalar::<_, String>("SELECT pool FROM followed_pools WHERE owner = $1").bind(owner).fetch_all(&mut *tx).await?.into_iter().collect();
    let mut out = Saved::default();
    let (mut keys, mut times, mut seen) = (vec![], vec![], vec![]);
    for i in list {
        if have.contains(&i.pool) {
            out.already.push(i.pool.clone());
        } else if have.len() + out.new.len() < LIMIT {
            out.new.push(i.pool.clone());
        } else {
            out.full.push(i.pool.clone());
            continue;
        }
        keys.push(i.pool.as_str());
        times.push(i.at.unwrap_or(now));
        seen.push((!i.then.is_null()).then(|| i.then.to_string()));
    }
    sqlx::query(
        "INSERT INTO followed_pools (owner, pool, followed_at, seen) SELECT $1, k, t, s::jsonb FROM UNNEST($2::text[], $3::bigint[], $4::text[]) AS x(k, t, s)
         ON CONFLICT (owner, pool) DO UPDATE SET followed_at = EXCLUDED.followed_at, seen = EXCLUDED.seen WHERE EXCLUDED.followed_at < followed_pools.followed_at",
    )
    .bind(owner).bind(&keys).bind(&times).bind(&seen).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(out)
}

/// Takes pools off one account's list and gives back their records, so the step can be undone.
async fn remove(db: &PgPool, owner: &str, keys: &[String]) -> Result<Vec<Item>, sqlx::Error> {
    let l: Vec<(String, i64, Option<Value>)> = sqlx::query_as("DELETE FROM followed_pools WHERE owner = $1 AND pool = ANY($2) RETURNING pool, followed_at, seen").bind(owner).bind(keys).fetch_all(db).await?;
    Ok(l.into_iter().map(|(pool, at, seen)| Item { pool, at: Some(at), then: seen.unwrap_or(Value::Null) }).collect())
}

fn record(i: &Item) -> Value {
    json!({ "pool": i.pool, "followedAt": i.at.map(iso), "then": i.then })
}

async fn follow(a: &Map<String, Value>, ctx: &Ctx<'_>, db: &PgPool, me: &str) -> Result<Value, ToolError> {
    let (mut list, mut unknown) = items(a, now())?;
    let found = find(ctx.snap, &list);
    // A record from an earlier list is kept even when its pool is gone; a bare key has to be a pool we know.
    list.retain(|i| {
        let ok = i.at.is_some() || found.contains_key(&i.pool);
        if !ok { unknown.push(i.pool.clone()); }
        ok
    });
    for i in list.iter_mut().filter(|i| i.at.is_none()) {
        i.then = found.get(&i.pool).map_or(Value::Null, |p| figures(&row(p)));
    }
    if list.is_empty() {
        return Err(ToolError(format!("Pool not found: {}. Use keys from search_pools or top_pools.", unknown.join(", "))));
    }
    let s = save(db, me, &list, now()).await.map_err(failed)?;
    if s.new.is_empty() && s.already.is_empty() {
        return Err(ToolError(format!("You follow {LIMIT} pools, the most one account can follow. Unfollow one first.")));
    }
    let mut v = json!({ "followed": s.new, "alreadyFollowed": s.already, "limit": LIMIT });
    if !unknown.is_empty() { v["notFound"] = json!(unknown); }
    if !s.full.is_empty() {
        v["note"] = json!(format!("{} not saved: one account can follow up to {LIMIT} pools.", s.full.len()));
        v["notSaved"] = json!(s.full);
    }
    Ok(v)
}

async fn unfollow(a: &Map<String, Value>, db: &PgPool, me: &str) -> Result<Value, ToolError> {
    let (list, unread) = items(a, now())?;
    let keys: Vec<String> = list.into_iter().map(|i| i.pool).collect();
    let gone = remove(db, me, &keys).await.map_err(failed)?;
    let not: Vec<&String> = keys.iter().filter(|k| !gone.iter().any(|g| g.pool == **k)).chain(&unread).collect();
    Ok(json!({ "unfollowed": gone.iter().map(record).collect::<Vec<_>>(), "notFollowed": not, "undo": "Send the records in unfollowed to follow_pools to follow them again from the same day." }))
}

async fn list(a: &Map<String, Value>, ctx: &Ctx<'_>, db: &PgPool, me: &str) -> Result<Value, ToolError> {
    let mut l = load(db, me).await.map_err(failed)?;
    let total = l.len();
    if let Some(one) = opt_str(a, "pool")? {
        let key = clean_key(&one).ok_or_else(|| bad("pool must be a key like \"base:0x...\""))?;
        l.retain(|i| i.pool == key);
    }
    let mut v = answer(ctx.snap, &l);
    v["total"] = json!(total);
    v["limit"] = json!(LIMIT);
    Ok(v)
}

pub const TOOLS: [&str; 3] = ["follow_pools", "unfollow_pools", "followed_pools"];

pub async fn dispatch(name: &str, a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if name == "pools_by_key" {
        return by_key(a, ctx.snap);
    }
    let me = owner()?;
    let db = ctx.index.db.as_ref().ok_or_else(|| ToolError(NO_STORE.into()))?;
    match name {
        "follow_pools" => follow(a, ctx, db, &me).await,
        "unfollow_pools" => unfollow(a, db, &me).await,
        _ => list(a, ctx, db, &me).await,
    }
}

pub fn definitions(read: &Value) -> Vec<Value> {
    let write = json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false });
    let list = |what: &str| json!({ "type": "array", "minItems": 1, "maxItems": LIMIT, "description": what,
        "items": { "anyOf": [{ "type": "string" }, { "type": "object", "properties": { "pool": { "type": "string" }, "followedAt": { "type": "string" }, "then": { "type": "object" } }, "required": ["pool"] }] } });
    vec![
        json!({ "name": "pools_by_key", "title": "Many pools in one call",
            "description": format!("The figures of up to {LIMIT} pools in one call: size, 24h volume and fees, the real 30 day result and the risk grade. Send a key with followedAt and then (the figures you saved) to get what changed since. A pool that left our list comes back with listed: false. Nothing is stored."),
            "inputSchema": { "type": "object", "properties": { "pools": list("Pool keys like \"base:0x...\", or records {pool, followedAt, then}.") }, "required": ["pools"] }, "annotations": read }),
        json!({ "name": "follow_pools", "title": "Follow pools",
            "description": format!("Save pools to the followed list of the account whose key you call with, with today's figures to compare against later. Up to {LIMIT} an account. Needs a BTB key."),
            "inputSchema": { "type": "object", "properties": { "pools": list("Pool keys like \"base:0x...\". Records from unfollow_pools or a browser list {pool, followedAt, then} keep their day.") }, "required": ["pools"] }, "annotations": write }),
        json!({ "name": "unfollow_pools", "title": "Unfollow pools",
            "description": "Take pools off the followed list of the account whose key you call with. Answers with their records: send them to follow_pools to undo. Needs a BTB key.",
            "inputSchema": { "type": "object", "properties": { "pools": list("Pool keys like \"base:0x...\".") }, "required": ["pools"] }, "annotations": write }),
        json!({ "name": "followed_pools", "title": "Followed pools",
            "description": "The pools the account of your key follows: size, 24h volume, the real 30 day result and the risk grade now, the same figures on the day it was followed, and the change. Needs a BTB key.",
            "inputSchema": { "type": "object", "properties": { "pool": { "type": "string", "description": "Only this pool, to see whether it is followed." } } }, "annotations": write }),
    ]
}

// ---- HTTP ----

/// Whether this visitor's list can live in their account: signed in, and there is a database.
pub fn account_of(app: &crate::App, h: &HeaderMap) -> Option<String> {
    app.index.db.as_ref()?;
    crate::accounts::session_wallet(h).filter(|w| may_own(w))
}

/// GET, POST and DELETE /api/v1/followed-pools: the list, follow, unfollow. With a key as any other call, or for the
/// person signed in on the site. A session only comes with requests from the site itself (SameSite), and a GET changes nothing.
pub async fn http(State(app): State<crate::App>, method: Method, uri: axum::http::Uri, h: HeaderMap, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    let tool = match method {
        Method::POST => "follow_pools",
        Method::DELETE => "unfollow_pools",
        _ => "followed_pools",
    };
    let body = Some(body).filter(|b| !b.is_empty());
    if crate::has_api_key(&h, &q) {
        return crate::rest(app, tool, &[], HashMap::new(), q, body, h, method, uri).await;
    }
    let Some(me) = crate::accounts::session_wallet(&h) else {
        return crate::rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in at /account first, or send your BTB key as x-api-key.");
    };
    if let Err(wait) = crate::take_limited(&app, &format!("follow:{me}"), crate::KEY_PER_MINUTE) {
        let mut r = crate::rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Too many changes. Retry in {wait}s."));
        r.headers_mut().insert("retry-after", wait.into());
        return r;
    }
    let meta = crate::req_meta(&h, "session", Some(me.clone()));
    as_owner(&me, crate::rest_inner(app, tool, &[], HashMap::new(), q, body, &meta)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "base:0x6c561b446416e1a00e8e93e221854d6ea4171372";
    const NOW: i64 = 1_798_000_000;

    fn m(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }
    fn pool(chain: &str, id: &str, tvl: Option<f64>, vol: Option<f64>) -> Pool {
        Pool { id: id.into(), pair: "WETH-USDC".into(), chain: chain.into(), tvl_usd: tvl, volume_24h_usd: vol, ..Pool::default() }
    }
    fn snap(pools: Vec<Pool>) -> Snapshot { Snapshot { pools, updated_at: Some(NOW as f64 * 1000.0), chains: vec![] } }

    #[test]
    fn a_key_has_one_spelling() {
        assert_eq!(clean_key(" Base:0x6C561B446416E1A00e8e93e221854d6ea4171372 ").as_deref(), Some(A));
        assert_eq!(clean_key("bsc:0xabcdef01").as_deref(), Some("bnbchain:0xabcdef01"));
        assert_eq!(clean_key("solana:AbCdEfGh123").as_deref(), Some("solana:AbCdEfGh123"), "Solana addresses keep their letters");
        for x in ["", "base", "base:", "base:0x1", ":0x6c561b446416", "base:0x6c561b44<script>", "base:0x6c561b44 6416", "base:a:bcdefghijk", &format!("base:{}", "a".repeat(101))] {
            assert!(clean_key(x).is_none(), "{x}");
        }
    }

    #[test]
    fn wrong_lists_are_refused_and_odd_ones_reported() {
        for v in [json!({}), json!({ "pools": [] }), json!({ "pools": 5 }), json!({ "pools": vec![A; LIMIT + 1] })] {
            assert!(items(&m(v.clone()), NOW).unwrap_err().0.starts_with("Input validation error"), "{v}");
        }
        let (l, unread) = items(&m(json!({ "pools": [A, 7, null, "nonsense", { "pool": A, "followedAt": 1_797_000_000, "then": { "tvlUsd": 5 } }] })), NOW).map_err(|e| e.0).unwrap();
        assert_eq!((l.len(), l[0].at, unread.len()), (1, Some(1_797_000_000), 3), "the older record of the same pool wins");
        assert_eq!(items(&m(json!({ "pools": format!("{A}, base:0xabcdef01") })), NOW).map_err(|e| e.0).unwrap().0.len(), 2, "a GET sends them with commas");
        assert_eq!(items(&m(json!({ "pools": [{ "pool": A, "followedAt": "2099-01-01T00:00:00Z" }] })), NOW).map_err(|e| e.0).unwrap().0[0].at, Some(NOW), "no day in the future");
    }

    #[test]
    fn figures_from_outside_are_cleaned() {
        let v = clean_then(&json!({ "pair": "A\u{0}-B", "tvlUsd": -5, "volume24hUsd": "many", "realAprPct": -12.5, "risk": "Z", "extra": "x" }));
        assert_eq!(v, json!({ "pair": "A-B", "tvlUsd": null, "volume24hUsd": null, "realAprPct": -12.5, "risk": null }));
        assert!(clean_then(&json!("text")).is_null() && clean_then(&json!({ "risk": 5 })).is_null());
        assert_eq!(clean_then(&json!({ "pair": "x".repeat(500) }))["pair"].as_str().unwrap().len(), 60);
    }

    #[test]
    fn what_changed_is_only_said_when_both_are_known() {
        let then = json!({ "tvlUsd": 100, "volume24hUsd": 0, "realAprPct": 10.0, "risk": "B" });
        assert_eq!(change(&then, &json!({ "tvlUsd": 150, "volume24hUsd": 9, "realAprPct": 7.5, "risk": "C" })), json!({ "tvlPct": 50, "volume24hPct": null, "realAprPoints": -2.5, "risk": "worse" }));
        assert_eq!(change(&then, &json!({ "tvlUsd": null, "risk": "A" })), json!({ "tvlPct": null, "volume24hPct": null, "realAprPoints": null, "risk": "better" }));
    }

    #[test]
    fn a_gone_pool_stays_and_an_unknown_figure_is_not_zero() {
        let s = snap(vec![pool("Base", "0x6C561b446416e1a00e8e93e221854d6ea4171372", Some(150.0), Some(20.0)), pool("Ethereum", "0x6c561b446416e1a00e8e93e221854d6ea4171372", Some(9e9), None), pool("Base", "0xabcdef01", None, None)]);
        let gone = json!({ "pool": "base:0xdeadbeef00", "followedAt": 1_797_000_000, "then": { "pair": "OLD-ONE", "tvlUsd": 5 } });
        let v = by_key(&m(json!({ "pools": [gone, "base:0xabcdef01", { "pool": A, "followedAt": 1_797_000_000, "then": { "tvlUsd": 100 } }, "junk"] })), &s).map_err(|e| e.0).unwrap();
        let l = v["pools"].as_array().unwrap();
        assert_eq!((l.len(), &v["notListed"], &v["notRead"]), (3, &json!(["base:0xdeadbeef00"]), &json!(["junk"])));
        assert!(l[0]["listed"] == false && l[0]["pair"] == "OLD-ONE" && l[0]["chain"] == "Base" && l[0]["change"].is_null() && l[0]["tvlUsd"].is_null(), "{}", l[0]);
        assert!(l[1]["listed"] == true && l[1]["tvlUsd"].is_null() && l[1]["volume24hUsd"].is_null() && l[1]["realApr"].is_null() && l[1].get("change").is_none(), "{}", l[1]);
        assert!(l[2]["change"]["tvlPct"] == 50 && l[2]["chain"] == "Base", "the pool of the same address on another chain is not it: {}", l[2]);
        assert!(by_key(&m(json!({ "pools": ["junk"] })), &s).is_err());
    }

    /// The account is never an argument, and a PSX Lens name is no proof.
    #[tokio::test]
    async fn only_the_owner_of_the_request() {
        assert!(owner().is_err());
        assert_eq!(as_owner("0xAB", async { owner().ok() }).await.as_deref(), Some("0xab"));
        assert!(as_owner("psx:someone@example.com", async { owner().is_err() }).await && as_owner("", async { owner().is_err() }).await);
        for d in definitions(&json!({})) {
            let p = d["inputSchema"]["properties"].as_object().unwrap().clone();
            assert!(p.keys().all(|k| k == "pool" || k == "pools"), "{p:?}");
        }
    }

    /// Real Postgres, an empty database: FOLLOW_TEST_DB=postgres://... cargo test lists_never_mix -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn lists_never_mix() {
        let db = PgPool::connect(&std::env::var("FOLLOW_TEST_DB").unwrap()).await.unwrap();
        init(&Some(db.clone())).await;
        let it = |k: &str, at: i64, tvl: i64| Item { pool: k.into(), at: Some(at), then: json!({ "tvlUsd": tvl }) };
        let (x, y) = (it("base:0xaaaaaaaa", 100, 1), it("base:0xbbbbbbbb", 200, 2));
        assert_eq!(save(&db, "ann", &[x.clone(), y.clone()], NOW).await.unwrap().new.len(), 2);
        save(&db, "bob", &[it("base:0xaaaaaaaa", 50, 9)], NOW).await.unwrap();
        assert_eq!(remove(&db, "bob", &["base:0xbbbbbbbb".into()]).await.unwrap(), vec![], "nobody removes from another list");
        assert_eq!(load(&db, "ann").await.unwrap(), vec![y.clone(), x.clone()]);
        // Joining: the older record wins, a newer one changes nothing.
        let s = save(&db, "ann", &[it("base:0xaaaaaaaa", 40, 7), it("base:0xbbbbbbbb", 900, 7), it("base:0xcccccccc", 300, 3)], NOW).await.unwrap();
        assert_eq!((s.new.len(), s.already.len()), (1, 2));
        let l = load(&db, "ann").await.unwrap();
        assert_eq!(l.iter().map(|i| (i.at.unwrap(), i.then["tvlUsd"].as_i64().unwrap())).collect::<Vec<_>>(), vec![(300, 3), (200, 2), (40, 7)]);
        // Undo brings back the same record.
        let gone = remove(&db, "ann", &["base:0xcccccccc".into()]).await.unwrap();
        save(&db, "ann", &gone, NOW).await.unwrap();
        assert_eq!(load(&db, "ann").await.unwrap(), l);
        // Two devices at once do not pass the limit, and the rest is named.
        let many = |c: char| (0..150).map(|n| it(&format!("base:0x{c}{n:08}"), n, 1)).collect::<Vec<_>>();
        let (l1, l2) = (many('d'), many('e'));
        let (a, b) = tokio::join!(save(&db, "eve", &l1, NOW), save(&db, "eve", &l2, NOW));
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!((a.new.len() + b.new.len(), a.full.len() + b.full.len()), (LIMIT, 100));
        assert_eq!(load(&db, "eve").await.unwrap().len(), LIMIT);
        assert_eq!(load(&db, "bob").await.unwrap().len(), 1);
    }
}
