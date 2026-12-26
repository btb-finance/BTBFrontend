//! Smart LPs: the positions that stayed in range and beat just holding the two tokens, found and measured from the chain
//! (a port of src/lib/smartLps.ts and convex/smartLpsActions.ts).
//!
//! 1. Find. A position manager's mint shows on the pool as `Mint` (owner = the manager) and on the manager as
//!    `IncreaseLiquidity` (with the position's number) in the same transaction. Read for the busiest pools of a chain, from
//!    a saved block on, a part of a day at a time.
//! 2. Measure. A position whose liquidity did not change earned exactly L x (fee growth inside its range now, minus when
//!    it was first seen), however often its owner collected. So one snapshot per position is enough. One whose liquidity
//!    changed starts a new window.
//!
//! One chain at a time, once a day each. What is followed (state) stays in Postgres, or in the data folder without one,
//! and is only in memory while its chain runs; the rankings are kept in memory. A step whose logs, receipts or position
//! reads are not complete leaves the saved block where it was.
//!
//! Until a chain's own scan has results, the last list of the old job is shown with its own date.

mod logs;
#[cfg(test)]
mod tests;

use super::*;
use crate::launchpads::{calldata, unhex, T};
use alloy_primitives::{Address, B256};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use logs::{Log, Sources, TOGETHER};
use serde_json::json;
use sqlx::PgPool;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

const MINT: &str = "0x7a53080ba414158be7ec69b987b5fb7d07dee101fe85488f0853ae16239d0bde";
const BURN: &str = "0x0c396cd989a39f4459b5fa1aed6a9a8dcdbc45908acfd67e028cd568da98982c";
const MULTICALL3: &str = "0xca11bde05977b3631167028862be2a173976ca11";

const POOLS_PER_CHAIN: usize = 20;
/// Shortest window shown as a result: fewer days says little.
const MIN_WINDOW_DAYS: f64 = 2.5;
/// What makes an LP "smart" here: mostly in range, big enough to matter.
const SMART_MIN_IN_RANGE: f64 = 70.0;
const SMART_MIN_USD: f64 = 500.0;
/// Positions worth less than this are not followed at all.
const TRACK_MIN_USD: f64 = 100.0;
const SHOWN_PER_POOL: usize = 10;

/// How far a first scan looks back: further where Blockscout reads any range at once.
const BACK_BLOCKSCOUT: i64 = 30;
const BACK_NODES: i64 = 7;
/// Logs are read up to this far behind the newest block, so every node has them.
const BEHIND_SECS: f64 = 900.0;
/// No new step starts after this much of a run.
const BUDGET: Duration = Duration::from_mins(4);
const STEP_LIMIT: Duration = Duration::from_mins(5);
const MEASURE_LIMIT: Duration = Duration::from_mins(12);
/// Most positions followed on one chain (about 250 bytes each); over it the smallest go.
const MOST_TRACKED: usize = 20_000;
/// A step with more mints or receipts than this is done in smaller parts.
const MOST_MINTS: usize = 60_000;
const MOST_RECEIPTS: usize = 1_000;
/// Up to this many mints, asking for each one's transaction costs less than reading what was taken back.
const FEW: usize = 40;
/// Positions read together.
const CHUNK: usize = 100;
/// Between two groups of reads, so requests of people go first.
const PAUSE: Duration = Duration::from_millis(150);

/// Chains where only mints through these managers are looked at: bots mint thousands of times a day there. Everywhere
/// else any contract that numbers its positions counts.
const ONLY_KNOWN: &[i64] = &[8453, 56];

// ---- what is kept ----

type Key = (Address, u64);

/// One followed position: its range and the snapshot its window starts from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Track {
    id: u64,
    npm: Address,
    pool: Address,
    tl: i32,
    tu: i32,
    /// Liquidity at the snapshot; a change starts a new window.
    l: U256,
    /// Snapshot time (ms), fee growth inside, seconds inside, sqrt price, tick.
    t0: i64,
    f0: U256,
    f1: U256,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    s0: Option<u64>,
    sp0: f64,
    tick0: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<Address>,
}

impl Track {
    fn key(&self) -> Key {
        (self.npm, self.id)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    /// The last block whose mints were read.
    cursor: Option<u64>,
    /// Blocks per step, smaller after one that failed or took long.
    step: u64,
    tracked: Vec<Track>,
}

/// One position in the list, as the old job wrote it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SmartLp {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<String>,
    /// Range edges in % from the price when the window started, and in ticks from the tick then.
    low_pct: f64,
    high_pct: f64,
    d_lo: f64,
    d_hi: f64,
    days: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_range_pct: Option<f64>,
    fee_apr: f64,
    /// Fees plus the price move against holding, over the window (%).
    net_pct: f64,
    net_apr: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value_usd: Option<f64>,
    now_in_range: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct PoolSmart {
    tracked: f64,
    measured: f64,
    smart: f64,
    top: Vec<SmartLp>,
}
type Results = HashMap<String, PoolSmart>;

/// What is known of a chain between two runs.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Kept {
    results: Results,
    /// When they were measured (ms).
    at: i64,
    /// Measured here, not by the old job.
    own: bool,
    next_at: i64,
    fails: u32,
    /// Of the last run, for /health.
    #[serde(default)]
    seen: Value,
}

static KEPT: LazyLock<Mutex<BTreeMap<i64, Kept>>> = LazyLock::new(Default::default);
static DB: OnceLock<PgPool> = OnceLock::new();

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS smart_lps (chain_id bigint PRIMARY KEY, kept jsonb NOT NULL, state bytea, updated_at bigint NOT NULL)";
const FILE: &str = "smartlps";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The followed positions as compressed JSON, written and read as a stream so the text is never in memory whole.
fn pack(s: &State) -> Result<Vec<u8>, String> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    serde_json::to_writer(&mut gz, s).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}

fn unpack(b: &[u8]) -> Result<State, String> {
    serde_json::from_reader(std::io::BufReader::new(GzDecoder::new(b))).map_err(|e| e.to_string())
}

pub async fn init(db: &Option<PgPool>) {
    let kept = match db {
        Some(db) => {
            if let Err(e) = sqlx::query(SCHEMA).execute(db).await {
                tracing::warn!(error = %e, "smart LPs schema");
                return;
            }
            let _ = DB.set(db.clone());
            read_kept(db).await
        }
        None => Ok(crate::persist::load::<BTreeMap<i64, Kept>>(FILE).unwrap_or_default()),
    };
    match kept {
        Ok(k) => *KEPT.lock().unwrap() = k,
        Err(e) => tracing::warn!(error = %e, "smart LPs could not be loaded"),
    }
}

async fn read_kept(db: &PgPool) -> Result<BTreeMap<i64, Kept>, String> {
    let rows: Vec<(i64, Value)> = sqlx::query_as("SELECT chain_id, kept FROM smart_lps").fetch_all(db).await.map_err(|e| e.to_string())?;
    rows.into_iter().map(|(c, v)| Ok((c, serde_json::from_value(v).map_err(|e| e.to_string())?))).collect()
}

/// Err when it could not be read, which is not the same as a chain never scanned.
async fn load_state(chain: i64) -> Result<State, String> {
    let Some(db) = DB.get() else { return Ok(crate::persist::load(&format!("{FILE}_{chain}")).unwrap_or_default()) };
    let b: Option<Option<Vec<u8>>> = sqlx::query_scalar("SELECT state FROM smart_lps WHERE chain_id = $1").bind(chain).fetch_optional(db).await.map_err(|e| e.to_string())?;
    b.flatten().map_or(Ok(State::default()), |b| tokio::task::block_in_place(|| unpack(&b)))
}

