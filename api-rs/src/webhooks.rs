//! Data webhooks: an app names one of our data calls and its web address, and gets the full new answer whenever that data
//! changes, so it never has to ask again and again.
//!
//! - Only calls whose data we refresh ourselves can be watched (`FEEDS`): watching them costs a look, not a new read.
//! - A webhook belongs to the account of the key it was made with (`follow::owner`). Same call, many webhooks: one run.
//! - Nothing is queued. A message that fails is tried again later with the data of that moment, never with old data.
//! - The first `FREE_A_DAY` messages of an account each day are free, then `PRICE` each from its balance. Only messages
//!   the app's server accepted count.
//!
//! Kept on disk (`btb-webhooks.json.gz`) and in the encrypted backup.

use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use futures::StreamExt;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

/// Messages an account gets free each UTC day, all its webhooks together. Without a key there are no webhooks.
pub const FREE_A_DAY: u32 = 1_000;
/// Micro USD for one message past the free ones.
pub const PRICE: i64 = 1_000;
pub const PER_ACCOUNT: usize = 20;
const MAX: usize = 1_000;
/// The biggest answer one webhook carries. Longer lists have a limit or a filter to make them smaller.
const MAX_BYTES: usize = 200_000;
/// Failing this long without one success stops a webhook.
const GIVE_UP_SECS: i64 = 3 * 86_400;

/// After a start, no list is checked for this long.
const FILLING: Duration = Duration::from_mins(5);

fn live(tool: &str) -> bool {
    matches!(tool, "token_price" | "pool_price")
}

/// What can be watched: (call, the shortest time between two messages in seconds).
const FEEDS: &[(&str, i64)] = &[
    ("token_price", 10), ("pool_price", 10), ("price", 60),
    ("compare_yield", 60), ("lending_rates", 60), ("staking_rates", 60), ("pendle_markets", 60), ("merkl_incentives", 60), ("borrow_options", 60), ("find_vaults", 60),
    ("search_pools", 60), ("top_pools", 60), ("pool_details", 60), ("pools_by_key", 60), ("best_pools_for", 60),
    ("perp_markets", 60), ("funding_rates", 60), ("funding_arb", 60),
    ("rwa_tokens", 60), ("tokenized_stocks", 60), ("stock_tokens", 60),
    ("gas_prices", 60), ("stablecoin_flows", 60), ("depeg_watch", 60), ("new_listings", 60), ("market_now", 60), ("btb_rewards", 60),
];

pub const TOOLS: [&str; 3] = ["create_webhook", "list_webhooks", "delete_webhook"];

/// One value of an answer: where it stands, and what it says.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
enum Leaf {
    Num(f64),
    /// Text or true/false, as a fingerprint.
    Other(u64),
}
type Leaves = BTreeMap<u64, Leaf>;

#[derive(Clone, Serialize, Deserialize)]
struct Hook {
    id: String,
    owner: String,
    tool: String,
    args: Map<String, Value>,
    url: String,
    secret: String,
    every: i64,
    min_change: Option<f64>,
    watch: Vec<String>,
    created: i64,
    /// What the app was last told.
    last: Leaves,
    checked: i64,
    /// No check before this time.
    next: i64,
    #[serde(default)]
    sent_at: Option<i64>,
    #[serde(default)]
    sent: u64,
    #[serde(default)]
    fails: u32,
    #[serde(default)]
    failing_since: Option<i64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    stopped: bool,
    /// Held because the free messages of the day are used and the balance is empty.
    #[serde(default)]
    held: bool,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Book {
    hooks: Vec<Hook>,
    day: i64,
    /// Messages of today per account.
    used: HashMap<String, u32>,
}

impl Book {
    fn used_today(&mut self, owner: &str, now: i64) -> u32 {
        let day = now.div_euclid(86_400);
        if self.day != day {
            self.day = day;
            self.used.clear();
        }
        self.used.get(owner).copied().unwrap_or(0)
    }
}

fn book() -> &'static Mutex<Book> {
    static B: OnceLock<Mutex<Book>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(crate::persist::load::<Book>("webhooks").unwrap_or_default()))
}