/// The state and what is shown, in one step. The state stays as it was when None.
async fn save(chain: i64, kept: &Kept, state: Option<&State>) -> Result<(), String> {
    match DB.get() {
        Some(db) => {
            let packed = state.map(|s| tokio::task::block_in_place(|| pack(s))).transpose()?;
            sqlx::query("INSERT INTO smart_lps (chain_id, kept, state, updated_at) VALUES ($1, $2, $3, $4) ON CONFLICT (chain_id) DO UPDATE SET kept = $2, state = coalesce($3, smart_lps.state), updated_at = $4")
                .bind(chain)
                .bind(serde_json::to_value(kept).map_err(|e| e.to_string())?)
                .bind(packed)
                .bind(now_ms())
                .execute(db)
                .await
                .map_err(|e| e.to_string())?;
            KEPT.lock().unwrap().insert(chain, kept.clone());
        }
        None => {
            if let Some(s) = state {
                crate::persist::save(&format!("{FILE}_{chain}"), s);
            }
            let all = {
                let mut g = KEPT.lock().unwrap();
                g.insert(chain, kept.clone());
                g.clone()
            };
            crate::persist::save(FILE, &all);
        }
    }
    Ok(())
}

// ---- what is shown ----

/// Every smart LP kept, best yearly result against holding first, and when each chain was measured. None before there is
/// anything.
pub fn top() -> Option<Value> {
    let g = KEPT.lock().unwrap();
    let mut all: Vec<(f64, Value)> = Vec::new();
    let mut dates = serde_json::Map::new();
    for (chain, k) in g.iter().filter(|(_, k)| k.at > 0) {
        dates.insert(chain.to_string(), json!(k.at));
        for (pool, r) in &k.results {
            for x in &r.top {
                let mut v = json!(x);
                v["chainId"] = json!(chain);
                v["pool"] = json!(pool);
                all.push((x.net_apr, v));
            }
        }
    }
    if dates.is_empty() {
        return None;
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let newest = g.values().map(|k| k.at).max();
    Some(json!({ "updatedAt": newest, "dates": dates, "lps": all.into_iter().map(|x| x.1).collect::<Vec<_>>() }))
}

/// (entries, bytes) in memory, for /health.
pub fn mem_stats() -> (usize, usize) {
    let g = KEPT.lock().unwrap();
    let n: usize = g.values().flat_map(|k| k.results.values()).map(|r| r.top.len()).sum();
    (n, n * (std::mem::size_of::<SmartLp>() + 60) + g.values().map(|k| k.results.len() * 120).sum::<usize>())
}

// ---- the old job's last list, once ----

/// Reads the last rankings of the old job (Convex), chain by chain with their own dates. Only while nothing is kept.
async fn take_over(http: &reqwest::Client, convex: &str) -> Result<usize, String> {
    let ask = |path: &'static str, args: Value| async move {
        let r = http.post(format!("{}/api/query", convex.trim_end_matches('/'))).json(&json!({ "path": path, "args": args, "format": "json" })).timeout(Duration::from_secs(20)).send().await.map_err(|e| e.without_url().to_string())?;
        let mut v: Value = r.json().await.map_err(|e| e.without_url().to_string())?;
        if v["status"] == "success" { Ok(v["value"].take()) } else { Err(format!("{path} did not answer")) }
    };
    // The list of all chains has one date for everything and stops at 200 rows, so each chain is asked for its own.
    let counts = ask("smartLps:counts", json!({})).await?;
    let mut pools: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for (c, p) in counts.as_object().into_iter().flatten().filter_map(|(k, _)| k.split_once(':')) {
        if let Ok(c) = c.parse() {
            pools.entry(c).or_default().push(p.to_string());
        }
    }
    let mut n = 0;
    for (chain, list) in pools {
        let mut results = Results::new();
        for part in list.chunks(20) {
            let v = ask("smartLps:forPools", json!({ "chainId": chain, "pools": part })).await?;
            results.extend(serde_json::from_value::<Results>(v).map_err(|e| e.to_string())?);
        }
        let at = ask("smartLps:forPool", json!({ "chainId": chain, "pool": list[0] })).await?["updatedAt"].as_f64().unwrap_or(0.0) as i64;
        if at == 0 {
            continue;
        }
        n += results.values().map(|r| r.top.len()).sum::<usize>();
        let kept = Kept { results, at, ..KEPT.lock().unwrap().get(&chain).cloned().unwrap_or_default() };
        save(chain, &kept, None).await?;
    }
    Ok(n)
}

/// Until something is shown, from there or from the first scan here. The scan does not wait for it.
async fn take_over_once(http: &reqwest::Client, convex: &str) {
    if KEPT.lock().unwrap().values().any(|k| k.at > 0) {
        return;
    }
    match take_over(http, convex).await {
        Ok(n) => tracing::info!(lps = n, "smart LPs: the old job's last list taken over"),
        Err(e) => tracing::warn!(error = %e, "smart LPs: the old list could not be read"),
    }
}

// ---- reading an old block ----

/// Nodes that proved to know the chain as it was at a block, and that block's time.
struct Past {
    nodes: Vec<&'static str>,
    time: u64,
}
tokio::task_local! { static PAST: Arc<Past>; }

const CLOCK: &str = "getCurrentBlockTimestamp()";

/// The answers of one aggregate3 call; None when it is cut short.
fn unbatch(b: &[u8], n: usize) -> Option<Vec<Option<Vec<u8>>>> {
    let at = |i: usize| b.get(i..i + 32).map(U256::from_be_slice).and_then(|x| usize::try_from(x).ok()).filter(|x| *x <= b.len());
    let base = at(0)? + 32;
    if at(base - 32)? != n {
        return None;
    }
    (0..n)
        .map(|i| {
            let el = base + at(base + 32 * i)?;
            let data = el + at(el + 32)?;
            let d = b.get(data + 32..data + 32 + at(data)?)?;
            Some((at(el)? == 1 && !d.is_empty()).then(|| d.to_vec()))
        })
        .collect()
}

/// The calls at an old block, from one node. The clock is asked along: the answer only counts when it is of that block.
async fn old_batch(http: &reqwest::Client, url: &str, calls: &[(String, Vec<u8>)], block: u64, time: u64) -> Option<Vec<Option<Vec<u8>>>> {
    let clock = (MULTICALL3.to_string(), call(CLOCK, &[]));
    let list = std::iter::once(&clock).chain(calls).map(|(to, d)| T::Tup(vec![T::Addr(to.clone()), T::Bool(true), T::Bytes(d.clone())])).collect();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": MULTICALL3, "data": calldata("aggregate3((address,bool,bytes)[])", &[T::Arr(list)]) }, format!("0x{block:x}")] });
    let v: Value = http.post(url).json(&body).timeout(Duration::from_secs(15)).send().await.ok()?.json().await.ok()?;
    let mut l = unbatch(&unhex(v["result"].as_str()?), calls.len() + 1)?;
    let said = l.remove(0).and_then(|b| word(&b, 0))?;
    (said == U256::from(time)).then_some(l)
}

/// rangeyield's reads at an old block, inside a snapshot of this job: straight to nodes known to have it, so the others
/// are not put to rest for not having it. None outside of one.
pub(super) async fn past(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: u64) -> Option<Vec<Option<Vec<u8>>>> {
    let p = PAST.try_with(Arc::clone).ok()?;
    let mut out = Vec::with_capacity(calls.len());
    for part in calls.chunks(200) {
        let mut got = None;
        'all: for round in 0..2 {
            for u in &p.nodes {
                got = old_batch(http, u, part, block, p.time).await;
                if got.is_some() {
                    break 'all;
                }
            }
            tokio::time::sleep(Duration::from_millis(800 * (round + 1))).await;
        }
        if got.is_none() {
            crate::missed::note(chain, "an old block");
        }
        out.extend(got.unwrap_or_else(|| vec![None; part.len()]));
    }
    Some(out)
}

/// The nodes that know the state at a block, the quickest first. None on a chain whose nodes forget.
async fn past_nodes(http: &reqwest::Client, chain: i64, block: u64, time: u64, pool: &str) -> Option<Arc<Past>> {
    let mut l = logs::candidates(chain);
    for (_, u) in crate::lphistory::KEEPERS.iter().filter(|k| k.0 == chain) {
        if !l.contains(u) {
            l.push(u);
        }
    }
    let ask = [(pool.to_string(), call("slot0()", &[]))];
    let ask = &ask;
    let mut good: Vec<(Duration, &'static str)> = futures::future::join_all(l.into_iter().map(|u| async move {
        let t = Instant::now();
        old_batch(http, u, ask, block, time).await?.remove(0).map(|_| (t.elapsed(), u))
    }))
    .await
    .into_iter()
    .flatten()
    .collect();
    good.sort();
    (!good.is_empty()).then(|| Arc::new(Past { nodes: good.into_iter().take(4).map(|x| x.1).collect(), time }))
}

/// (number, time) of a block, the newest when None.
async fn header(http: &reqwest::Client, chain: i64, block: Option<u64>) -> Option<(u64, u64)> {
    let tag = block.map_or("latest".into(), |b| format!("0x{b:x}"));
    let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": [tag, false] }), Duration::from_secs(12)).await.ok()?;
    let n = |k: &str| u64::from_str_radix(v["result"][k].as_str()?.trim_start_matches("0x"), 16).ok();
    Some((n("number")?, n("timestamp")?))
}

// ---- finding positions ----

/// Position managers that number positions, on the chains where only those count.
fn managers(chain: i64) -> Option<Vec<B256>> {
    ONLY_KNOWN.contains(&chain).then(|| {
        let mut l: Vec<B256> = crate::positions::DEXES.iter().filter(|d| d.chain == chain).filter_map(|d| Some(d.npm.parse::<Address>().ok()?.into_word())).collect();
        l.sort();
        l.dedup();
        l
    })
}

/// A position as found: the mint says pool and range, the manager its number.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Found {
    npm: Address,
    id: u64,
    pool: Address,
    tl: i32,
    tu: i32,
}

struct Mint {
    pool: Address,
    owner: Address,
    tl: i32,
    tu: i32,
    amount: U256,
    tx: B256,
    ix: u64,
    block: u64,
}

/// What a mint and the burn that takes all of it back have in common.
type Piece = (Address, Address, i32, i32, U256);
impl Mint {
    fn piece(&self) -> Piece {
        (self.pool, self.owner, self.tl, self.tu, self.amount)
    }
}

fn mint_of(l: &Log) -> Option<Mint> {
    let tick = |i: usize| i32::try_from(I256::from_be_bytes(l.topics.get(i)?.0)).ok();
    Some(Mint { pool: l.address, owner: Address::from_word(*l.topics.get(1)?), tl: tick(2)?, tu: tick(3)?, amount: l.data[1], block: l.block, tx: l.tx, ix: l.ix })
}

/// The number of the position of this mint: the manager's first event after it that names a position and the same
/// liquidity. That is IncreaseLiquidity, which Aero writes in another form than Uniswap (its positions were never found
/// by the old job).
fn number_of(m: &Mint, receipt: &[Log]) -> Option<u64> {
    let l = receipt.iter().filter(|l| l.address == m.owner && l.ix > m.ix && l.topics.len() == 2 && l.data[0] == m.amount).min_by_key(|l| l.ix)?;
    u64::try_from(U256::from_be_bytes(l.topics[1].0)).ok()
}

/// Leaves out mints whose range holds nothing of that owner any more: those positions are closed, and most mints of bots
/// are. A pool where no range at all shows liquidity keeps this another way, so nothing is left out there. Ranges that
/// all their positions together hold less than half of what is tracked in go too: no position there can be big enough.
async fn still_open(http: &reqwest::Client, chain: i64, mints: Vec<Mint>) -> Vec<Mint> {
    type Place = (Address, Address, i32, i32);
    let place = |m: &Mint| -> Place { (m.pool, m.owner, m.tl, m.tu) };
    let places: Vec<Place> = mints.iter().map(place).collect::<HashSet<_>>().into_iter().collect();
    let mut holds: HashMap<Place, U256> = HashMap::new();
    for part in places.chunks(CHUNK * 2) {
        let calls: Vec<(String, Vec<u8>)> = part
            .iter()
            .map(|(pool, owner, tl, tu)| {
                let mut k = owner.to_vec();
                k.extend(&tl.to_be_bytes()[1..]);
                k.extend(&tu.to_be_bytes()[1..]);
                (pool.to_string(), call("positions(bytes32)", &[crate::launchpads::keccak(&k)]))
            })
            .collect();
        for (p, r) in part.iter().zip(mc(http, chain, &calls, None).await) {
            if let Some(l) = r.and_then(|b| word(&b, 0)) {
                holds.insert(*p, l);
            }
        }
        tokio::time::sleep(PAUSE).await;
    }
    let known: HashSet<Address> = holds.iter().filter(|(_, l)| !l.is_zero()).map(|(p, _)| p.0).collect();
    let pools: Vec<Address> = known.iter().copied().collect();
    let usd = dollars(http, chain, &pools).await;
    let now = read_now(http, chain, &pools.iter().map(|a| YPool { id: a.to_string().to_lowercase(), v4: None, spacing: None, fee_tier: None }).collect::<Vec<_>>(), None).await;
    let price: HashMap<Address, f64> = pools.into_iter().zip(now).filter_map(|(p, n)| Some((p, n?.sqrt_p))).collect();
    let left_out = |m: &Mint| {
        let (Some(l), true) = (holds.get(&place(m)), known.contains(&m.pool)) else { return false };
        l.is_zero() || matches!((usd.get(&m.pool), price.get(&m.pool)), (Some(u), Some(sp)) if worth_of(*l, m.tl, m.tu, *sp, *u) < TRACK_MIN_USD / 2.0)
    };
    mints.into_iter().filter(|m| !left_out(m)).collect()
}

/// Leaves out mints of contracts that are no NFTs (vaults and bots that hold liquidity themselves): they number nothing.
async fn numbered(http: &reqwest::Client, chain: i64, mints: Vec<Mint>) -> Vec<Mint> {
    let owners: Vec<Address> = mints.iter().map(|m| m.owner).collect::<HashSet<_>>().into_iter().collect();
    let mut nft = [0u8; 32];
    nft[..4].copy_from_slice(&[0x80, 0xac, 0x58, 0xcd]);
    let calls: Vec<(String, Vec<u8>)> = owners.iter().map(|o| (o.to_string(), call("supportsInterface(bytes4)", &[nft]))).collect();
    let (r, missed) = crate::missed::trial(mc(http, chain, &calls, None)).await;
    if !missed.is_empty() {
        return mints;
    }
    let yes: HashSet<Address> = owners.into_iter().zip(r).filter(|(_, b)| b.as_ref().and_then(|b| word(b, 0)) == Some(U256::from(1))).map(|x| x.0).collect();
    mints.into_iter().filter(|m| yes.contains(&m.owner)).collect()
}

enum Reader {
    Nodes(Sources),
    Blockscout(logs::Blockscout),
}