fn save() {
    let copy = book().lock().unwrap().clone();
    crate::persist::save("webhooks", &copy);
}

/// Every webhook with its private parts, for the encrypted backup only.
pub fn export() -> Value {
    serde_json::to_value(&*book().lock().unwrap()).unwrap_or(Value::Null)
}

/// Loads webhooks from a backup when there are none here.
pub fn import(v: &Value) {
    let Ok(saved) = serde_json::from_value::<Book>(v.clone()) else { return };
    let mut b = book().lock().unwrap();
    if b.hooks.is_empty() && !saved.hooks.is_empty() {
        *b = saved;
        drop(b);
        save();
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn iso(at: i64) -> Value {
    chrono::DateTime::from_timestamp(at, 0).map_or(Value::Null, |d| json!(d.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
}

// ---- did it change ----

/// Fields that move although nothing happened: how old a number is, when it was read.
fn clock(k: &str) -> bool {
    matches!(k, "asOf" | "updatedAt" | "statsUpdatedAt" | "observedAt" | "fetchedAt" | "checkedAt" | "generatedAt" | "timestamp" | "block" | "blockNumber" | "secondsAgo" | "secondsLeft" | "nextFundingTime") || k.ends_with("SecondsAgo") || k.ends_with("AgeSeconds") || k.ends_with("MinutesAgo")
}

fn hash(x: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}

/// What a list row is about, so a row that only moved up or down the list is no change.
fn row_id(v: &Value) -> Option<u64> {
    const IDS: [&str; 16] = ["key", "pool", "id", "market", "marketId", "vault", "address", "token", "symbol", "coin", "venue", "protocol", "name", "chain", "chainId", "kind"];
    let m = v.as_object()?;
    let parts: Vec<String> = IDS.iter().filter_map(|k| m.get(*k).filter(|x| x.is_string() || x.is_number()).map(|x| format!("{k}={x}"))).collect();
    (!parts.is_empty()).then(|| hash(parts))
}

fn walk(v: &Value, at: u64, watch: &[String], on: bool, out: &mut Leaves) {
    match v {
        Value::Object(m) => for (k, x) in m.iter().filter(|(k, _)| !clock(k)) {
            walk(x, hash((at, k)), watch, on || watch.iter().any(|w| w == k), out);
        },
        Value::Array(l) => {
            let mut seen: HashMap<u64, u32> = HashMap::new();
            for (i, x) in l.iter().enumerate() {
                let id = row_id(x).unwrap_or(i as u64);
                let n = seen.entry(id).or_default();
                *n += 1;
                let here = hash((at, id, *n));
                // The row itself is a fact too: it came, or it is gone.
                if on && x.is_object() { out.insert(here, Leaf::Other(1)); }
                walk(x, here, watch, on, out);
            }
        }
        _ if !on => {}
        Value::Number(n) => { out.insert(at, Leaf::Num(n.as_f64().unwrap_or(0.0))); }
        x => { out.insert(at, Leaf::Other(hash(x.to_string()))); }
    }
}

fn leaves(v: &Value, watch: &[String]) -> Leaves {
    let mut out = Leaves::new();
    walk(v, 0, watch, watch.is_empty(), &mut out);
    out
}

/// Whether the app should hear of it. With `min_change`, a number counts only when it moved by that many percent since
/// the last message, and a text that changed does not count; rows that came or went always do.
fn changed(old: &Leaves, new: &Leaves, min_change: Option<f64>) -> bool {
    if old.len() != new.len() { return true; }
    new.iter().any(|(k, n)| match (old.get(k), n) {
        (None, _) => true,
        (Some(Leaf::Num(a)), Leaf::Num(b)) => a != b && min_change.is_none_or(|p| (b - a).abs() >= a.abs().min(b.abs()) * p / 100.0),
        (Some(a @ Leaf::Other(_)), b @ Leaf::Other(_)) => a != b && min_change.is_none(),
        // A number that became unknown, or the other way.
        _ => true,
    })
}

// ---- sending ----

fn sign(secret: &str, at: i64, body: &str) -> String {
    let mut m = <Hmac<sha2::Sha256>>::new_from_slice(secret.as_bytes()).expect("hmac takes any key");
    m.update(format!("{at}.{body}").as_bytes());
    m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// Posts one message. Err says why in words that never carry the address, which is private.
async fn post(h: &Hook, data: &Value) -> Result<(), String> {
    static C: LazyLock<reqwest::Client> = LazyLock::new(|| reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(10)).user_agent("btb-webhooks/1").build().expect("webhook client"));
    if !crate::alerts::public_host(&h.url).await { return Err("the host was not found".into()); }
    let (at, id) = (now(), crate::alerts::random_hex("dl_", 8));
    let body = json!({ "event": "data.updated", "webhookId": h.id, "deliveryId": id, "sentAt": iso(at), "tool": listed(&h.tool), "args": h.args, "data": data }).to_string();
    let r = C.post(&h.url).header("content-type", "application/json").header("x-btb-delivery", &id).header("x-btb-timestamp", at.to_string()).header("x-btb-signature", sign(&h.secret, at, &body)).body(body).send().await;
    match r {
        Ok(r) if r.status().is_success() => Ok(()),
        Ok(r) => Err(format!("your server answered {}", r.status().as_u16())),
        Err(e) => Err(if e.is_timeout() { "your server did not answer in 10 seconds" } else { "your server could not be reached" }.into()),
    }
}

/// How long to wait after the n-th failure in a row.
fn wait_after(fails: u32, every: i64) -> i64 {
    (30_i64 << fails.min(7)).min(3_600).max(every)
}

/// Writes down how a message went.
fn settle(h: &mut Hook, r: &Result<(), String>, seen: Leaves, now: i64) {
    match r {
        Ok(()) => {
            h.last = seen;
            h.sent += 1;
            h.sent_at = Some(now);
            (h.fails, h.failing_since, h.error, h.held) = (0, None, None, false);
            h.next = now + h.every;
        }
        Err(e) => {
            h.fails += 1;
            let since = *h.failing_since.get_or_insert(now);
            h.stopped = now - since >= GIVE_UP_SECS;
            h.error = Some(e.clone());
            h.next = now + wait_after(h.fails, h.every);
        }
    }
}

/// Whether one more message may go out now: a free one is left, or the balance pays it. Some(true) means it is paid.
async fn may_send(app: &crate::App, owner: &str) -> Option<bool> {
    if book().lock().unwrap().used_today(owner, now()) < FREE_A_DAY { return Some(false); }
    (crate::accounts::get(&app.index.db, owner).await.balance >= PRICE).then_some(true)
}

/// Runs one call and tells everyone who watches it, when it changed for them.
async fn check(app: &crate::App, tool: &str, args: &Map<String, Value>, ids: &[String]) {
    let got = tokio::time::timeout(Duration::from_secs(60), crate::run_tool_now(app, tool, args)).await;
    let t = now();
    let Ok(Ok(data)) = got else {
        // Our own reading failed: the app is told nothing and nothing is counted against it.
        for h in book().lock().unwrap().hooks.iter_mut().filter(|h| ids.contains(&h.id)) { h.next = t + if live(tool) { h.every } else { h.every.max(60) }; }
        return;
    };
    let due: Vec<(Hook, Leaves)> = book().lock().unwrap().hooks.iter_mut().filter(|h| ids.contains(&h.id)).filter_map(|h| {
        h.checked = t;
        h.next = t + h.every;
        let seen = leaves(&data, &h.watch);
        changed(&h.last, &seen, h.min_change).then(|| (h.clone(), seen))
    }).collect();
    let data = &data;
    futures::stream::iter(due).for_each_concurrent(8, |(h, seen)| async move {
        let pays = may_send(app, &h.owner).await;
        if pays.is_none() {
            if let Some(x) = book().lock().unwrap().hooks.iter_mut().find(|x| x.id == h.id) { x.held = true; x.next = t + 600; }
            return;
        }
        let r = post(&h, data).await;
        if r.is_ok() { count(app, &h.owner, pays == Some(true)).await; }
        if let Some(x) = book().lock().unwrap().hooks.iter_mut().find(|x| x.id == h.id) { settle(x, &r, seen, now()); }
    }).await;
}

/// Counts a message that arrived, and takes its price past the free ones.
async fn count(app: &crate::App, owner: &str, pays: bool) {
    {
        let mut b = book().lock().unwrap();
        b.used_today(owner, now());
        *b.used.entry(owner.to_string()).or_default() += 1;
    }
    if pays && crate::accounts::charge(&app.index.db, owner, "webhook_message", PRICE).await {
        crate::stats::record_paid("webhook_message", PRICE as f64 / 1e6, "key");
    }
}

/// Whether it is this webhook's turn. Calls built on our slower feeds wait for a feed to store something new, and are
/// looked at every 10 minutes anyway.
fn is_due(h: &Hook, now: i64, fresh_feed: bool) -> bool {
    !h.stopped && now >= h.next && (h.fails > 0 || h.held || !crate::feed_built(&h.tool) || fresh_feed || now - h.checked >= 600)
}

/// Webhooks being checked right now, freed even when a check is cut short.
struct Busy(Vec<String>);
static BUSY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
impl Drop for Busy {
    fn drop(&mut self) {
        let mut b = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        for id in &self.0 { b.remove(id); }
    }
}

pub fn start(app: crate::App) {
    tokio::spawn(async move {
        static RUNS: LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(6)));
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let (mut told, mut round) = (String::new(), 0u32);
        // After a start the lists are still filling: a half full one would look like rows that are gone. Live prices are
        // whole or missing, so they need no wait.
        let started = std::time::Instant::now();
        // The feed counter each webhook was last checked at.
        let mut at_feed: HashMap<String, u64> = HashMap::new();
        loop {
            tick.tick().await;
            round += 1;
            if app.snap.read().await.is_none() { continue; }
            let (t, feed) = (now(), crate::feedgen::current());
            let mut groups: BTreeMap<(String, String), (Map<String, Value>, Vec<String>)> = BTreeMap::new();
            {
                let b = book().lock().unwrap();
                let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
                at_feed.retain(|id, _| b.hooks.iter().any(|h| h.id == *id));
                for h in b.hooks.iter().filter(|h| !busy.contains(&h.id)).filter(|h| started.elapsed() >= FILLING || live(&h.tool)).filter(|h| is_due(h, t, at_feed.get(&h.id) != Some(&feed))).collect::<Vec<_>>() {
                    at_feed.insert(h.id.clone(), feed);
                    busy.insert(h.id.clone());
                    groups.entry((h.tool.clone(), Value::Object(h.args.clone()).to_string())).or_insert_with(|| (h.args.clone(), vec![])).1.push(h.id.clone());
                }
            }
            for ((tool, _), (args, ids)) in groups {
                let (app, busy) = (app.clone(), Busy(ids));
                tokio::spawn(async move {
                    let _one = RUNS.acquire().await;
                    check(&app, &tool, &args, &busy.0).await;
                });
            }
            // Written once a minute, when something was told or failed since.
            if round % 12 == 0 {
                let mark = book().lock().unwrap().hooks.iter().map(|h| format!("{}{}{};", h.sent, h.fails, h.stopped)).collect::<String>();
                if mark != told { told = mark; save(); }
            }
        }
    });
}

// ---- the calls ----

fn shown(h: &Hook) -> Value {
    let state = if h.stopped { "stopped" } else if h.held { "held" } else if h.fails > 0 { "failing" } else { "active" };
    let mut v = json!({
        "id": h.id, "state": state, "tool": listed(&h.tool), "args": h.args, "sendsTo": reqwest::Url::parse(&h.url).ok().and_then(|u| u.host_str().map(String::from)),
        "everySeconds": h.every, "minChangePct": h.min_change, "watch": h.watch, "createdAt": iso(h.created), "messagesSent": h.sent, "lastSentAt": h.sent_at.map(iso),
    });
    if let Some(e) = &h.error { v["lastError"] = json!(e); }
    match state {
        "stopped" => v["note"] = json!("Stopped after 3 days of failures. Delete it and create it again."),
        "held" => v["note"] = json!("Today's free messages are used and the balance is empty. It goes on with the newest data after a top up, or at 00:00 UTC."),
        "failing" => v["nextTryAt"] = iso(h.next),
        _ => {}
    }
    v
}

fn cost(used: u32) -> Value {
    json!({ "freeMessagesADay": FREE_A_DAY, "usedToday": used, "usdPerMessageAfter": PRICE as f64 / 1e6 })
}

/// A call as our public list names it: "token/onchain_price".
fn listed(tool: &str) -> String {
    crate::registry_tools::find_by_legacy(tool).map_or_else(|| tool.to_string(), |a| format!("{}/{}", a.group, a.action))
}

/// Every call that can be watched, by its public name, with its shortest time between two messages. For the docs.
pub fn feeds() -> impl Iterator<Item = (String, i64)> {
    FEEDS.iter().map(|f| (listed(f.0), f.1))
}

/// The call to watch, by its own name or as "group/action", with the shortest time between its messages.
fn feed_of(name: &str) -> Result<(&'static str, i64), ToolError> {
    let n = name.trim();
    let n = n.split_once(['/', '.']).and_then(|(g, a)| crate::registry_tools::find_action(g, a)).map_or(n, |s| s.legacy);
    FEEDS.iter().find(|(t, _)| *t == n).copied().ok_or_else(|| bad(format!("tool cannot be watched. Choose one of: {}. For a wallet's LP range use create_alert.", FEEDS.iter().map(|f| listed(f.0)).collect::<Vec<_>>().join(", "))))
}

async fn create(a: &Map<String, Value>, ctx: &Ctx<'_>, me: &str) -> Result<Value, ToolError> {
    let (tool, least) = feed_of(&opt_str(a, "tool")?.ok_or_else(|| bad("tool is required, e.g. token/onchain_price"))?)?;
    let args = match a.get("args") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        // A GET call carries it as text.
        Some(Value::String(s)) => serde_json::from_str(s).map_err(|_| bad("args must be an object, e.g. {\"chain\":\"base\",\"token\":\"WETH\"}"))?,
        _ => return Err(bad("args must be an object, e.g. {\"chain\":\"base\",\"token\":\"WETH\"}")),
    };
    if args.contains_key("wallet") || args.contains_key("address") { return Err(bad("A webhook watches market data, not a wallet. For a wallet's LP range use create_alert.")); }
    let url = crate::alerts::webhook(&opt_str(a, "url")?.ok_or_else(|| bad("url is required: the https:// address of your server"))?).map_err(|e| ToolError(e.0.replace("webhookUrl", "url")))?;
    let host = reqwest::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_lowercase)).unwrap_or_default();
    if ["discord.com", "discordapp.com", "hooks.slack.com", "api.telegram.org"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) {
        return Err(bad("This sends data for apps, and a chat cannot show it. For a message in Discord, Slack or Telegram use create_alert."));
    }
    let every = opt_num(a, "everySeconds")?.unwrap_or(60.0);
    if !(least as f64..=86_400.0).contains(&every) { return Err(bad(format!("everySeconds for {} must be {least} to 86400", listed(tool)))); }
    let min_change = opt_num(a, "minChangePct")?;
    if min_change.is_some_and(|p| !(p > 0.0 && p <= 1_000.0)) { return Err(bad("minChangePct must be above 0, up to 1000")); }
    let watch: Vec<String> = match a.get("watch") {
        Some(Value::Array(l)) => l.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).collect(),
        Some(Value::String(s)) => s.split(',').map(|x| x.trim().to_string()).collect(),
        _ => vec![],
    }.into_iter().filter(|x| !x.is_empty()).take(20).collect();
    let room = |b: &Book| {
        if b.hooks.iter().filter(|h| h.owner == me).count() >= PER_ACCOUNT { return Err(bad(format!("One account can have {PER_ACCOUNT} webhooks. Delete one first."))); }
        if b.hooks.len() >= MAX { return Err(bad("No more webhooks can be made right now. Write to hello@btb.finance.")); }
        Ok(())
    };
    room(&book().lock().unwrap())?;
    // Every try posts to an address the caller names, so tries are counted too.
    if !crate::alerts::take_one(&format!("webhook:{me}"), now().div_euclid(86_400), 100) { return Err(bad("Too many new webhooks today. Try again after 00:00 UTC.")); }

    let data = crate::tools::call(tool, &args, ctx).await?;
    if data.to_string().len() > MAX_BYTES { return Err(bad(format!("This answer is over {} KB. Make it smaller with a filter or a limit in args.", MAX_BYTES / 1000))); }
    let seen = leaves(&data, &watch);
    if seen.is_empty() { return Err(bad(if watch.is_empty() { "This answer has nothing to watch." } else { "No field of this answer has a name from watch." })); }
    let t = now();
    let mut h = Hook {
        id: crate::alerts::random_hex("wh_", 8), owner: me.into(), tool: tool.into(), args, url, secret: crate::alerts::random_hex("whsec_", 24), every: every as i64, min_change, watch,
        created: t, last: Leaves::new(), checked: t, next: t + every as i64, sent_at: None, sent: 0, fails: 0, failing_since: None, error: None, stopped: false, held: false,
    };
    // The first message is the test: an address that does not take it is told at once, and nothing is kept.
    post(&h, &data).await.map_err(|e| bad(format!("The first message did not arrive: {e}. It must answer with a 2xx code. Nothing was saved.")))?;
    settle(&mut h, &Ok(()), seen, now());
    let used = {
        let mut b = book().lock().unwrap();
        room(&b)?;
        let used = b.used_today(me, t) + 1;
        b.used.insert(me.to_string(), used);
        b.hooks.push(h.clone());
        used
    };
    save();
    let mut v = shown(&h);
    v["secret"] = json!(h.secret);
    v["cost"] = cost(used);
    v["check"] = json!("Keep the secret, it is shown once. Each message has x-btb-timestamp and x-btb-signature: the hex HMAC SHA-256 of \"<timestamp>.<body>\" with the secret.");
    Ok(v)
}