impl Reader {
    /// One kind of event of these pools, a part of the pools at a time.
    async fn events(&self, chain: i64, pools: &[String], topic: &str, from: u64, to: u64, mut each: impl FnMut(Vec<Log>) -> Result<(), String>) -> Result<(), String> {
        match self {
            Reader::Nodes(s) => {
                let topics = managers(chain).map_or(json!([topic]), |m| json!([topic, m]));
                for part in pools.chunks(TOGETHER) {
                    s.logs(part, &topics, from, to, &mut each).await?;
                }
            }
            Reader::Blockscout(b) => {
                for p in pools {
                    each(b.logs(p, Some(topic), from, to).await?)?;
                }
            }
        }
        Ok(())
    }

    async fn mints(&self, chain: i64, pools: &[String], from: u64, to: u64) -> Result<Vec<Mint>, String> {
        let mut out = Vec::new();
        self.events(chain, pools, MINT, from, to, |l| {
            out.extend(l.iter().filter_map(mint_of));
            if out.len() > MOST_MINTS { Err("too many mints at once".into()) } else { Ok(()) }
        })
        .await?;
        // Nothing in any pool is only believed when the busiest one did trade.
        if let (Reader::Blockscout(b), true) = (self, out.is_empty())
            && b.logs(&pools[0], None, from, to).await?.is_empty()
        {
            return Err(format!("Blockscout shows nothing at all from block {from}"));
        }
        Ok(out)
    }

    /// Leaves out mints whose exact amount was taken back in the hours after: bots open and close all day, many on ranges
    /// others still hold.
    async fn not_taken_back(&self, chain: i64, mints: Vec<Mint>, from: u64, to: u64) -> Result<Vec<Mint>, String> {
        let pools: Vec<String> = mints.iter().map(|m| m.pool).collect::<HashSet<_>>().into_iter().map(|p| p.to_string().to_lowercase()).collect();
        let mut burned: HashMap<Piece, u32> = mints.iter().map(|m| (m.piece(), 0)).collect();
        self.events(chain, &pools, BURN, from, to, |l| {
            for x in &l {
                if let Some(m) = mint_of(x) && let Some(n) = burned.get_mut(&Mint { amount: x.data[0], ..m }.piece()) {
                    *n += 1;
                }
            }
            Ok(())
        })
        .await?;
        Ok(mints.into_iter().filter(|m| match burned.get_mut(&m.piece()) { Some(n) if *n > 0 => { *n -= 1; false } _ => true }).collect())
    }
}

/// The mints up to a block that together need no more than `most` receipts, and that block: the rest is for the next step.
fn that_fit(mut mints: Vec<Mint>, to: u64, most: usize) -> (Vec<Mint>, u64) {
    mints.sort_by_key(|m| (m.block, m.ix));
    let mut txs = HashSet::new();
    let Some(over) = mints.iter().find(|m| txs.insert(m.tx) && txs.len() > most).map(|m| m.block) else { return (mints, to) };
    // One block with more than that is read whole.
    let end = if mints[0].block < over { over - 1 } else { over };
    mints.retain(|m| m.block <= end);
    (mints, end.min(to))
}

/// Positions opened or added to in a range of blocks and not closed since, and the block that was reached.
async fn discover(http: &reqwest::Client, chain: i64, reader: &Reader, pools: &[String], from: u64, to: u64, burns_to: u64) -> Result<(Vec<Found>, u64), String> {
    let t = Instant::now();
    let mints = reader.mints(chain, pools, from, to).await?;
    let (all, read) = (mints.len(), t.elapsed());
    let mut mints = still_open(http, chain, numbered(http, chain, mints).await).await;
    let open = mints.len();
    if open > FEW {
        mints = reader.not_taken_back(chain, mints, from, burns_to).await?;
    }
    let sorted = t.elapsed();
    let (mints, to) = that_fit(mints, to, MOST_RECEIPTS);
    let mut by_tx: HashMap<B256, Vec<Mint>> = HashMap::new();
    for m in mints {
        by_tx.entry(m.tx).or_default().push(m);
    }
    let nodes: Vec<(&str, std::sync::atomic::AtomicUsize)> = logs::candidates(chain).into_iter().map(|u| (u, Default::default())).collect();
    let (nodes, n) = (&nodes, by_tx.len());
    use futures::StreamExt;
    let asks: Vec<futures::future::BoxFuture<'_, Option<Vec<Found>>>> = by_tx
        .into_iter()
        .map(|(tx, mints)| {
            Box::pin(async move {
                let l = logs::receipt(http, nodes, tx).await?;
                Some(mints.iter().filter_map(|m| Some(Found { npm: m.owner, id: number_of(m, &l)?, pool: m.pool, tl: m.tl, tu: m.tu })).collect())
            }) as _
        })
        .collect();
    let got: Vec<Option<Vec<Found>>> = futures::stream::iter(asks).buffer_unordered(6).collect().await;
    // A receipt that is missing is a position that is missing.
    let failed = got.iter().filter(|g| g.is_none()).count();
    if failed > 3.max(n / 20) {
        return Err(format!("{failed} of {n} receipts could not be read"));
    }
    tracing::debug!(chain, from, to, mints = all, open, receipts = n, ?read, ?sorted, all = ?t.elapsed(), "smart LPs step");
    Ok((got.into_iter().flatten().flatten().collect::<HashSet<_>>().into_iter().collect(), to))
}

// ---- reading positions ----

#[derive(Clone, Debug, PartialEq)]
enum Read {
    /// No node answered: says nothing about the position.
    Missed,
    /// Without liquidity, or burned (the manager refuses the question).
    Closed { burned: bool },
    Open { tl: i32, tu: i32, l: U256, owner: Option<Address> },
    /// A manager that lays its positions out another way.
    Unknown,
}

fn read_of(p: Option<&Vec<u8>>, owner: Option<&Vec<u8>>, all_answered: bool) -> Read {
    let owner = owner.filter(|b| b.len() >= 32).map(|b| Address::from_slice(&b[12..32]));
    let Some(p) = p else {
        return if !all_answered { Read::Missed } else if owner.is_none() { Read::Closed { burned: true } } else { Read::Unknown };
    };
    let tick = |i: usize| word(p, i).and_then(|w| i32::try_from(I256::from_raw(w)).ok());
    match (words(p) >= 12, tick(5), tick(6), word(p, 7)) {
        (true, Some(tl), Some(tu), Some(l)) if tl < tu => if l.is_zero() { Read::Closed { burned: false } } else { Read::Open { tl, tu, l, owner } },
        _ => Read::Unknown,
    }
}

/// positions() and ownerOf() of up to CHUNK positions (Uniswap, Pancake and Slipstream share the layout).
async fn read_positions(http: &reqwest::Client, chain: i64, list: &[Key], block: Option<u64>) -> Vec<Read> {
    let calls: Vec<(String, Vec<u8>)> = list.iter().flat_map(|(npm, id)| ["positions(uint256)", "ownerOf(uint256)"].map(|s| (npm.to_string(), call(s, &[U256::from(*id).to_be_bytes()])))).collect();
    let (r, missed) = crate::missed::trial(mc(http, chain, &calls, block)).await;
    r.chunks(2).map(|x| read_of(x[0].as_ref(), x[1].as_ref(), missed.is_empty())).collect()
}

/// The fee counters inside each (pool, range), with the pool as it was then. The outer None: no answer, or the price
/// crossed an edge while reading. The inner one: the pool cannot be read this way.
async fn counters(http: &reqwest::Client, chain: i64, items: &[(Address, i32, i32)], block: Option<u64>) -> Vec<Option<Option<(Now, Inside)>>> {
    let ids: Vec<Address> = items.iter().map(|x| x.0).collect::<HashSet<_>>().into_iter().collect();
    let pools: Vec<YPool> = ids.iter().map(|a| YPool { id: a.to_string().to_lowercase(), v4: None, spacing: None, fee_tier: None }).collect();
    let refs: Vec<&YPool> = pools.iter().collect();
    let ((now, inside, after), missed) = crate::missed::trial(async {
        let now = read_now(http, chain, &pools, block).await;
        let globals = read_globals(http, chain, &refs, block).await;
        let live: Vec<(usize, (&YPool, &Now, i64, i64))> = items.iter().enumerate().filter_map(|(i, x)| { let p = ids.iter().position(|a| *a == x.0)?; Some((i, (&pools[p], now[p].as_ref()?, i64::from(x.1), i64::from(x.2)))) }).collect();
        let got = read_inside(http, chain, &live.iter().map(|x| x.1).collect::<Vec<_>>(), &globals, block).await;
        let mut inside: Vec<Option<Inside>> = items.iter().map(|_| None).collect();
        for ((i, _), r) in live.iter().zip(got) {
            inside[*i] = r;
        }
        // At an old block nothing moves between two reads.
        let after = if block.is_none() { read_now(http, chain, &pools, None).await } else { now.clone() };
        (now, inside, after)
    })
    .await;
    let side = |t: i64, x: &(Address, i32, i32)| (t >= i64::from(x.1), t >= i64::from(x.2));
    items
        .iter()
        .zip(inside)
        .map(|(x, r)| {
            let p = ids.iter().position(|a| *a == x.0)?;
            match (&now[p], &after[p], r) {
                (Some(n), Some(a), Some(r)) => (side(n.tick, x) == side(a.tick, x)).then(|| Some((n.clone(), r))),
                _ => missed.is_empty().then_some(None),
            }
        })
        .collect()
}

/// A window starts: the counters now, or at an old block. The outer None as in `counters`.
async fn snapshot(http: &reqwest::Client, chain: i64, items: &[(Found, U256, Option<Address>)], block: Option<u64>, at: i64) -> Vec<Option<Option<Track>>> {
    let c = counters(http, chain, &items.iter().map(|(f, _, _)| (f.pool, f.tl, f.tu)).collect::<Vec<_>>(), block).await;
    items
        .iter()
        .zip(c)
        .map(|((f, l, owner), c)| {
            Some(c?.filter(|(_, r)| r.ok).map(|(n, r)| Track { id: f.id, npm: f.npm, pool: f.pool, tl: f.tl, tu: f.tu, l: *l, t0: at, f0: r.f0, f1: r.f1, s0: r.s, sp0: n.sqrt_p, tick0: n.tick, owner: *owner }))
        })
        .collect()
}

/// Snapshots of new positions, at the end of their step where the chain keeps history, else now. Err when some could not
/// be read at all: the step has to be done again, or they would be lost.
async fn follow(http: &reqwest::Client, chain: i64, fresh: &[Found], to: u64, busiest: &str) -> Result<(Vec<Track>, bool), String> {
    let past = match header(http, chain, Some(to)).await {
        Some((_, time)) => past_nodes(http, chain, to, time, busiest).await,
        None => None,
    };
    tracing::debug!(chain, new = fresh.len(), nodes = ?past.as_ref().map(|p| &p.nodes), "smart LPs snapshots");
    let mut out = Vec::new();
    for part in fresh.chunks(CHUNK) {
        // One closed since is of no use to anybody.
        let today = read_positions(http, chain, &part.iter().map(|f| (f.npm, f.id)).collect::<Vec<_>>(), None).await;
        let mut left: Vec<Found> = part.iter().zip(today).filter(|(_, r)| !matches!(r, Read::Closed { .. })).map(|x| x.0.clone()).collect();
        if let Some(p) = &past {
            let then = PAST.scope(Arc::clone(p), window(http, chain, &left, Some(to), p.time as i64 * 1000)).await;
            left = keep(left, then, &mut out);
        }
        if !left.is_empty() {
            let now = window(http, chain, &left, None, now_ms()).await;
            // Not readable now either, as the price sits on an edge: one more look.
            left = left.into_iter().zip(&now).filter(|(_, r)| r.is_none()).map(|x| x.0).collect();
            out.extend(now.into_iter().flatten().flatten());
        }
        if !left.is_empty() {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let again = window(http, chain, &left, None, now_ms()).await;
            let missed = again.iter().filter(|r| r.is_none()).count();
            out.extend(again.into_iter().flatten().flatten());
            if missed > 0 {
                return Err(format!("{missed} new positions could not be read"));
            }
        }
        tokio::time::sleep(PAUSE).await;
    }
    Ok((out, past.is_some()))
}

/// Takes what got a snapshot and gives back the rest.
fn keep(asked: Vec<Found>, got: Vec<Option<Option<Track>>>, out: &mut Vec<Track>) -> Vec<Found> {
    let mut left = Vec::new();
    for (f, r) in asked.into_iter().zip(got) {
        match r {
            Some(Some(t)) => out.push(t),
            _ => left.push(f),
        }
    }
    left
}

/// Reads up to CHUNK positions and their counters. Some(None): closed then, or not to be measured.
async fn window(http: &reqwest::Client, chain: i64, list: &[Found], block: Option<u64>, at: i64) -> Vec<Option<Option<Track>>> {
    let reads = read_positions(http, chain, &list.iter().map(|f| (f.npm, f.id)).collect::<Vec<_>>(), block).await;
    let mut out: Vec<Option<Option<Track>>> = reads.iter().map(|r| (*r != Read::Missed).then_some(None)).collect();
    // The range has to be the one of the mint, or this is another kind of contract.
    let (at_i, items): (Vec<usize>, Vec<(Found, U256, Option<Address>)>) =
        list.iter().zip(&reads).enumerate().filter_map(|(i, (f, r))| match r { Read::Open { tl, tu, l, owner } if (*tl, *tu) == (f.tl, f.tu) => Some((i, (f.clone(), *l, *owner))), _ => None }).unzip();
    for (i, s) in at_i.into_iter().zip(snapshot(http, chain, &items, block, at).await) {
        out[i] = s;
    }
    out
}

// ---- measuring ----

/// The result of one position over its window; None when the window is too short or the counters cannot be trusted (an
/// edge of the range was cleared).
fn measure_one(t: &Track, now: &Now, inside: &Inside, at: i64, usd_per_raw1: Option<f64>) -> Option<SmartLp> {
    let days = (at - t.t0) as f64 / DAY as f64;
    if !inside.ok || days < MIN_WINDOW_DAYS {
        return None;
    }
    let half = U256::MAX >> 1;
    let (d0, d1) = (inside.f0.wrapping_sub(t.f0), inside.f1.wrapping_sub(t.f1));
    if d0 > half || d1 > half {
        return None;
    }
    let l = f64::from(t.l);
    let price = now.sqrt_p * now.sqrt_p;
    let edge = |tick: i32, by: f64| 1.0001f64.powf(f64::from(tick) / by);
    let (sa, sb) = (edge(t.tl, 2.0), edge(t.tu, 2.0));
    let (h0, h1) = amounts_per_l(t.sp0, sa, sb);
    let (p0, p1) = amounts_per_l(now.sqrt_p, sa, sb);
    let hold = (h0 * price + h1) * l;
    if !(hold > 0.0) {
        return None;
    }
    let value = (p0 * price + p1) * l;
    let q128 = 2f64.powi(128);
    let fees = (f64::from(d0) / q128 * price + f64::from(d1) / q128) * l;
    let fee_apr = fees / hold * (365.0 / days) * 100.0;
    let net_pct = (value + fees - hold) / hold * 100.0;
    if !fee_apr.is_finite() || fee_apr > 100_000.0 {
        return None;
    }
    // The pool counts seconds in 32 bits.
    let in_range_pct = inside.s.zip(t.s0).map(|(s1, s0)| ((s1.wrapping_sub(s0) % (1 << 32)) as f64 / ((at - t.t0) as f64 / 1000.0) * 100.0).min(100.0));
    let price0 = t.sp0 * t.sp0;
    Some(SmartLp {
        id: t.id.to_string(),
        owner: t.owner.map(|a| a.to_string().to_lowercase()),
        low_pct: (edge(t.tl, 1.0) / price0 - 1.0) * 100.0,
        high_pct: (edge(t.tu, 1.0) / price0 - 1.0) * 100.0,
        d_lo: (i64::from(t.tl) - t.tick0) as f64,
        d_hi: (i64::from(t.tu) - t.tick0) as f64,
        days,
        in_range_pct,
        fee_apr,
        net_pct,
        net_apr: net_pct * (365.0 / days),
        value_usd: usd_per_raw1.map(|u| (value + fees) * u),
        now_in_range: now.tick >= i64::from(t.tl) && now.tick < i64::from(t.tu),
    })
}