pub async fn dispatch(name: &str, a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let me = crate::follow::owner().map_err(|_| ToolError("Webhooks belong to an account. Send your free BTB key (btb_...) as x-api-key. Make one at https://btb.finance/account".into()))?;
    match name {
        "create_webhook" => create(a, ctx, &me).await,
        "list_webhooks" => {
            let mut b = book().lock().unwrap();
            let used = b.used_today(&me, now());
            let l: Vec<Value> = b.hooks.iter().filter(|h| h.owner == me).map(shown).collect();
            Ok(json!({ "count": l.len(), "limit": PER_ACCOUNT, "cost": cost(used), "webhooks": l, "canWatch": FEEDS.iter().map(|f| json!({ "tool": listed(f.0), "leastSeconds": f.1 })).collect::<Vec<_>>() }))
        }
        "delete_webhook" => {
            let id = opt_str(a, "id")?.ok_or_else(|| bad("id is required (list_webhooks shows it)"))?;
            let gone = {
                let mut b = book().lock().unwrap();
                let n = b.hooks.len();
                b.hooks.retain(|h| !(h.id == id && h.owner == me));
                b.hooks.len() < n
            };
            if gone { save(); }
            Ok(json!({ "deleted": gone, "id": id }))
        }
        _ => Err(bad("unknown webhook tool")),
    }
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "create_webhook", "title": "Get new data sent to your server",
            "description": format!("Your server gets the full new answer of a BTB data call each time that data changes: token and pool prices, lending rates, yields, pools, funding rates, tokenized assets, gas. No need to ask again and again. Needs your free BTB key. The first message is sent at once as a test. Each is signed. {FREE_A_DAY} messages a day are free, then ${} each from your balance; a message that did not arrive costs nothing.", PRICE as f64 / 1e6),
            "inputSchema": { "type": "object", "properties": {
                "tool": { "type": "string", "enum": FEEDS.iter().map(|f| listed(f.0)).collect::<Vec<_>>(), "description": "The data call to watch." },
                "args": { "type": "object", "description": "Its arguments, as in a normal call, e.g. {\"chain\":\"base\",\"token\":\"WETH\"}." },
                "url": { "type": "string", "description": "https:// address of your server. It must answer 2xx within 10 seconds." },
                "everySeconds": { "type": "number", "minimum": 10, "maximum": 86400, "description": "Shortest time between two messages. Default 60. token/onchain_price and pool/price can go to 10, the rest to 60." },
                "minChangePct": { "type": "number", "exclusiveMinimum": 0, "maximum": 1000, "description": "Only when a number moved by this many percent since the last message, e.g. 0.5. Without it, any change." },
                "watch": { "type": "array", "items": { "type": "string" }, "maxItems": 20, "description": "Only look at these fields of the answer, e.g. [\"priceUsd\"]. The message still carries the full answer." }
            }, "required": ["tool", "url"] },
            "annotations": write
        }),
        json!({
            "name": "list_webhooks", "title": "Your data webhooks",
            "description": "Your account's data webhooks: what each watches, whether messages arrive, the last error, messages used today, and every call that can be watched. Needs your BTB key.",
            "inputSchema": { "type": "object", "properties": {} }, "annotations": read
        }),
        json!({
            "name": "delete_webhook", "title": "Delete a data webhook",
            "description": "Stop and delete one of your account's data webhooks. Needs your BTB key.",
            "inputSchema": { "type": "object", "properties": { "id": { "type": "string", "description": "From create_webhook or list_webhooks, wh_..." } }, "required": ["id"] }, "annotations": write
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(a: Value, b: Value, min: Option<f64>, watch: &[&str]) -> bool {
        let w: Vec<String> = watch.iter().map(|x| x.to_string()).collect();
        changed(&leaves(&a, &w), &leaves(&b, &w), min)
    }

    #[test]
    fn only_a_real_change_is_told() {
        let a = json!({ "priceUsd": 100.0, "secondsAgo": 3, "updatedAt": "x" });
        assert!(!moved(a.clone(), json!({ "priceUsd": 100.0, "secondsAgo": 9, "updatedAt": "y" }), None, &[]));
        assert!(moved(a.clone(), json!({ "priceUsd": 100.1, "secondsAgo": 3 }), None, &[]));
        assert!(!moved(a.clone(), json!({ "priceUsd": 100.1 }), Some(0.5), &[]));
        assert!(moved(a.clone(), json!({ "priceUsd": 99.4 }), Some(0.5), &[]));
        assert!(moved(a, json!({ "priceUsd": null }), Some(50.0), &[]));
        // Up from nothing is a move of any size.
        assert!(moved(json!({ "apy": 0.0 }), json!({ "apy": 0.1 }), Some(5.0), &[]));
    }

    #[test]
    fn rows_that_only_change_places_are_no_news() {
        let (x, y) = (json!({ "pool": "a", "apy": 1.0 }), json!({ "pool": "b", "apy": 2.0 }));
        assert!(!moved(json!({ "l": [x, y] }), json!({ "l": [y, x] }), None, &[]));
        assert!(moved(json!({ "l": [x, y] }), json!({ "l": [x] }), Some(900.0), &[]), "a row that is gone");
        assert!(moved(json!({ "l": [x] }), json!({ "l": [{ "pool": "c", "apy": 1.0 }] }), Some(900.0), &[]), "another row");
    }

    #[test]
    fn watched_fields_only() {
        let a = json!({ "l": [{ "pool": "a", "apy": 1.0, "tvlUsd": 5 }] });
        assert!(!moved(a.clone(), json!({ "l": [{ "pool": "a", "apy": 1.0, "tvlUsd": 9 }] }), None, &["apy"]));
        assert!(moved(a.clone(), json!({ "l": [{ "pool": "a", "apy": 1.2, "tvlUsd": 5 }] }), None, &["apy"]));
        assert!(leaves(&a, &["nothing".into()]).is_empty());
    }

    fn hook() -> Hook {
        serde_json::from_value(json!({ "id": "wh_1", "owner": "0xa", "tool": "lending_rates", "args": {}, "url": "https://example.com", "secret": "s", "every": 60, "min_change": null, "watch": [], "created": 0, "last": {}, "checked": 1000, "next": 1060 })).unwrap()
    }

    #[test]
    fn waits_for_its_time_and_for_new_data() {
        let h = hook();
        assert!(!is_due(&h, 1059, true) && is_due(&h, 1060, true));
        assert!(!is_due(&h, 1060, false) && is_due(&h, 1600, false), "no feed moved: looked at every 10 minutes");
        assert!(is_due(&Hook { tool: "token_price".into(), ..h.clone() }, 1060, false));
        assert!(!is_due(&Hook { stopped: true, ..h }, 9_999, true));
    }

    #[test]
    fn failures_wait_longer_then_stop() {
        let (mut h, e) = (hook(), Err("no".to_string()));
        settle(&mut h, &e, Leaves::new(), 2_000);
        assert_eq!((h.fails, h.next, h.stopped, h.sent), (1, 2_060, false, 0));
        for _ in 0..10 { settle(&mut h, &e, Leaves::new(), 3_000); }
        assert_eq!(h.next, 3_000 + 3_600);
        // One success forgets the failures, and only it moves what the app was last told.
        let mut ok = h.clone();
        settle(&mut ok, &Ok(()), leaves(&json!({ "a": 1 }), &[]), 4_000);
        assert_eq!((ok.fails, ok.failing_since, ok.sent, ok.last.len(), h.last.len()), (0, None, 1, 1, 0));
        settle(&mut h, &e, Leaves::new(), 2_000 + GIVE_UP_SECS);
        assert!(h.stopped);
    }

    #[test]
    fn saved_and_loaded_the_same() {
        let mut h = hook();
        h.last = leaves(&json!({ "a": 1.5, "b": "x", "l": [{ "id": "q" }] }), &[]);
        let b = Book { hooks: vec![h.clone()], day: 1, used: [("0xa".to_string(), 7)].into() };
        let back: Book = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(back.hooks[0].last, h.last);
        let mut back = back;
        assert_eq!((back.used_today("0xa", 86_400), back.used_today("0xa", 2 * 86_400)), (7, 0));
    }

    /// The published way to check a message (HMAC SHA-256 of "<timestamp>.<body>"), against a value from openssl.
    #[test]
    fn signature_is_the_documented_one() {
        assert_eq!(sign("whsec_test", 1_798_000_000, "{\"a\":1}"), "ff089516731a07577782bd96e9dab5740b3f55aa9d43a4b69ee0d3a725bcad3c");
    }

    /// Everything that can be watched exists, reads only, and hides private parts from the list.
    #[test]
    fn feeds_are_real_reading_calls() {
        for (t, least) in FEEDS {
            assert!(crate::registry_tools::find_by_legacy(t).is_some_and(|a| a.read_only), "{t}");
            assert!(*least >= 10);
        }
        assert_eq!(feed_of("yield/compare").map_err(|e| e.0).unwrap().0, "compare_yield");
        assert!(feed_of("wallet_overview").is_err() && feed_of("build_swap").is_err());
        let text = shown(&Hook { url: "https://example.com/private-path".into(), secret: "whsec_x".into(), ..hook() }).to_string();
        assert!(!text.contains("private-path") && !text.contains("whsec_x") && !text.contains("0xa"));
    }
}