/// What a position was worth at its snapshot.
fn worth(t: &Track, usd_per_raw1: f64) -> f64 {
    worth_of(t.l, t.tl, t.tu, t.sp0, usd_per_raw1)
}

/// Dollars that this much liquidity holds in a range at a price.
fn worth_of(l: U256, tl: i32, tu: i32, sqrt_p: f64, usd_per_raw1: f64) -> f64 {
    let edge = |tick: i32| 1.0001f64.powf(f64::from(tick) / 2.0);
    let (a0, a1) = amounts_per_l(sqrt_p, edge(tl), edge(tu));
    (a0 * sqrt_p * sqrt_p + a1) * f64::from(l) * usd_per_raw1
}

/// The pool's smart LPs: mostly in range, big enough and ahead of just holding, best first; rounded for showing.
fn rank(all: Vec<SmartLp>, tracked: usize) -> PoolSmart {
    let measured = all.len();
    let mut l: Vec<SmartLp> = all.into_iter().filter(|r| r.net_pct > 0.0 && r.in_range_pct.unwrap_or(100.0) >= SMART_MIN_IN_RANGE && r.value_usd.is_none_or(|v| v >= SMART_MIN_USD)).collect();
    l.sort_by(|a, b| b.net_apr.total_cmp(&a.net_apr));
    let smart = l.len();
    l.truncate(SHOWN_PER_POOL);
    let r = |x: &mut f64, d: i32| *x = (*x * 10f64.powi(d)).round() / 10f64.powi(d);
    for x in &mut l {
        for (v, d) in [(&mut x.low_pct, 2), (&mut x.high_pct, 2), (&mut x.days, 1), (&mut x.fee_apr, 1), (&mut x.net_pct, 2), (&mut x.net_apr, 1)] {
            r(v, d);
        }
        x.in_range_pct = x.in_range_pct.map(f64::round);
        x.value_usd = x.value_usd.map(f64::round);
    }
    PoolSmart { tracked: tracked as f64, measured: measured as f64, smart: smart as f64, top: l }
}

/// Dollars per smallest unit of token1, from its price, or from token0's through the pool's.
async fn dollars(http: &reqwest::Client, chain: i64, pools: &[Address]) -> HashMap<Address, f64> {
    let ypools: Vec<YPool> = pools.iter().map(|a| YPool { id: a.to_string().to_lowercase(), v4: None, spacing: None, fee_tier: None }).collect();
    let now = read_now(http, chain, &ypools, None).await;
    let calls: Vec<(String, Vec<u8>)> = ypools.iter().flat_map(|p| ["token0()", "token1()"].map(|s| (p.id.clone(), call(s, &[])))).collect();
    let tokens: Vec<Option<String>> = mc(http, chain, &calls, None).await.into_iter().map(|b| b.filter(|b| b.len() == 32).map(|b| Address::from_slice(&b[12..]).to_string().to_lowercase())).collect();
    let list: Vec<String> = tokens.iter().flatten().cloned().collect::<HashSet<_>>().into_iter().collect();
    let dec = mc(http, chain, &list.iter().map(|t| (t.clone(), call("decimals()", &[]))).collect::<Vec<_>>(), None).await;
    let dec: HashMap<&String, i32> = list.iter().zip(&dec).filter_map(|(t, b)| Some((t, i32::try_from(word(b.as_ref()?, 0)?).ok().filter(|d| *d <= 36)?))).collect();
    let usd = crate::portfolio::prices(http, &list.iter().map(|t| (chain, t.clone())).collect::<Vec<_>>()).await;
    let one = |t: &String| Some(usd.get(&(chain, t.clone())).filter(|p| **p > 0.0)? / 10f64.powi(*dec.get(t)?));
    pools
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let (t0, t1) = (tokens[2 * i].as_ref()?, tokens[2 * i + 1].as_ref()?);
            let through = || Some(one(t0)? / now[i].as_ref()?.sqrt_p.powi(2));
            Some((*p, one(t1).or_else(through)?))
        })
        .collect()
}

/// Where positions of these pools are staked, for those that have such a place. None when it could not be read.
async fn gauges(http: &reqwest::Client, chain: i64, pools: &[Address]) -> Option<HashMap<Address, Address>> {
    let calls: Vec<(String, Vec<u8>)> = pools.iter().map(|p| (p.to_string(), call("gauge()", &[]))).collect();
    let (r, missed) = crate::missed::trial(mc(http, chain, &calls, None)).await;
    missed.is_empty().then(|| pools.iter().zip(r).filter_map(|(p, b)| Some((*p, b.filter(|b| b.len() == 32).map(|b| Address::from_slice(&b[12..]))?))).filter(|x| !x.1.is_zero()).collect())
}

/// Drops closed positions, starts changed ones again, measures the rest. Err when too much could not be read to show it.
async fn measure_all(http: &reqwest::Client, chain: i64, tracked: &mut HashMap<Key, Track>) -> Result<(Results, usize), String> {
    let mut list: Vec<(Address, Key)> = tracked.values().map(|t| (t.pool, t.key())).collect();
    list.sort();
    let mut pools: Vec<Address> = list.iter().map(|x| x.0).collect();
    pools.dedup();
    let usd = dollars(http, chain, &pools).await;
    let gauges = gauges(http, chain, &pools).await.ok_or("the pools' gauges could not be read")?;
    let mut measured: HashMap<Address, Vec<SmartLp>> = HashMap::new();
    let mut count: HashMap<Address, usize> = HashMap::new();
    let (mut closed, mut burned, mut missed): (Vec<Key>, Vec<Key>, usize) = (Vec::new(), Vec::new(), 0);
    for part in list.chunks(CHUNK) {
        let keys: Vec<Key> = part.iter().map(|x| x.1).collect();
        let reads = read_positions(http, chain, &keys, None).await;
        let (mut again, mut same): (Vec<(Found, U256, Option<Address>)>, Vec<Key>) = (Vec::new(), Vec::new());
        for (k, r) in keys.iter().zip(reads) {
            let Some(t) = tracked.get_mut(k) else { continue };
            match r {
                Read::Closed { burned: true } => burned.push(*k),
                Read::Closed { burned: false } => closed.push(*k),
                Read::Missed => missed += 1,
                Read::Unknown => {}
                Read::Open { tl, tu, l, owner } => {
                    t.owner = owner.or(t.owner);
                    // Staked: it earns the gauge's rewards, and the pool's fee counters are not its own. Without a
                    // liquidity here its window starts again once it is taken out.
                    if owner.is_some() && owner.as_ref() == gauges.get(&t.pool) {
                        t.l = U256::ZERO;
                        *count.entry(t.pool).or_default() += 1;
                        continue;
                    }
                    if l == t.l { same.push(*k) } else { again.push((Found { npm: t.npm, id: t.id, pool: t.pool, tl, tu }, l, owner)) }
                }
            }
        }
        for s in snapshot(http, chain, &again, None, now_ms()).await.into_iter().flatten().flatten() {
            tracked.insert(s.key(), s);
        }
        for (f, _, _) in &again {
            *count.entry(f.pool).or_default() += 1;
        }
        let at = now_ms();
        let c = counters(http, chain, &same.iter().map(|k| { let t = &tracked[k]; (t.pool, t.tl, t.tu) }).collect::<Vec<_>>(), None).await;
        for (k, c) in same.iter().zip(c) {
            let t = &tracked[k];
            *count.entry(t.pool).or_default() += 1;
            let per = usd.get(&t.pool).copied();
            if per.is_some_and(|u| worth(t, u) < TRACK_MIN_USD) {
                tracked.remove(k);
                continue;
            }
            match c {
                None => missed += 1,
                Some(Some((n, r))) => {
                    if let Some(m) = measure_one(t, &n, &r, at, per) {
                        measured.entry(t.pool).or_default().push(m);
                    }
                }
                Some(None) => {}
            }
        }
        tokio::time::sleep(PAUSE).await;
    }
    // Many burned at once can be a node telling nonsense: they are asked for again before they are let go.
    if burned.len() > 20 && burned.len() * 4 > list.len() {
        tokio::time::sleep(Duration::from_secs(5)).await;
        for part in burned.chunks(CHUNK) {
            if read_positions(http, chain, part, None).await.iter().any(|r| *r != Read::Closed { burned: true }) {
                return Err(format!("{} of {} positions read as burned: not believed", burned.len(), list.len()));
            }
        }
    }
    closed.extend(burned);
    for k in &closed {
        tracked.remove(k);
    }
    if missed * 10 > list.len() {
        return Err(format!("{missed} of {} positions could not be read", list.len()));
    }
    if tracked.len() > MOST_TRACKED {
        let mut size: Vec<(f64, Key)> = tracked.values().map(|t| (usd.get(&t.pool).map_or(f64::MAX, |u| worth(t, *u)), t.key())).collect();
        size.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, k) in &size[..size.len() - MOST_TRACKED * 9 / 10] {
            tracked.remove(k);
        }
    }
    let n = measured.values().map(Vec::len).sum();
    Ok((count.into_iter().map(|(p, c)| (p.to_string().to_lowercase(), rank(measured.remove(&p).unwrap_or_default(), c))).collect(), n))
}

// ---- one run ----

#[derive(Default)]
struct Ran {
    results: Option<Results>,
    measured: usize,
    caught_up: bool,
    found: usize,
    steps: usize,
    behind: u64,
    /// New positions were snapshotted at the time they were found, not now.
    history: bool,
    from: Vec<String>,
    why: Option<String>,
}

/// Where a scan starts and who reads for it.
async fn place(http: &reqwest::Client, chain: i64, pools: &[String], cursor: &mut Option<u64>, head: u64, per_day: f64) -> Result<(Reader, u64), String> {
    let nodes = logs::candidates(chain);
    let busy = &pools[..pools.len().min(2)];
    let lag = (per_day * BEHIND_SECS / 86_400.0).ceil() as u64;
    let end = head.saturating_sub(lag);
    let scout = logs::Blockscout::of(http, chain);
    let far = if scout.is_some() { BACK_BLOCKSCOUT } else { BACK_NODES };
    // Off for longer than a first scan looks back: start like one, the days between are gone from most nodes.
    if cursor.is_some_and(|c| (head.saturating_sub(c)) as f64 > per_day * (far + 2) as f64) {
        tracing::warn!(chain, cursor = *cursor, "smart LPs: too far behind, starting again");
        *cursor = None;
    }
    let first = cursor.is_none();
    let start = match *cursor {
        Some(c) => c,
        None => match block_days_back(http, chain, far).await {
            Some((_, _, b, _)) => b,
            None => head.saturating_sub((per_day * far as f64) as u64),
        },
    };
    // A long way back costs nodes thousands of questions and Blockscout a few; day by day it is the other way round.
    if let Some(b) = scout
        && (end.saturating_sub(start)) as f64 > 2.0 * per_day
        && let Some(seen) = b.head().await
    {
        *cursor = Some(start);
        return Ok((Reader::Blockscout(b), end.min(seen.saturating_sub(20))));
    }
    let mut why = String::new();
    // Only a first scan may begin later than planned.
    for days in if first { vec![far.min(BACK_NODES), 4, 2, 1] } else { vec![0] } {
        let from = if first { start.max(head.saturating_sub((per_day * days as f64) as u64)) } else { start };
        match Sources::prove(http, &nodes, busy, from + 1).await {
            Ok(s) => {
                *cursor = Some(from);
                return Ok((Reader::Nodes(s), end));
            }
            Err(e) => why = e,
        }
    }
    if let Some(b) = logs::Blockscout::of(http, chain)
        && let Some(seen) = b.head().await
    {
        *cursor = Some(start);
        return Ok((Reader::Blockscout(b), end.min(seen.saturating_sub(20))));
    }
    Err(why)
}

/// One run on one chain, apart from where things are kept. `st` holds what was reached, also after an error.
async fn run(http: &reqwest::Client, chain: i64, pools: &[String], st: &mut State, budget: Duration, always_measure: bool) -> Ran {
    let started = Instant::now();
    let mut out = Ran::default();
    let mut tracked: HashMap<Key, Track> = std::mem::take(&mut st.tracked).into_iter().map(|t| (t.key(), t)).collect();
    if let Err(e) = scan(http, chain, pools, st, &mut tracked, &mut out, started, budget).await {
        tracing::warn!(chain, error = %e, "smart LPs scan");
        out.why = Some(e);
    }
    if out.caught_up || always_measure || tracked.len() > MOST_TRACKED {
        match tokio::time::timeout(MEASURE_LIMIT, measure_all(http, chain, &mut tracked)).await {
            Ok(Ok((r, n))) => (out.results, out.measured) = (Some(r), n),
            Ok(Err(e)) => out.why = Some(e),
            Err(_) => out.why = Some("measuring took too long".into()),
        }
    }
    st.tracked = tracked.into_values().collect();
    out
}

#[allow(clippy::too_many_arguments)]
async fn scan(http: &reqwest::Client, chain: i64, pools: &[String], st: &mut State, tracked: &mut HashMap<Key, Track>, out: &mut Ran, started: Instant, budget: Duration) -> Result<(), String> {
    let (head, now) = header(http, chain, None).await.ok_or("no answer for the newest block")?;
    let (n, then) = header(http, chain, Some(head.saturating_sub(10_000))).await.ok_or("no answer for an older block")?;
    let per_day = ((head - n) as f64 / now.saturating_sub(then).max(1) as f64 * 86_400.0).max(1.0);
    let (reader, end) = place(http, chain, pools, &mut st.cursor, head, per_day).await?;
    out.from = match &reader { Reader::Nodes(s) => s.names(), Reader::Blockscout(_) => vec!["blockscout".into()] };
    let most = (per_day / 4.0).round().max(1.0) as u64;
    let least = (most / 32).max(1);
    if st.step == 0 {
        st.step = most;
    }
    while let Some(cursor) = st.cursor.filter(|c| *c < end) {
        out.behind = end - cursor;
        if started.elapsed() > budget || tracked.len() > MOST_TRACKED {
            return Ok(());
        }
        st.step = st.step.clamp(least, most);
        let wanted = end.min(cursor + st.step);
        let t = Instant::now();
        let one = async {
            let (mut fresh, to) = discover(http, chain, &reader, pools, cursor + 1, wanted, end.min(wanted + (wanted - cursor).max(most / 2))).await?;
            fresh.retain(|f| !tracked.contains_key(&(f.npm, f.id)));
            let (new, history) = if fresh.is_empty() { (vec![], false) } else { follow(http, chain, &fresh, to, &pools[0]).await? };
            Ok::<_, String>((new, history, to))
        };
        match tokio::time::timeout(STEP_LIMIT, one).await.unwrap_or_else(|_| Err("a step took too long".into())) {
            Ok((new, history, to)) => {
                out.found += new.len();
                out.history |= history;
                tracked.extend(new.into_iter().map(|t| (t.key(), t)));
                st.cursor = Some(to);
                out.steps += 1;
                out.behind = end - to;
                if to < wanted {
                    st.step = to - cursor;
                } else if t.elapsed() < Duration::from_secs(45) {
                    st.step *= 2;
                }
            }
            // The cursor stays: the next run does this part again, in smaller steps.
            Err(e) if st.step > least && started.elapsed() < budget => {
                tracing::info!(chain, from = cursor + 1, to = wanted, why = %e, "smart LPs: smaller step");
                st.step /= 4;
            }
            Err(e) => {
                st.step /= 4;
                return Err(e);
            }
        }
    }
    out.caught_up = true;
    out.behind = 0;
    Ok(())
}

// ---- the daily job ----

/// The busiest V3 style pools of each chain whose positions are NFTs.
fn pools_by_chain(pools: &[crate::pools::Pool]) -> BTreeMap<i64, Vec<String>> {
    const NOT: &[&str] = &["metric", "algebra", "fluid", "balancer", "thena", "hydrex", "integral", "alandale"];
    let mut by: BTreeMap<i64, Vec<(f64, String)>> = BTreeMap::new();
    for p in pools {
        let Some(c) = p.chain_id.map(|c| c as i64).filter(|c| crate::rpcpool::has_chain(*c)) else { continue };
        let project = p.project.to_lowercase();
        if p.liquidity_model.as_deref() == Some("CLMM") && p.id.parse::<Address>().is_ok() && !NOT.iter().any(|n| project.contains(n)) {
            by.entry(c).or_default().push((p.volume_24h_usd.unwrap_or(0.0), p.id.to_lowercase()));
        }
    }
    by.into_iter()
        .map(|(c, mut l)| {
            l.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut seen = HashSet::new();
            (c, l.into_iter().map(|x| x.1).filter(|id| seen.insert(id.clone())).take(POOLS_PER_CHAIN).collect())
        })
        .collect()
}

/// When a chain runs next: a day after this start, at once while it is still catching up, later and later after failures.
fn next_run(started: i64, now: i64, caught_up: bool, fails: u32) -> i64 {
    const HOUR: i64 = 3_600_000;
    match (caught_up, fails) {
        (true, 0) => started + DAY,
        (false, 0) => now + 60_000,
        (_, n) => now + HOUR * (1i64 << (n - 1).min(5)).min(24),
    }
}

/// Whether new results take the place of what is shown: always over our own, over the old job's list only once the first
/// scan is whole (or keeps failing) and has something measured.
fn replaces(own: bool, caught_up: bool, fails: u32, measured: usize) -> bool {
    own || measured > 0 && (caught_up || fails >= 5)
}

async fn one_chain(http: &reqwest::Client, chain: i64, pools: &[String], budget: Duration) -> Result<(), String> {
    let started = now_ms();
    let live = crate::memreport::live_mb();
    let mut kept = KEPT.lock().unwrap().get(&chain).cloned().unwrap_or_default();
    let mut st = load_state(chain).await?;
    let stale = !st.tracked.is_empty() && (kept.own && started - kept.at > DAY * 9 / 10 || kept.fails >= 4);
    let r = run(http, chain, pools, &mut st, budget, stale).await;
    kept.fails = if r.why.is_some() { kept.fails + 1 } else { 0 };
    let now = now_ms();
    if let Some(res) = r.results && replaces(kept.own, r.caught_up, kept.fails, r.measured) {
        (kept.results, kept.at, kept.own) = (res, now, true);
    }
    kept.next_at = next_run(started, now, r.caught_up, kept.fails);
    kept.seen = json!({
        "at": now, "secs": (now - started) / 1000, "pools": pools.len(), "cursor": st.cursor, "blocksBehind": r.behind, "steps": r.steps, "found": r.found, "tracked": st.tracked.len(),
        "measured": r.measured, "smart": kept.results.values().map(|x| x.smart).sum::<f64>(), "readFrom": r.from, "history": r.history, "error": r.why, "liveMbBefore": live, "liveMb": crate::memreport::live_mb(),
    });
    tracing::info!(chain, run = %kept.seen, "smart LPs");
    save(chain, &kept, Some(&st)).await
}

/// How each chain is doing, for /health.
fn report() -> Value {
    let g = KEPT.lock().unwrap();
    Value::Object(g.iter().map(|(c, k)| {
        let s = &k.seen;
        (crate::portfolio::chain_label(*c), json!({ "resultsAt": k.at, "own": k.own, "nextAt": k.next_at, "fails": k.fails, "tracked": s["tracked"], "measured": s["measured"], "smart": s["smart"], "blocksBehind": s["blocksBehind"], "secs": s["secs"], "error": s["error"] }))
    }).collect())
}

/// Runs every chain that is due, one after another. True when some ran.
async fn pass(http: &reqwest::Client, by: &BTreeMap<i64, Vec<String>>) -> bool {
    let mut ran = false;
    loop {
        let due = {
            let g = KEPT.lock().unwrap();
            by.keys().map(|c| (g.get(c).map_or(0, |k| k.next_at), *c)).filter(|x| x.0 <= now_ms()).min()
        };
        let Some((_, chain)) = due else { return ran };
        if !ran {
            crate::lastrun::job("smart LPs", "start");
        }
        ran = true;
        let (h, pools) = (http.clone(), by[&chain].clone());
        // In a task of its own: a panic ends this run only.
        let r = tokio::spawn(async move { one_chain(&h, chain, &pools, BUDGET).await }).await;
        if let Err(e) = r.unwrap_or_else(|e| Err(e.to_string())) {
            tracing::warn!(chain, error = %e, "smart LPs run lost");
            let mut g = KEPT.lock().unwrap();
            let k = g.entry(chain).or_default();
            k.fails += 1;
            k.next_at = next_run(0, now_ms(), false, k.fails);
        }
        crate::lastrun::note("smartLps", report());
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
}

pub fn start(http: reqwest::Client, snap: crate::snapshot::Shared, convex: String) {
    if std::env::var("SMART_LPS").is_ok_and(|v| v.eq_ignore_ascii_case("off")) {
        return;
    }
    tokio::spawn(async move {
        take_over_once(&http, &convex).await;
        // The first minutes after a start belong to the caches people wait for.
        tokio::time::sleep(Duration::from_mins(3)).await;
        loop {
            take_over_once(&http, &convex).await;
            let by = snap.read().await.as_ref().map(|s| pools_by_chain(&s.pools)).unwrap_or_default();
            if pass(&http, &by).await {
                crate::lastrun::job("smart LPs", "done");
            }
            tokio::time::sleep(Duration::from_mins(5)).await;
        }
    });
}
