//! Live price, pool APR, APR spike and LP range alerts, kept on disk (`btb-alerts.json.gz`) and checked every 5 minutes,
//! told in Telegram through BTB's own bot (telegram.rs) and by webhook (Discord, Slack or any HTTPS address). An alert
//! only reads and tells: it never signs, sends or moves anything.

use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use serde::{Deserialize, Serialize};
use futures::StreamExt;
use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// All alerts together, 2 to 5 KB each: under 10 MB.
const MAX_ALERTS: usize = 2_000;
/// LP alerts read a whole wallet at every check, spike alerts keep a list of pools: fewer of those.
const MAX_LP: usize = 500;
const MAX_SPIKE: usize = 500;
/// Alerts that name one wallet. Generous, because anybody can name any wallet.
const PER_WALLET: usize = 50;
/// New alerts one address can make in a day, so one caller cannot fill the list for everyone.
const PER_CALLER_DAY: u32 = 25;
const COOLDOWN_SECS: i64 = 3600;
const KINDS: [&str; 8] = ["price_above", "price_below", "pool_apr_below", "pool_apr_above", "lp_out_of_range", "lp_back_in_range", "lp_range_change", "apr_spike"];
/// Waits between tries of a message whose webhook failed, about a day in all; after the last one it is given up.
pub(crate) const RETRY_SECS: [i64; 7] = [60, 300, 900, 3600, 3 * 3600, 6 * 3600, 12 * 3600];
/// An ended alert stays in list_alerts this long, so its last message can be read.
const ENDED_KEPT_SECS: i64 = 7 * 86_400;
/// Pools one spike alert remembers having told: 16 bytes each.
const MAX_TOLD: usize = 500;
/// A pool that is not in the list, or has no number we trust, keeps its place this many checks (a day).
const GONE_CHECKS: u16 = 288;
/// Pools named in one message.
const NAMED: usize = 6;

/// Where a position stood when it was last read.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side { In, Above, Below }

/// One position an alert follows, with what it was last told about it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Watch {
    pub chain: String,
    pub manager: String,
    pub token_id: String,
    /// The pair's tokens: below the range it holds only the first, above it only the second.
    pub tokens: (String, String),
    pub side: Side,
    /// A new side seen once: it counts when the next check sees it too.
    #[serde(default)]
    pub seen_once: Option<Side>,
    #[serde(default)]
    pub warned: bool,
    /// Full reads in a row without this position.
    #[serde(default)]
    pub missing: u32,
}

/// A message waiting for its webhook.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Note {
    /// The same on every try, so a receiver can drop a message it already has.
    pub id: String,
    pub event: String,
    pub text: String,
    pub at: i64,
    #[serde(default)]
    pub position: Value,
    pub tries: usize,
    pub next: i64,
}

/// What an apr_spike alert looks for, and which pools it told about already.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Spike {
    pub min_tvl: f64,
    /// The worst risk grade that still counts, A to E.
    pub max_risk: char,
    pub per_day: u32,
    /// (pool, checks in a row without a number for it). A pool leaves when its APR falls back.
    #[serde(default)]
    pub told: Vec<(u64, u16)>,
    /// The first look only takes note of what is above already.
    #[serde(default)]
    pub begun: bool,
    /// The day (UTC) and how many messages were sent in it.
    #[serde(default)]
    pub sent: (i64, u32),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Alert {
    pub id: String,
    pub kind: String, // "price_above" | "price_below" | "pool_apr_below" | "pool_apr_above" | "lp_out_of_range"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wallet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// lp_out_of_range: only this position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_triggered_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
    pub triggered_count: u32,
    /// Secret returned once by create_alert; needed to delete the alert. Never shown by list_alerts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manage_key: Option<String>,
    /// LP alerts: which position manager the token id belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_manager: Option<String>,
    /// LP alerts: also tell once when the price comes this close (%) to an end of the range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_within_pct: Option<f64>,
    #[serde(default)]
    pub watch: Vec<Watch>,
    /// Every position of the wallet at the last full read: one that is not here is new.
    #[serde(default)]
    pub known: Vec<String>,
    /// Full reads in a row that found nothing to follow.
    #[serde(default)]
    pub misses: u32,
    #[serde(default)]
    pub outbox: Vec<Note>,
    /// The last messages, newest first, for people without a webhook.
    #[serde(default)]
    pub events: Vec<(i64, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivered_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_error: Option<String>,
    /// "ETH on Base", "WETH/USDC on Base (Uniswap V3)": what the token or pool is called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The Telegram connection the messages go to (telegram.rs), never the chat itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tg_outbox: Vec<Note>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tg_error: Option<String>,
    /// Price and pool APR alerts: told once when it is reached, and again only after it went back.
    #[serde(default)]
    pub on_change: bool,
    #[serde(default)]
    pub reached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spike: Option<Spike>,
}

impl Alert {
    fn is_lp(&self) -> bool { self.kind.starts_with("lp_") }

    /// Keeps a message and, with a webhook, puts it in line to be sent.
    pub(crate) fn tell(&mut self, event: &str, text: String, position: Value, now: i64) {
        self.triggered_count += 1;
        self.last_triggered_at = Some(now);
        self.last_message = Some(text.clone());
        self.events.insert(0, (now, text.clone()));
        self.events.truncate(10);
        let note = Note { id: format!("{}-{}", self.id, self.triggered_count), event: event.into(), text, at: now, position, tries: 0, next: now };
        if self.telegram.is_some() { line_up(&mut self.tg_outbox, note.clone()); }
        if self.webhook_url.is_some() { line_up(&mut self.outbox, note); }
    }
}

fn line_up(outbox: &mut Vec<Note>, n: Note) {
    outbox.push(n);
    let over = outbox.len().saturating_sub(20);
    outbox.drain(..over);
}

/// "$5,000", "$0.0000012": a price as a person writes it.
fn dollars(x: f64) -> String {
    if !x.is_finite() || x == 0.0 { return "$0".into(); }
    let digits = if x.abs() >= 1.0 { 2 } else { (3 - x.abs().log10().floor() as i32).clamp(2, 18) as usize };
    let t = format!("{:.digits$}", x.abs());
    let (whole, part) = t.split_once('.').unwrap_or((&t, ""));
    let mut w = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 { w.push(','); }
        w.push(c);
    }
    let part = if x.abs() >= 1.0 && part != "00" { part } else { part.trim_end_matches('0') };
    format!("{}${w}{}{part}", if x < 0.0 { "-" } else { "" }, if part.is_empty() { "" } else { "." })
}

fn percent(x: f64) -> String {
    let k = if x.abs() < 1.0 { 1000.0 } else { 10.0 };
    format!("{}%", crate::pools::num_text((x * k).round() / k))
}

/// What an alert waits for, in one line: "ETH on Base above $5,000".
pub fn title(a: &Alert) -> String {
    let x = a.threshold.unwrap_or(0.0);
    let over = if a.kind.ends_with("_above") { "above" } else { "below" };
    if a.is_lp() {
        let w = a.wallet.as_deref().unwrap_or("");
        let of = if w.len() > 12 && w.is_ascii() { format!(" of {}...{}", &w[..6], &w[w.len() - 4..]) } else { String::new() };
        let what = match (&a.token_id, a.watch.first()) {
            (Some(_), Some(p)) => format!("{}/{} position", p.tokens.0, p.tokens.1),
            (Some(id), None) => format!("Position #{id}"),
            _ => format!("Positions{of}"),
        };
        let s = if a.token_id.is_some() { "s" } else { "" };
        return match a.kind.as_str() {
            "lp_back_in_range" => format!("{what} come{s} back in range"),
            "lp_range_change" => format!("{what} leave{s} or come{s} back in range"),
            _ => format!("{what} leave{s} the range"),
        };
    }
    if let Some(s) = &a.spike {
        return format!("Pools above {} APR{}, at least {} in the pool, risk {}", percent(x), a.chain.as_deref().map(|c| format!(" on {}", chain_label(c))).unwrap_or_default(), dollars(s.min_tvl), match s.max_risk { 'A' => "A".into(), 'E' => "any".into(), g => format!("{g} or better") });
    }
    // Typed by whoever made the alert, so only plain words of it are shown in a chat.
    let own = |t: &Option<String>| t.as_deref().filter(|t| t.len() <= 80 && t.chars().all(|c| c.is_ascii_alphanumeric() || "-+$_: ".contains(c))).unwrap_or("Your choice").to_string();
    if a.kind.starts_with("pool_") {
        return format!("{} APR {over} {}", a.label.clone().unwrap_or_else(|| own(&a.pool)), percent(x));
    }
    format!("{} {over} {}", a.label.clone().unwrap_or_else(|| own(&a.token)), dollars(x))
}

fn chain_label(c: &str) -> String {
    crate::pools::chain_name_id(c).or_else(|| crate::lite::token_chain_id(c)).map(crate::portfolio::chain_label).unwrap_or_else(|| "one chain".into())
}

/// What callers see: no manage key, and only whether a webhook or Telegram is set (addresses and chats are private).
pub(crate) fn public(a: &Alert) -> Value {
    let mut v = serde_json::to_value(a).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("manage_key");
        o.remove("webhook_url");
        for k in ["watch", "known", "misses", "outbox", "events", "ended_at", "last_delivered_at", "delivery_error", "telegram", "tg_outbox", "tg_error", "on_change", "reached", "spike"] { o.remove(k); }
        o.insert("title".into(), json!(title(a)));
        o.insert("hasTelegram".into(), json!(a.telegram.is_some()));
        if matches!(a.kind.as_str(), "price_above" | "price_below" | "pool_apr_above" | "pool_apr_below") { o.insert("repeat".into(), json!(if a.on_change { "on_change" } else { "hourly" })); }
        if let Some(s) = &a.spike { o.insert("filter".into(), json!({ "minTvlUsd": s.min_tvl, "maxRisk": s.max_risk.to_string(), "maxMessagesPerDay": s.per_day, "poolsAbove": s.told.len() })); }
        o.insert("hasWebhook".into(), json!(a.webhook_url.is_some()));
        o.insert("status".into(), json!(if a.ended_at.is_some() { "ended" } else { "active" }));
        if a.is_lp() { o.insert("positions".into(), json!(a.watch.iter().map(shown).collect::<Vec<_>>())); }
        o.insert("messages".into(), json!(a.events.iter().map(|(at, text)| json!({ "at": at, "text": text })).collect::<Vec<_>>()));
        o.insert("delivery".into(), json!({ "waiting": a.outbox.len(), "lastDeliveredAt": a.last_delivered_at, "lastError": a.delivery_error, "telegram": a.telegram.as_ref().map(|_| json!({ "waiting": a.tg_outbox.len(), "lastError": a.tg_error })) }));
    }
    v
}

pub(crate) fn store() -> &'static Mutex<Vec<Alert>> {
    static S: OnceLock<Mutex<Vec<Alert>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(crate::persist::load::<Vec<Alert>>("alerts").unwrap_or_default()))
}

pub(crate) fn save(list: &[Alert]) {
    crate::persist::save("alerts", &list.to_vec());
}

/// Counts one new alert (or Telegram link) for a caller (memory only, today's numbers); false when it had its share for the day.
pub(crate) fn take_one(caller: &str, day: i64, most: u32) -> bool {
    static MADE: std::sync::LazyLock<Mutex<(i64, std::collections::HashMap<String, u32>)>> = std::sync::LazyLock::new(Default::default);
    let mut m = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if m.0 != day {
        *m = (day, Default::default());
    }
    let n = m.1.entry(caller.to_string()).or_insert(0);
    *n += 1;
    *n <= most
}

/// Every alert with its private parts, for the encrypted backup only.
pub fn export() -> Value {
    serde_json::to_value(&*store().lock().unwrap()).unwrap_or(Value::Null)
}

/// Loads alerts from a backup when there are none here.
pub fn import(v: &Value) {
    let Ok(saved) = serde_json::from_value::<Vec<Alert>>(v.clone()) else { return };
    let mut list = store().lock().unwrap();
    if list.is_empty() && !saved.is_empty() {
        *list = saved;
        save(&list);
    }
}

pub(crate) fn random_hex(prefix: &str, n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("random bytes");
    format!("{prefix}{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

fn new_id() -> String {
    random_hex("al_", 8)
}

/// A position an alert follows, as callers see it.
fn shown(w: &Watch) -> Value {
    json!({ "chain": w.chain, "tokenId": w.token_id, "positionManager": w.manager, "pair": format!("{}/{}", w.tokens.0, w.tokens.1), "state": match w.side { Side::In => "in range", Side::Above => "above its range", Side::Below => "below its range" } })
}

/// The webhook address when it is safe to call: https and a public host name. A development build also takes 127.0.0.1.
pub(crate) fn webhook(url: &str) -> Result<String, ToolError> {
    let u = url.trim();
    let p = reqwest::Url::parse(u).map_err(|_| bad("webhookUrl is not a valid address. It must start with https://."))?;
    let host = p.host_str().unwrap_or("").to_lowercase();
    if cfg!(debug_assertions) && host == "127.0.0.1" { return Ok(u.into()); }
    if p.scheme() != "https" { return Err(bad("webhookUrl must start with https://.")); }
    if !host.contains('.') || host.contains(':') || host.parse::<std::net::Ipv4Addr>().is_ok() || [".local", ".internal", ".localhost"].iter().any(|x| host.ends_with(x)) {
        return Err(bad("webhookUrl must be a public web address."));
    }
    Ok(u.into())
}

/// How the person will hear of it, said plainly. `telegram` is whether Start was pressed already.
fn told_by(webhook: Option<&str>, telegram: Option<bool>) -> String {
    let tg = match telegram {
        Some(true) => "Messages go to the connected Telegram chat. ",
        Some(false) => "Messages go to Telegram as soon as Start is pressed there. ",
        None => "",
    };
    match webhook {
        Some(u) => format!("{tg}Messages go to your webhook at {}. If it does not answer, they are tried again for about a day.", reqwest::Url::parse(u).ok().and_then(|p| p.host_str().map(String::from)).unwrap_or_default()),
        None if telegram.is_some() => tg.trim_end().into(),
        None => format!("No webhook was given, so nobody is messaged. The alert is still checked: read its messages with list_alerts. To be messaged, {}create it with webhookUrl: a Discord or Slack webhook, or any https address. BTB does not send emails.", if crate::telegram::offered() { "connect Telegram with connect_telegram, or " } else { "" }),
    }
}

/// The wallet's positions, on one chain when it is known: (rows, every place was read).
async fn read(ctx: &Ctx<'_>, wallet: &str, chain: Option<&str>, limit: u64) -> Option<(Vec<Value>, bool)> {
    let mut a = Map::new();
    a.insert("address".into(), json!(wallet));
    if let Some(c) = chain { a.insert("chain".into(), json!(c)); }
    let v = tokio::time::timeout(Duration::from_secs(limit), crate::positions::wallet_positions(&a, ctx)).await.ok()?.ok()?;
    Some((v["positions"].as_array()?.clone(), v["notRead"].as_array().is_none_or(|x| x.is_empty())))
}

pub async fn create(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let kind = opt_str(a, "kind")?.filter(|k| KINDS.contains(&k.as_str())).ok_or_else(|| bad(&format!("kind is required: one of {}", KINDS.join(", "))))?;
    let wallet = opt_str(a, "wallet")?.map(|w| w.trim().to_lowercase());
    let mut chain = opt_str(a, "chain")?;
    let token = opt_str(a, "token")?;
    let pool = opt_str(a, "pool")?;
    let threshold = opt_num(a, "threshold")?;
    let webhook_url = opt_str(a, "webhookUrl")?.filter(|u| !u.trim().is_empty()).map(|u| webhook(&u)).transpose()?;
    let token_id = opt_str(a, "tokenId")?.map(|t| t.trim().trim_start_matches('#').to_string()).filter(|t| !t.is_empty());
    let mut manager = opt_str(a, "positionManager")?.map(|m| m.trim().to_lowercase()).filter(|m| !m.is_empty());
    let warn_within_pct = opt_num(a, "warnWithinPct")?;
    let lp = kind.starts_with("lp_");
    let telegram_key = opt_str(a, "telegramKey")?.filter(|k| !k.trim().is_empty());
    let on_change = match opt_str(a, "repeat")?.as_deref() {
        Some("on_change") => true,
        Some("hourly") => false,
        // A chat is for a person: once is enough.
        None => telegram_key.is_some(),
        Some(_) => return Err(bad("repeat must be hourly or on_change.")),
    };
    let spike = if kind == "apr_spike" { Some(spike_of(a, threshold)?) } else { None };
    if spike.is_some() && let Some(c) = &chain && crate::pools::chain_name_id(c).is_none() && crate::pools::chain_key(c) != "solana" {
        return Err(bad("chain is not one this server knows. Leave it out for all chains."));
    }

    match kind.as_str() {
        "price_above" | "price_below" if token.is_none() || threshold.is_none() => {
            return Err(bad("price_above / price_below require token and threshold (USD price)."));
        }
        "pool_apr_below" | "pool_apr_above" if pool.is_none() || threshold.is_none() => {
            return Err(bad("pool_apr_below / pool_apr_above require pool (e.g. base:0x...) and threshold (APR %)."));
        }
        _ if lp && !wallet.as_deref().is_some_and(crate::launchpads::is_addr) => {
            return Err(bad(&format!("{kind} requires wallet (0x...).")));
        }
        _ => {}
    }
    if let Some(w) = warn_within_pct {
        if !lp || kind == "lp_back_in_range" { return Err(bad("warnWithinPct works with lp_out_of_range and lp_range_change.")); }
        if !(0.1..=50.0).contains(&w) { return Err(bad("warnWithinPct must be between 0.1 and 50.")); }
    }
    if lp && let Some(c) = &chain && crate::lite::token_chain_id(c).is_none() {
        return Err(bad("chain is not one this server knows."));
    }
    let now = chrono::Utc::now().timestamp();
    let channel = {
        let l = store().lock().unwrap();
        has_room(&l, wallet.as_deref(), lp, spike.is_some())?;
        match &telegram_key {
            Some(k) => {
                let d = crate::telegram::desk().lock().unwrap();
                let c = crate::telegram::channel(&d, k, now)?;
                crate::telegram::room(&d, &l, &c.id)?;
                Some(c)
            }
            None => None,
        }
    };
    let caller = crate::CALLER_IP.try_with(Clone::clone).unwrap_or_else(|_| "unknown".into());
    if !take_one(&caller, now / 86_400, PER_CALLER_DAY) {
        return Err(bad(&format!("Limit of {PER_CALLER_DAY} new alerts a day reached. Try again tomorrow.")));
    }

    let mut state = "Watching from the next check.".to_string();
    let label = match kind.as_str() {
        "price_above" | "price_below" => {
            let id = chain.as_deref().and_then(crate::lite::token_chain_id).unwrap_or(8453);
            // The first list of a chain can take long to download; the alert does not wait for it.
            let list = tokio::time::timeout(Duration::from_secs(8), crate::tokens::token_list(ctx.http, id)).await.ok().filter(|l| !l.is_empty());
            let hit = list.as_ref().and_then(|l| find_token(l, token.as_deref().unwrap_or("")));
            if list.is_some() && hit.is_none() { state = "This token is not in our price list for that chain, so nothing can be told until it is.".into(); }
            if let Some(p) = hit.and_then(|t| price_of(id, t)) { state = format!("It is at {} now.", dollars(p)); }
            hit.map(|t| format!("{} on {}", clean(&t.symbol), crate::portfolio::chain_label(id)))
        }
        "pool_apr_above" | "pool_apr_below" => {
            let p = find_pool(&ctx.snap.pools, pool.as_deref().unwrap_or(""));
            if p.is_none() { state = "This pool is not in our list right now, so nothing can be told until it is.".into(); }
            p.map(pool_name)
        }
        _ => None,
    };
    let mut rows = Vec::new();
    if lp {
        match read(ctx, wallet.as_deref().unwrap_or(""), chain.as_deref(), 45).await {
            Some((all, full)) => {
                let hits: Vec<Value> = all.iter().filter(|r| r["closed"] != true && picks(token_id.as_deref(), manager.as_deref(), r)).cloned().collect();
                if token_id.is_some() && hits.len() > 1 {
                    let which: Vec<String> = hits.iter().map(|r| format!("{} on {} ({}, positionManager {})", clean_pair(r).0 + "/" + &clean_pair(r).1, r["chain"].as_str().unwrap_or("?"), r["dex"].as_str().unwrap_or("?"), r["positionManager"].as_str().unwrap_or("?"))).collect();
                    return Err(bad(&format!("This tokenId matches {} positions of the wallet: {}. Pass chain or positionManager to pick one.", hits.len(), which.join("; "))));
                }
                if hits.is_empty() && full {
                    return Err(bad(&if let Some(id) = &token_id { format!("Position #{id} was not found in this wallet. It may be closed, or on another chain.") } else { "This wallet has no open LP positions to watch.".into() }));
                }
                if token_id.is_some() && let Some(r) = hits.first() {
                    chain = r["chain"].as_str().map(String::from);
                    manager = r["positionManager"].as_str().map(str::to_lowercase);
                }
                if hits.is_empty() { state = "The position could not be read right now. It is watched from the first check that reads it.".into(); }
                rows = all;
            }
            None => state = "The positions could not be read right now. They are watched from the first check that reads them.".into(),
        }
    }

    let mut alert = Alert {
        id: new_id(), kind, wallet, chain, token, pool, token_id, threshold, webhook_url,
        created_at: now, last_triggered_at: None, last_message: None, triggered_count: 0,
        manage_key: Some(random_hex("ak_", 24)),
        position_manager: manager, warn_within_pct, watch: vec![], known: vec![], misses: 0, outbox: vec![], events: vec![], ended_at: None, last_delivered_at: None, delivery_error: None,
        label, telegram: channel.as_ref().map(|c| c.id.clone()), tg_outbox: vec![], tg_error: None, on_change, reached: false, spike,
    };
    if alert.spike.is_some() && !ctx.snap.pools.is_empty() {
        let (high, seen) = survey(&ctx.snap.pools, alert.threshold.unwrap_or(0.0) * FALL_BACK, now);
        state = begin_spike(&mut alert, &high, &seen)?;
    }
    if !rows.is_empty() {
        begin(&mut alert, &rows);
        if !alert.watch.is_empty() { state = at_start(&alert, &rows); }
    }

    {
        let mut list = store().lock().unwrap();
        has_room(&list, alert.wallet.as_deref(), lp, alert.spike.is_some())?;
        list.push(alert.clone());
        save(&list);
    }
    let started = channel.as_ref().map(|c| c.connected());
    Ok(json!({
        "created": true,
        "summary": format!("{state} {}", match (started, alert.webhook_url.is_some()) {
            (Some(true), _) => "You will be told in Telegram.",
            (Some(false), _) => "You will be told in Telegram once you press Start there.",
            (None, true) => "You will be told by webhook.",
            _ => "No webhook was given, so read its messages with list_alerts.",
        }),
        "alert": public(&alert),
        "delivery": told_by(alert.webhook_url.as_deref(), started),
        "manageKey": alert.manage_key,
        "manageKeyNote": "Keep this key: it is shown only once and is needed to delete the alert.",
        "note": if alert.spike.is_some() { "Checked every 5 minutes against BTB's pool list, which is built anew every few hours. Each pool is told once, and again only after its APR fell back. Pools whose APR rests on too few days of measuring are left out. A high APR rarely lasts." } else if alert.on_change { "Checked every 5 minutes. Told once when it is reached, and again only after it went back." } else if lp { "Checked every 5 minutes. A change counts when two checks in a row see it, so a message comes 5 to 10 minutes after the price moved, once per change. The alert only tells: it never signs or moves anything." } else { "Checked every 5 minutes. While the condition stays true it is told again at most once an hour. If webhookUrl is set, a JSON POST { text, alert, triggeredAt } is sent." }
    }))
}

fn has_room(list: &[Alert], wallet: Option<&str>, lp: bool, spike: bool) -> Result<(), ToolError> {
    let live = || list.iter().filter(|a| a.ended_at.is_none());
    if list.len() >= MAX_ALERTS || lp && live().filter(|a| a.is_lp()).count() >= MAX_LP || spike && live().filter(|a| a.spike.is_some()).count() >= MAX_SPIKE {
        return Err(bad("The alert list is full right now. Try again later."));
    }
    if wallet.is_some_and(|w| live().filter(|a| a.wallet.as_deref() == Some(w)).count() >= PER_WALLET) {
        return Err(bad(format!("This wallet already has {PER_WALLET} alerts. Delete one first.")));
    }
    Ok(())
}

// ---- names ----

/// A token's symbol. It comes from a contract anybody can write and ends up in a chat, so anything but a plain ticker is
/// dropped: a name with a web address in it would become a link there.
fn clean(s: &str) -> String {
    let s = s.trim().replace('\u{20ae}', "T");
    let plain = |s: &str| !s.is_empty() && s.len() <= 24 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-+$_".contains(c));
    // Bridged coins: USDC.e, USDT.b
    let base = s.strip_suffix(".e").or_else(|| s.strip_suffix(".b")).unwrap_or(&s);
    if plain(base) { s } else { "token".into() }
}

/// "WETH/USDC on Base (Uniswap V3)".
fn pool_name(p: &crate::pools::Pool) -> String {
    let pair: Vec<String> = p.pair.split('-').map(clean).take(4).collect();
    let dex: String = crate::tools::dex_label(p).chars().filter(|c| c.is_ascii_alphanumeric() || " ()+-".contains(*c)).take(40).collect();
    let chain: String = p.chain.chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ').take(24).collect();
    format!("{} on {chain} ({dex})", pair.join("/"))
}

fn find_token<'a>(list: &'a [crate::tokens::Tok], want: &str) -> Option<&'a crate::tokens::Tok> {
    let w = want.trim().to_lowercase();
    list.iter().find(|t| t.address == w || t.symbol.to_lowercase() == w)
}

fn find_pool<'a>(pools: &'a [crate::pools::Pool], want: &str) -> Option<&'a crate::pools::Pool> {
    let key = want.trim().to_lowercase();
    pools.iter().find(|p| crate::pools::pool_key(p).to_lowercase() == key || p.id.eq_ignore_ascii_case(&key))
}

// ---- APR spikes ----

/// A pool has fallen back when its APR is under this part of the number asked for, so one that sits on it is told once.
const FALL_BACK: f64 = 0.9;

fn spike_of(a: &Map<String, Value>, threshold: Option<f64>) -> Result<Spike, ToolError> {
    if !threshold.is_some_and(|t| (5.0..=100_000.0).contains(&t)) { return Err(bad("apr_spike requires threshold: an APR in %, at least 5.")); }
    let min_tvl = opt_num(a, "minTvlUsd")?.unwrap_or(1_000_000.0);
    if !(10_000.0..=1e12).contains(&min_tvl) { return Err(bad("minTvlUsd must be at least 10000.")); }
    let risk = opt_str(a, "maxRisk")?.unwrap_or_else(|| "B".into()).trim().to_uppercase();
    let max_risk = risk.chars().next().filter(|c| risk.len() == 1 && crate::pools::LETTERS.contains(c)).ok_or_else(|| bad("maxRisk must be A, B, C, D or E."))?;
    let per_day = opt_num(a, "maxMessagesPerDay")?.unwrap_or(5.0);
    if !(1.0..=20.0).contains(&per_day) { return Err(bad("maxMessagesPerDay must be between 1 and 20.")); }
    Ok(Spike { min_tvl, max_risk, per_day: per_day as u32, told: vec![], begun: false, sent: (0, 0) })
}

/// A pool with a high APR, once for all alerts.
struct High {
    id: u64,
    apr: f64,
    tvl: f64,
    risk: char,
    chain: String,
    name: String,
    link: String,
    measured: bool,
    /// What a range nobody touched really earned over up to 30 days, as a yearly rate.
    real: Option<f64>,
}

/// The same number for the same pool on every run (FNV-1a), so the told ones survive a restart.
fn pool_id(key: &str) -> u64 {
    key.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// One pass over the pool list for all alerts together: the pools at or above `floor`, and every pool that has a number we
/// trust. Left out: an APR of low confidence, and one last read more than a day ago.
fn survey(pools: &[crate::pools::Pool], floor: f64, now: i64) -> (Vec<High>, std::collections::HashSet<u64>) {
    let (mut high, mut seen) = (Vec::new(), std::collections::HashSet::new());
    for p in pools {
        let apr = crate::pools::headline_apr(p);
        if !apr.is_finite() || crate::pools::apr_confidence(p) == "low" || p.stats_at.is_some_and(|t| now as f64 - t > 86_400.0) { continue; }
        let key = crate::pools::pool_key(p);
        let id = pool_id(&key);
        seen.insert(id);
        if apr < floor { continue; }
        let link = if p.id.bytes().all(|b| b.is_ascii_alphanumeric()) { format!("{}/pools/{}/{}", crate::pools::SITE, crate::pools::chain_slug(&p.chain), p.id) } else { String::new() };
        high.push(High { id, apr, tvl: p.tvl(), risk: crate::pools::pool_risk_ref(p).grade, chain: crate::pools::chain_key(&p.chain), name: pool_name(p), link, measured: p.apr_range.is_some(), real: Some(crate::pools::real_apr_pct(p)).filter(|r| r.is_finite()) });
    }
    (high, seen)
}

/// The pools of this alert that are above its number, biggest first.
fn above<'a>(al: &Alert, s: &Spike, high: &'a [High]) -> Vec<&'a High> {
    let (t, chain) = (al.threshold.unwrap_or(f64::INFINITY), al.chain.as_deref().map(crate::pools::chain_key));
    let mut l: Vec<&High> = high.iter().filter(|h| h.apr > t && h.tvl >= s.min_tvl && h.risk <= s.max_risk && chain.as_ref().is_none_or(|c| *c == h.chain)).collect();
    l.sort_by(|a, b| b.tvl.total_cmp(&a.tvl));
    l
}

fn begin_spike(al: &mut Alert, high: &[High], seen: &std::collections::HashSet<u64>) -> Result<String, ToolError> {
    let Some(mut s) = al.spike.clone() else { return Ok(String::new()) };
    if seen.is_empty() { return Ok("Watching from the next check.".into()); }
    let now = above(al, &s, high);
    if now.len() >= MAX_TOLD { return Err(bad(format!("{} pools are above that already. Ask for a higher APR, a bigger pool or a better risk grade.", now.len()))); }
    s.told = now.iter().map(|h| (h.id, 0)).collect();
    s.begun = true;
    al.spike = Some(s);
    Ok(match now.len() {
        0 => "No pool is above it now. You are told when one gets there.".into(),
        1 => "1 pool is above it already. You are told when another one gets there.".into(),
        n => format!("{n} pools are above it already. You are told when another one gets there."),
    })
}

/// One check of a spike alert. Pools that wait because the day's messages are used up are told the next day if they are still
/// above.
fn step_spike(al: &mut Alert, high: &[High], seen: &std::collections::HashSet<u64>, now: i64) {
    // No list, or one too old to trust: nothing is known, so nothing changes.
    if seen.is_empty() { return; }
    let Some(mut s) = al.spike.take() else { return };
    let t = al.threshold.unwrap_or(f64::INFINITY);
    if !s.begun {
        s.told = above(al, &s, high).iter().take(MAX_TOLD).map(|h| (h.id, 0)).collect();
        s.begun = true;
        al.spike = Some(s);
        return;
    }
    let aprs: std::collections::HashMap<u64, f64> = high.iter().map(|h| (h.id, h.apr)).collect();
    s.told.retain_mut(|(id, gone)| {
        if !seen.contains(id) { *gone += 1; return *gone < GONE_CHECKS; }
        *gone = 0;
        aprs.get(id).is_some_and(|x| *x >= t * FALL_BACK)
    });
    let day = now.div_euclid(86_400);
    if s.sent.0 != day { s.sent = (day, 0); }
    let told: std::collections::HashSet<u64> = s.told.iter().map(|x| x.0).collect();
    let mut new = above(al, &s, high);
    new.retain(|h| !told.contains(&h.id));
    new.truncate(MAX_TOLD - s.told.len().min(MAX_TOLD));
    if new.is_empty() || s.sent.1 >= s.per_day { al.spike = Some(s); return; }
    s.sent.1 += 1;
    s.told.extend(new.iter().map(|h| (h.id, 0)));
    let mut text = if new.len() == 1 { format!("A pool went above your {} APR:", percent(t)) } else { format!("{} pools went above your {} APR:", new.len(), percent(t)) };
    for h in new.iter().take(NAMED) {
        text += &format!("\n\n{}\n{} APR, {} in the pool, risk {}", h.name, percent(h.apr), dollars(h.tvl.round()), h.risk);
        if let Some(r) = h.real { text += &format!("\nMeasured over up to 30 days: {}", percent(r)); }
        if !h.link.is_empty() { text += &format!("\n{}", h.link); }
    }
    if new.len() > NAMED { text += &format!("\n\nAnd {} smaller ones: {}/pools", new.len() - NAMED, crate::pools::SITE); }
    text += if new.iter().take(NAMED).all(|h| h.measured) { "\n\nA high APR rarely lasts." } else { "\n\nWorked out from the last day of trading. A high APR rarely lasts." };
    if s.sent.1 >= s.per_day { text += &format!(" This was message {} of {} for today.", s.sent.1, s.per_day); }
    al.spike = Some(s);
    al.tell("apr_spike", text, Value::Null, now);
}

// ---- LP range ----

fn picks(id: Option<&str>, manager: Option<&str>, r: &Value) -> bool {
    id.is_none_or(|i| r["tokenId"].as_str() == Some(i)) && manager.is_none_or(|m| r["positionManager"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(m)))
}

fn key(r: &Value) -> String {
    format!("{}|{}|{}", r["chain"].as_str().unwrap_or(""), r["positionManager"].as_str().unwrap_or("").to_lowercase(), r["tokenId"].as_str().unwrap_or(""))
}

impl Watch {
    fn key(&self) -> String { format!("{}|{}|{}", self.chain, self.manager, self.token_id) }

    /// "VIRTUAL/WETH position", with its number when the alert covers more than one.
    fn name(&self, several: bool) -> String {
        format!("{}/{} position{}", self.tokens.0, self.tokens.1, if several { format!(" #{} on {}", self.token_id, self.chain) } else { String::new() })
    }
}

/// The pair's two symbols. They come from token contracts and end up in a chat, so anything but a plain ticker is dropped.
fn clean_pair(r: &Value) -> (String, String) {
    let ok = |s: &str| if !s.is_empty() && s.len() <= 24 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-+$_".contains(c)) { s.to_string() } else { "token".into() };
    let (b, a) = r["price"]["unit"].as_str().and_then(|u| u.split_once(" per ")).unwrap_or(("", ""));
    (ok(a), ok(b))
}

/// Where the position stands at its pool's own price, which is what decides whether it earns. None when it could not be read.
fn side_of(r: &Value) -> Option<Side> {
    match r["inRange"].as_bool()? {
        true => Some(Side::In),
        false => {
            let p = &r["price"];
            Some(if p["current"].as_f64()? < p["rangeLow"].as_f64()? { Side::Below } else { Side::Above })
        }
    }
}

/// Back in only counts a little inside: 5% of the range's width, at most 1% of the price. A price that sits on the edge
/// then does not send a stream of messages.
fn well_inside(r: &Value) -> bool {
    let p = &r["price"];
    let (Some(c), Some(lo), Some(hi)) = (p["current"].as_f64(), p["rangeLow"].as_f64(), p["rangeHigh"].as_f64()) else { return true };
    let m = ((hi - lo) * 0.05).min(c * 0.01);
    c >= lo + m && c <= hi - m
}

/// How far (in %) the price is from the nearer end of the range, and whether that is the top.
fn to_edge(r: &Value) -> Option<(f64, bool)> {
    let (lo, hi) = (r["price"]["toLowPct"].as_f64()?.abs(), r["price"]["toHighPct"].as_f64()?.abs());
    Some(if hi <= lo { (hi, true) } else { (lo, false) })
}

fn watch_of(r: &Value, warn: Option<f64>) -> Option<Watch> {
    let side = side_of(r)?;
    Some(Watch {
        chain: r["chain"].as_str()?.into(), manager: r["positionManager"].as_str().unwrap_or("").to_lowercase(), token_id: r["tokenId"].as_str()?.into(), tokens: clean_pair(r), side, seen_once: None,
        // Already close when it is first read is said there, not sent again.
        warned: side == Side::In && warn.is_some_and(|w| to_edge(r).is_some_and(|e| e.0 <= w)), missing: 0,
    })
}

/// Takes the positions as they are now as the starting point; nothing is told.
fn begin(al: &mut Alert, rows: &[Value]) {
    al.watch = rows.iter().filter(|r| r["closed"] != true && picks(al.token_id.as_deref(), al.position_manager.as_deref(), r)).filter_map(|r| watch_of(r, al.warn_within_pct)).collect();
    al.known = rows.iter().map(key).collect();
}

/// A V4 pool can stand still while the market moves on: the pool's price decides, and the difference is said.
fn market_note(r: &Value) -> String {
    let (Some(c), Some(m)) = (r["price"]["current"].as_f64(), r["price"]["market"].as_f64()) else { return String::new() };
    let off = (c / m - 1.0) * 100.0;
    if !off.is_finite() || off.abs() < 1.0 { return String::new(); }
    format!(" The pool's own price is {}% {} the market price.", crate::pools::num_text((off.abs() * 10.0).round() / 10.0), if off > 0.0 { "above" } else { "below" })
}

/// "It holds only WETH and earns nothing": what a side means for the position.
fn at_start(al: &Alert, rows: &[Value]) -> String {
    let many = al.watch.len() > 1;
    let mut t: Vec<String> = Vec::new();
    for w in al.watch.iter().filter(|w| w.side != Side::In).take(5) {
        let r = rows.iter().find(|r| key(r) == w.key()).cloned().unwrap_or(Value::Null);
        t.push(format!("Your {} is already {} its range: it holds only {} and earns nothing now.{}", w.name(many), if w.side == Side::Above { "above" } else { "below" }, if w.side == Side::Above { &w.tokens.1 } else { &w.tokens.0 }, market_note(&r)));
    }
    let inside = al.watch.iter().filter(|w| w.side == Side::In).count();
    if inside > 0 { t.push(if many { format!("{inside} of {} positions are in range now.", al.watch.len()) } else { format!("Your {} is in range now.{}", al.watch[0].name(false), rows.iter().find(|r| key(r) == al.watch[0].key()).map(market_note).unwrap_or_default()) }); }
    if let Some(w) = al.warn_within_pct && al.watch.iter().any(|w| w.warned) { t.push(format!("It is already within {}% of the edge.", crate::pools::num_text(w))); }
    t.push(match (al.kind.as_str(), inside < al.watch.len()) {
        ("lp_back_in_range", _) => "You are told when it comes back in range.",
        ("lp_range_change", _) => "You are told at the next change, out or back in.",
        (_, true) => "You are told the next time it leaves its range after coming back. Use kind lp_range_change to also hear when it comes back.",
        _ => "You are told when it leaves its range.",
    }.into());
    t.join(" ")
}

/// One check of an LP alert against the wallet's positions. `full` is false when some place could not be read: then a
/// position that is not there may only be unread, so it is not called closed.
fn step(al: &mut Alert, rows: &[Value], full: bool, now: i64) {
    if al.ended_at.is_some() { return; }
    let open: Vec<&Value> = rows.iter().filter(|r| r["closed"] != true).collect();
    let several = al.token_id.is_none() && al.watch.len() > 1;
    let mut say: Vec<(&str, String, Value)> = Vec::new();
    let mut gone: Vec<(usize, Option<Watch>)> = Vec::new();
    let known = al.known.clone();
    let mut taken: Vec<String> = al.watch.iter().map(Watch::key).collect();
    let warn = al.warn_within_pct;
    for (i, w) in al.watch.iter_mut().enumerate() {
        let k = w.key();
        let Some(r) = open.iter().find(|r| key(r) == k) else {
            if !full { continue; }
            w.missing += 1;
            if w.missing < 2 { continue; }
            // A rebalance closes the position and opens a new one of the same pair: the alert moves to it.
            let new = open.iter().filter(|r| r["chain"].as_str() == Some(&w.chain) && r["positionManager"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(&w.manager)) && clean_pair(r) == w.tokens && !known.contains(&key(r)) && !taken.contains(&key(r)))
                .max_by_key(|r| r["tokenId"].as_str().and_then(|x| x.parse::<u128>().ok()));
            let next = new.and_then(|r| watch_of(r, warn));
            if let Some(n) = &next { taken.push(n.key()); }
            gone.push((i, next));
            continue;
        };
        w.missing = 0;
        let Some(side) = side_of(r) else { continue };
        if side == w.side || side == Side::In && !well_inside(r) {
            w.seen_once = None;
        } else if w.seen_once != Some(side) {
            w.seen_once = Some(side);
        } else {
            w.seen_once = None;
            w.side = side;
            let name = w.name(several);
            let told = match side {
                Side::In => { w.warned = warn.is_some_and(|x| to_edge(r).is_some_and(|e| e.0 <= x * 1.5)); al.kind != "lp_out_of_range" }
                _ => al.kind != "lp_back_in_range",
            };
            if told {
                let text = match side {
                    Side::In => format!("Your {name} is back in its range. It holds {} and {} and earns again.", w.tokens.0, w.tokens.1),
                    Side::Above => format!("Your {name} rose above its range. It now holds only {} and has stopped earning.", w.tokens.1),
                    Side::Below => format!("Your {name} fell below its range. It now holds only {} and has stopped earning.", w.tokens.0),
                };
                say.push((if side == Side::In { "back_in_range" } else { "out_of_range" }, text + &market_note(r), shown(w)));
            }
        }
        if let (Some(x), Side::In, Side::In, Some((far, top))) = (warn, w.side, side, to_edge(r)) {
            if !w.warned && far <= x {
                w.warned = true;
                say.push(("near_edge", format!("Your {} is {}% from the {} of its range. It still earns, but past that it stops.", w.name(several), crate::pools::num_text((far * 10.0).round() / 10.0), if top { "top" } else { "bottom" }), shown(w)));
            } else if far > x * 1.5 {
                w.warned = false;
            }
        }
    }
    for (i, next) in gone.iter().rev() {
        let old = al.watch.remove(*i);
        let name = format!("{}/{} position #{}", old.tokens.0, old.tokens.1, old.token_id);
        match next {
            Some(n) => {
                say.push(("position_moved", format!("Your {name} was closed and replaced by #{}. This alert now watches #{}, which is {}.", n.token_id, n.token_id, match n.side { Side::In => "in range", Side::Above => "above its range", Side::Below => "below its range" }), shown(n)));
                if al.token_id.is_some() { al.token_id = Some(n.token_id.clone()); }
                al.watch.push(n.clone());
            }
            None if al.token_id.is_some() || al.watch.is_empty() => {
                al.ended_at = Some(now);
                say.push(("ended", format!("Your {name} is closed or has left this wallet. This alert has ended."), shown(&old)));
            }
            None => say.push(("position_closed", format!("Your {name} is closed or has left this wallet. This alert still watches your other positions."), shown(&old))),
        }
    }
    // A position opened later, or one that could not be read before, starts from where it is now.
    if al.ended_at.is_none() {
        let new: Vec<Watch> = open.iter().filter(|r| picks(al.token_id.as_deref(), al.position_manager.as_deref(), r) && !al.watch.iter().any(|w| w.key() == key(r))).filter_map(|r| watch_of(r, warn)).collect();
        al.watch.extend(new);
        if al.watch.is_empty() && full && al.token_id.is_some() {
            al.misses += 1;
            if al.misses >= 2 {
                al.ended_at = Some(now);
                say.push(("ended", format!("Position #{} is closed or not in this wallet. This alert has ended.", al.token_id.as_deref().unwrap_or("?")), Value::Null));
            }
        } else { al.misses = 0; }
    }
    // While a position is missing, a new one must stay new until the second look.
    if full && al.watch.iter().all(|w| w.missing == 0) { al.known = rows.iter().map(key).collect(); }
    for (event, text, position) in say { al.tell(event, text, position, now); }
}

// ---- delivery ----

/// The words of a message, with the time when it comes late.
pub(crate) fn note_text(n: &Note, now: i64) -> String {
    let late = if now - n.at > 900 { format!(" (This happened at {} UTC.)", chrono::DateTime::from_timestamp(n.at, 0).map(|t| t.format("%b %-d, %H:%M").to_string()).unwrap_or_default()) } else { String::new() };
    format!("{}{late}", n.text)
}

/// What is posted: Slack refuses fields it does not know, the others ignore them.
fn body(url: &str, al: &Alert, n: &Note, now: i64) -> Value {
    let text = note_text(n, now);
    if url.starts_with("https://hooks.slack.com/") { return json!({ "text": text }); }
    json!({ "text": text, "content": text, "allowed_mentions": { "parse": [] }, "event": n.event, "position": n.position, "deliveryId": n.id, "attempt": n.tries + 1, "triggeredAt": n.at, "alert": public(al) })
}

/// True when every address of the host is a public one.
pub(crate) async fn public_host(url: &str) -> bool {
    if cfg!(debug_assertions) && url.starts_with("http://127.0.0.1") { return true; }
    let Some(host) = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)) else { return false };
    let Ok(l) = tokio::net::lookup_host((host.as_str(), 443)).await else { return false };
    let l: Vec<_> = l.collect();
    !l.is_empty() && l.iter().all(|a| match a.ip().to_canonical() {
        std::net::IpAddr::V4(i) => !(i.is_private() || i.is_loopback() || i.is_link_local() || i.is_unspecified() || i.is_broadcast() || i.octets()[0] == 100 && (64..128).contains(&i.octets()[1])),
        std::net::IpAddr::V6(i) => !(i.is_loopback() || i.is_unspecified() || i.is_unique_local() || i.is_unicast_link_local()),
    })
}

/// Sends the oldest waiting message of each alert, one at a time per alert so they arrive in order. A failed one stays and is
/// tried again later under the same id. Returns whether anything changed.
async fn deliver(store: &Mutex<Vec<Alert>>, now: i64) -> bool {
    static C: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(10)).build().expect("webhook client"));
    let due: Vec<(Alert, Note)> = store.lock().unwrap().iter().filter_map(|a| Some((a.clone(), a.outbox.first().filter(|n| n.next <= now)?.clone()))).collect();
    let any = !due.is_empty();
    futures::stream::iter(due).for_each_concurrent(8, |(al, n)| async move {
        let url = al.webhook_url.clone().unwrap_or_default();
        // Deleted while it waited its turn: nothing more is sent.
        let there = || store.lock().unwrap().iter().any(|a| a.id == al.id);
        let sent = if !public_host(&url).await { Err("the webhook host was not found".to_string()) } else if !there() { return } else {
            match C.post(&url).header("x-btb-delivery", &n.id).json(&body(&url, &al, &n, now)).send().await {
                Ok(r) if r.status().is_success() => Ok(()),
                Ok(r) => Err(format!("the webhook answered {}", r.status().as_u16())),
                // The address is private, and a request error would carry it.
                Err(e) => Err(if e.is_timeout() { "the webhook did not answer in time" } else { "the webhook could not be reached" }.to_string()),
            }
        };
        let mut l = store.lock().unwrap();
        let Some(a) = l.iter_mut().find(|a| a.id == al.id) else { return };
        let Some(i) = a.outbox.iter().position(|x| x.id == n.id) else { return };
        match sent {
            Ok(()) => { a.outbox.remove(i); a.last_delivered_at = Some(now); a.delivery_error = None; }
            Err(e) => {
                let tries = n.tries + 1;
                match RETRY_SECS.get(n.tries) {
                    Some(wait) => { a.outbox[i].tries = tries; a.outbox[i].next = now + wait; a.delivery_error = Some(format!("{e} (try {tries}); trying again")); }
                    None => { a.outbox.remove(i); a.delivery_error = Some(format!("{e}; one message was given up after {tries} tries")); }
                }
            }
        }
    }).await;
    any
}

pub fn list(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.map(|w| w.trim().to_lowercase());
    let id = opt_str(a, "id")?;
    let ids: Option<Vec<String>> = opt_str(a, "ids")?.map(|l| l.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).take(100).collect());
    if wallet.is_none() && id.is_none() && ids.is_none() {
        return Err(bad("Pass wallet (0x...), id or ids to list alerts."));
    }
    let rows: Vec<Value> = store()
        .lock()
        .unwrap()
        .iter()
        .filter(|al| wallet.as_ref().is_none_or(|w| al.wallet.as_deref() == Some(w.as_str())))
        .filter(|al| id.as_ref().is_none_or(|i| &al.id == i))
        .filter(|al| ids.as_ref().is_none_or(|l| l.contains(&al.id)))
        .map(public)
        .collect();
    Ok(json!({ "count": rows.len(), "alerts": rows, "telegramAvailable": crate::telegram::offered() }))
}

pub fn delete(id: &str, key: &str) -> Result<Value, ToolError> {
    let mut list = store().lock().unwrap();
    match list.iter().find(|a| a.id == id) {
        None => return Ok(json!({ "deleted": false, "id": id })),
        Some(a) if a.manage_key.as_deref() != Some(key) => {
            return Err(bad("manageKey does not match this alert. Use the key create_alert returned."));
        }
        Some(_) => {}
    }
    let before = list.len();
    let chats: Vec<String> = list.iter().filter(|a| a.id == id).filter_map(|a| a.telegram.clone()).collect();
    list.retain(|a| a.id != id);
    let removed = list.len() < before;
    if removed {
        crate::telegram::alert_gone(&mut crate::telegram::desk().lock().unwrap(), &mut list, &chats);
        save(&list);
    }
    Ok(json!({ "deleted": removed, "id": id }))
}

/// How a price or pool APR stands to what the alert waits for.
struct Reading {
    reached: bool,
    /// Back on the other side by a margin (1% of a price, 10% of an APR), so a number that sits on the edge is told once.
    back: bool,
    text: String,
}

fn reading(above: bool, x: f64, t: f64, margin: f64, text: String) -> Reading {
    if above { Reading { reached: x >= t, back: x < t - t.abs() * margin, text } } else { Reading { reached: x <= t, back: x > t + t.abs() * margin, text } }
}

/// None when it could not be read: that says nothing either way.
async fn check_one(app: &crate::App, snap: Option<&crate::snapshot::Snapshot>, al: &Alert) -> Option<Reading> {
    let t = al.threshold?;
    let above = al.kind.ends_with("_above");
    match al.kind.as_str() {
        "pool_apr_below" | "pool_apr_above" => {
            let p = find_pool(&snap?.pools, al.pool.as_deref()?)?;
            let apr = crate::pools::headline_apr(p);
            if !apr.is_finite() { return None; }
            Some(reading(above, apr, t, 0.1, format!("{} pays {} APR now, {} your {}.{}", pool_name(p), percent(apr), if above { "above" } else { "below" }, percent(t), if crate::pools::apr_confidence(p) == "low" { " It was measured for only a few days, so do not rely on it." } else { "" })))
        }
        "price_above" | "price_below" => {
            let chain_id = al.chain.as_deref().and_then(crate::lite::token_chain_id).unwrap_or(8453);
            let list = crate::tokens::token_list(&app.http, chain_id).await;
            let hit = find_token(&list, al.token.as_deref()?)?;
            let price = price_of(chain_id, hit)?;
            Some(reading(above, price, t, 0.01, format!("{} is at {} on {}, {} your {}.", clean(&hit.symbol), dollars(price), crate::portfolio::chain_label(chain_id), if above { "above" } else { "below" }, dollars(t))))
        }
        _ => None,
    }
}

fn price_of(chain: i64, t: &crate::tokens::Tok) -> Option<f64> {
    // Pools hold the chain's own coin wrapped.
    let native = t.address == "0x0000000000000000000000000000000000000000";
    let at = if native { crate::tokens::wrapped_native(chain).map(str::to_lowercase) } else { Some(t.address.clone()) };
    Some(newest(t.price.filter(|p| *p > 0.0)?, at.and_then(|a| crate::prices::usd_of(&[(chain, a)]).into_values().next())))
}

/// The price an alert on this token would be checked against now.
pub async fn price_now(http: &reqwest::Client, chain: i64, token: &str) -> Option<f64> {
    price_of(chain, find_token(&crate::tokens::token_list(http, chain).await, token)?)
}

/// The list's price can be an hour old; the one read from the pools is seconds old. A pool that is far off the list says more
/// about that pool than about the token.
fn newest(listed: f64, live: Option<f64>) -> f64 {
    live.filter(|l| l.is_finite() && *l > 0.0 && (l / listed - 1.0).abs() <= 0.3).unwrap_or(listed)
}

/// Whether a reading is told now, and what the alert remembers of it.
fn decide(al: &mut Alert, r: &Reading, now: i64) -> bool {
    let quiet = al.last_triggered_at.is_some_and(|t| now - t < COOLDOWN_SECS);
    if !al.on_change { return r.reached && !quiet; }
    if al.reached {
        if r.back { al.reached = false; }
        return false;
    }
    if !r.reached || quiet { return false; }
    al.reached = true;
    true
}

/// Reads each wallet once and checks its LP alerts against it.
async fn check_lp(app: &crate::App, snap: &crate::snapshot::Snapshot, list: &[Alert]) {
    let groups: std::collections::BTreeSet<(String, Option<String>)> = list.iter().filter(|a| a.is_lp() && a.ended_at.is_none()).filter_map(|a| Some((a.wallet.clone()?, a.chain.clone()))).collect();
    futures::stream::iter(groups).for_each_concurrent(4, |(w, chain)| async move {
        let ctx = Ctx { snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
        let Some((rows, full)) = read(&ctx, &w, chain.as_deref(), 150).await else { return };
        let now = chrono::Utc::now().timestamp();
        for al in store().lock().unwrap().iter_mut().filter(|a| a.is_lp() && a.wallet.as_ref() == Some(&w) && a.chain == chain) { step(al, &rows, full, now); }
    }).await;
}

/// Starts the background check (every 5 minutes) and the sender of waiting messages (every 20 seconds).
pub fn start(app: crate::App) {
    crate::telegram::start();
    tokio::spawn(async {
        let mut tick = tokio::time::interval(Duration::from_secs(20));
        loop {
            tick.tick().await;
            if deliver(store(), chrono::Utc::now().timestamp()).await { save(&store().lock().unwrap()); }
        }
    });
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(300));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tick.tick().await;
            let now = chrono::Utc::now().timestamp();
            let now_list: Vec<Alert> = store().lock().unwrap().clone();
            if now_list.is_empty() {
                crate::telegram::sweep(&mut crate::telegram::desk().lock().unwrap(), &mut [], now);
                continue;
            }
            let snap = app.snap.read().await.clone();
            let mut updates: Vec<(String, Reading)> = Vec::new();
            for al in now_list.iter().filter(|a| !a.is_lp() && a.spike.is_none() && a.ended_at.is_none() && (a.on_change || a.last_triggered_at.is_none_or(|t| now - t >= COOLDOWN_SECS))) {
                if let Some(r) = check_one(&app, snap.as_deref(), al).await { updates.push((al.id.clone(), r)); }
            }
            // One pass over the pools for all spike alerts, down to the lowest number anyone waits for.
            let floor = now_list.iter().filter(|a| a.spike.is_some()).filter_map(|a| a.threshold).reduce(f64::min).map(|t| t * FALL_BACK);
            let spikes = floor.zip(snap.as_deref()).map(|(f, s)| survey(&s.pools, f, now));
            if let Some(s) = snap.as_deref() { check_lp(&app, s, &now_list).await; }
            let mut list = store().lock().unwrap();
            for (id, r) in updates {
                if let Some(al) = list.iter_mut().find(|a| a.id == id) && decide(al, &r, now) { let kind = al.kind.clone(); al.tell(&kind, r.text, Value::Null, now); }
            }
            if let Some((high, seen)) = &spikes {
                // One made since the pass started may wait for a lower number than was looked for: its turn is the next check.
                for al in list.iter_mut().filter(|a| a.spike.is_some() && now_list.iter().any(|n| n.id == a.id)) { step_spike(al, high, seen, now); }
            }
            let old: Vec<String> = list.iter().filter(|a| a.ended_at.is_some_and(|t| now - t >= ENDED_KEPT_SECS)).filter_map(|a| a.telegram.clone()).collect();
            list.retain(|a| a.ended_at.is_none_or(|t| now - t < ENDED_KEPT_SECS));
            {
                let mut desk = crate::telegram::desk().lock().unwrap();
                crate::telegram::alert_gone(&mut desk, &mut list, &old);
                crate::telegram::sweep(&mut desk, &mut list, now);
            }
            save(&list);
        }
    });
}

pub async fn dispatch(name: &str, a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    match name {
        "create_alert" => create(a, ctx).await,
        "list_alerts" => list(a),
        "connect_telegram" => crate::telegram::connect(a),
        "disconnect_telegram" => crate::telegram::disconnect(a),
        "delete_alert" => {
            let id = opt_str(a, "id")?.ok_or_else(|| bad("id is required"))?;
            let key = opt_str(a, "manageKey")?.ok_or_else(|| bad("manageKey is required (create_alert returned it)"))?;
            delete(&id, &key)
        }
        _ => Err(bad("unknown alert tool")),
    }
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "create_alert",
            "title": "Create a price, APR, APR spike or LP range alert",
            "description": "Subscribe to live alerts checked every 5 minutes: token price above/below a USD target, pool APR above/below a %, or an LP position leaving its range, coming back into it, or both (staked and Uniswap V4 positions too), or any pool that matches a filter going above an APR (apr_spike). An LP alert is told once per change, says at creation if the position is already out, follows a rebalanced position to its new tokenId and ends when it is closed. Messages go to Telegram (telegramKey from connect_telegram), to webhookUrl (Discord, Slack or your own address), or both, and are tried again when one fails; without either, nobody is messaged and they are read with list_alerts. Tell the person which applies. Free.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": KINDS, "description": "lp_out_of_range: told when it leaves its range. lp_back_in_range: told when it comes back. lp_range_change: both. apr_spike: any pool of the filter whose APR goes above threshold, told once per pool until it falls back." },
                    "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "Wallet address (required for LP alerts; optional owner filter for other alerts)." },
                    "chain": { "type": "string", "description": "Chain name or ID: for price alerts (default base), for LP alerts to say which position is meant, and for apr_spike to look at one chain only." },
                    "token": { "type": "string", "description": "Token symbol or 0x address for price_above / price_below." },
                    "pool": { "type": "string", "description": "Pool key (e.g. base:0x...) for pool_apr_below / pool_apr_above." },
                    "tokenId": { "type": "string", "description": "LP alerts: only this position. Without it, every position of the wallet." },
                    "positionManager": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "LP alerts: the contract the tokenId belongs to, when the same tokenId exists on more than one." },
                    "warnWithinPct": { "type": "number", "minimum": 0.1, "maximum": 50, "description": "LP alerts: also warn once when the price is within this % of an end of the range, e.g. 2." },
                    "threshold": { "type": "number", "description": "Target USD price or APR %." },
                    "minTvlUsd": { "type": "number", "minimum": 10000, "description": "apr_spike: smallest pool, default 1000000." },
                    "maxRisk": { "type": "string", "enum": ["A", "B", "C", "D", "E"], "description": "apr_spike: the worst risk grade that counts, default B." },
                    "maxMessagesPerDay": { "type": "number", "minimum": 1, "maximum": 20, "description": "apr_spike: default 5. Pools that become high together share one message." },
                    "repeat": { "type": "string", "enum": ["hourly", "on_change"], "description": "Price and pool APR alerts. hourly: again every hour while it stays true. on_change: once, and again only after it went back. Default hourly, with telegramKey on_change." },
                    "telegramKey": { "type": "string", "description": "Send the messages to the Telegram chat of this key (connect_telegram)." },
                    "webhookUrl": { "type": "string", "description": "https:// address to message: Discord, Slack or your own. For Telegram use telegramKey; a bot of your own works too: https://api.telegram.org/bot<token>/sendMessage?chat_id=<id>." }
                },
                "required": ["kind"]
            },
            "annotations": write
        }),
        json!({
            "name": "list_alerts",
            "title": "List active alerts and their last messages",
            "description": "List alerts for a wallet address or one alert id, including when each last triggered and its last messages. Webhook URLs, Telegram chats and manage keys are never shown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
                    "id": { "type": "string", "description": "One alert id from create_alert." },
                    "ids": { "type": "string", "description": "Several alert ids, with commas between them." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "delete_alert",
            "title": "Delete an alert",
            "description": "Remove an alert. Needs its id and the manageKey that create_alert returned.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" }, "manageKey": { "type": "string", "description": "The secret key create_alert returned." } },
                "required": ["id", "manageKey"]
            },
            "annotations": write
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const LO: f64 = 0.000163358;
    const HI: f64 = 0.000203555;

    /// The user's own VIRTUAL/WETH position at a made-up price.
    fn at(id: &str, price: f64) -> Value {
        json!({ "pair": "VIRTUAL-WETH", "tokenId": id, "positionManager": "0xAA", "chain": "Base", "dex": "Aero", "closed": false, "staked": { "in": "gauge" }, "inRange": price >= LO && price < HI,
            "price": crate::positions::price_json(price, Some((LO, HI)), None, "WETH per VIRTUAL".into()) })
    }

    fn alert(kind: &str, price: f64) -> Alert {
        let mut a: Alert = serde_json::from_value(json!({ "id": "al_1", "kind": kind, "wallet": "0xw", "chain": "Base", "token_id": "1", "created_at": 0, "triggered_count": 0, "webhook_url": "https://example.com/x", "manage_key": "ak_1" })).unwrap();
        begin(&mut a, &[at("1", price)]);
        a
    }

    fn run(a: &mut Alert, prices: &[f64]) -> Vec<String> {
        let n = a.events.len();
        for p in prices { step(a, &[at("1", *p)], true, 1); }
        let mut t: Vec<String> = a.events[..a.events.len() - n].iter().map(|e| e.1.clone()).collect();
        t.reverse();
        t
    }

    #[test]
    fn one_message_per_change_and_none_while_nothing_changes() {
        let path = [0.00018, 0.00018, 0.00021, 0.00021, 0.00021, 0.00022, 0.00018, 0.00018, 0.00018, 0.00015, 0.00015, 0.00015];
        // Out of range when made: nothing is sent until it changes.
        let mut a = alert("lp_range_change", 0.000206);
        assert!(at_start(&a, &[at("1", 0.000206)]).starts_with("Your VIRTUAL/WETH position is already above its range: it holds only WETH and earns nothing now."));
        assert!(run(&mut a, &[0.000206; 20]).is_empty());
        let back = "Your VIRTUAL/WETH position is back in its range. It holds VIRTUAL and WETH and earns again.";
        let top = "Your VIRTUAL/WETH position rose above its range. It now holds only WETH and has stopped earning.";
        let low = "Your VIRTUAL/WETH position fell below its range. It now holds only VIRTUAL and has stopped earning.";
        assert_eq!(run(&mut a, &path), [back, top, back, low]);
        assert_eq!(run(&mut alert("lp_out_of_range", 0.000206), &path), [top, low]);
        assert_eq!(run(&mut alert("lp_back_in_range", 0.000206), &path), [back, back]);
        assert_eq!(a.outbox.len(), 4);
    }

    #[test]
    fn a_price_on_the_edge_does_not_send_a_stream() {
        let mut a = alert("lp_range_change", 0.00018);
        // Out and in at every check: no two in a row.
        let flip: Vec<f64> = (0..50).map(|i| if i % 2 == 0 { HI * 1.001 } else { HI * 0.999 }).collect();
        assert!(run(&mut a, &flip).is_empty());
        // Two checks on each side, still within the margin: told once that it left.
        let slow: Vec<f64> = (0..50).map(|i| if i % 4 < 2 { HI * 1.001 } else { HI * 0.999 }).collect();
        assert_eq!(run(&mut a, &slow).len(), 1);
    }

    #[test]
    fn a_warning_near_the_edge_comes_once() {
        let mut a = alert("lp_out_of_range", 0.00018);
        a.warn_within_pct = Some(2.0);
        let t = run(&mut a, &[HI * 0.985, HI * 0.984, HI * 0.986, HI * 0.975, HI * 0.985]);
        assert_eq!(t, ["Your VIRTUAL/WETH position is 1.5% from the top of its range. It still earns, but past that it stops."]);
        assert_eq!(run(&mut a, &[0.00018, HI * 0.985]).len(), 1);
    }

    #[test]
    fn a_closed_position_ends_the_alert_and_a_rebalanced_one_moves_it() {
        let mut a = alert("lp_out_of_range", 0.00018);
        // Not everything could be read: it may still be there.
        for _ in 0..5 { step(&mut a, &[], false, 1); }
        assert!(a.ended_at.is_none() && a.events.is_empty());
        step(&mut a, &[at("2", 0.00018)], true, 1);
        assert!(a.events.is_empty());
        step(&mut a, &[at("2", 0.00018)], true, 1);
        assert_eq!((a.events[0].1.as_str(), a.token_id.as_deref()), ("Your VIRTUAL/WETH position #1 was closed and replaced by #2. This alert now watches #2, which is in range.", Some("2")));
        for _ in 0..3 { step(&mut a, &[at("2", 0.00021)], true, 1); }
        assert!(a.events.len() == 2 && a.events[0].1.contains("rose above"));
        // Another position that was there all along is not its replacement.
        let mut a = alert("lp_out_of_range", 0.00018);
        step(&mut a, &[at("1", 0.00018), at("5", 0.00018)], true, 1);
        for _ in 0..4 { step(&mut a, &[at("5", 0.00021)], true, 9); }
        assert_eq!((a.events.len(), a.events[0].1.as_str(), a.ended_at), (1, "Your VIRTUAL/WETH position #1 is closed or has left this wallet. This alert has ended.", Some(9)));
        assert_eq!(public(&a)["status"], "ended");
    }

    #[test]
    fn staked_or_not_and_v4_go_by_the_pools_own_price() {
        let mut un = at("1", 0.00021);
        un["staked"] = Value::Null;
        assert_eq!((side_of(&un), side_of(&at("1", 0.00021)), side_of(&at("1", 0.00015))), (Some(Side::Above), Some(Side::Above), Some(Side::Below)));
        // The V4 pool stands in range while the market is far below it: the position is in range, and the gap is said.
        let mut v4 = at("1", 0.00018);
        v4["price"] = crate::positions::price_json(0.00018, Some((LO, HI)), Some(0.00015), "WETH per VIRTUAL".into());
        assert_eq!(side_of(&v4), Some(Side::In));
        assert_eq!(market_note(&v4), " The pool's own price is 20% above the market price.");
        assert!(market_note(&at("1", 0.00018)).is_empty());
        v4["inRange"] = Value::Null;
        assert!(side_of(&v4).is_none());
    }

    #[test]
    fn webhooks_must_be_public_and_old_alerts_still_load() {
        assert!(webhook("http://example.com/x").is_err() && webhook("https://10.0.0.1/x").is_err() && webhook("https://localhost/x").is_err() && webhook("https://[::1]/x").is_err() && webhook("nope").is_err());
        assert!(webhook("https://discord.com/api/webhooks/1/abc").is_ok());
        let a = alert("lp_out_of_range", 0.00018);
        assert!(a.known.len() == 1 && !public(&a).to_string().contains("example.com") && !public(&a).to_string().contains("ak_1"));
    }

    #[tokio::test]
    async fn a_failed_webhook_is_tried_again_and_nothing_arrives_twice() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let (up, got) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::<Value>::new())));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", l.local_addr().unwrap());
        let (u, g) = (up.clone(), got.clone());
        let app = axum::Router::new().route("/hook", axum::routing::post(move |axum::Json(v): axum::Json<Value>| { let (u, g) = (u.clone(), g.clone()); async move {
            if !u.load(Ordering::SeqCst) { return axum::http::StatusCode::INTERNAL_SERVER_ERROR; }
            g.lock().unwrap().push(v);
            axum::http::StatusCode::OK
        } }));
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let mut a = alert("lp_range_change", 0.00018);
        a.webhook_url = Some(url.clone());
        run(&mut a, &[0.00021, 0.00021, 0.00018, 0.00018]);
        let list = Mutex::new(vec![a]);
        // Down: both messages stay, and nothing is tried before its time.
        deliver(&list, 100).await;
        assert!(!deliver(&list, 130).await);
        deliver(&list, 160).await;
        let v = public(&list.lock().unwrap()[0]);
        assert_eq!((v["delivery"]["waiting"].as_i64(), v["delivery"]["lastError"].as_str()), (Some(2), Some("the webhook answered 500 (try 2); trying again")));
        up.store(true, Ordering::SeqCst);
        for t in [460, 461, 462, 9_000] { deliver(&list, t).await; }
        let seen: Vec<String> = got.lock().unwrap().iter().map(|v| v["deliveryId"].as_str().unwrap().to_string()).collect();
        assert_eq!(seen, ["al_1-1", "al_1-2"]);
        assert!(got.lock().unwrap()[0]["text"].as_str().unwrap().contains("rose above") && list.lock().unwrap()[0].outbox.is_empty());
        // Deleted with a message waiting: it is never sent.
        run(&mut list.lock().unwrap()[0], &[0.00021, 0.00021]);
        list.lock().unwrap().retain(|a| a.id != "al_1");
        deliver(&list, 10_000).await;
        assert_eq!(got.lock().unwrap().len(), 2);
    }

    #[test]
    fn one_caller_cannot_fill_the_list() {
        let made = (0..100).filter(|_| take_one("test-caller", i64::MAX, PER_CALLER_DAY)).count();
        assert_eq!(made, PER_CALLER_DAY as usize);
        assert!(take_one("another", i64::MAX, PER_CALLER_DAY));
    }

    /// A file written before Telegram, spikes and on_change (2026-12-27), as it stands on disk.
    #[test]
    fn a_saved_file_of_the_old_kind_loads_and_goes_on() {
        let old = r#"[{"id":"al_old1","kind":"price_above","chain":"base","token":"ETH","threshold":5000.0,"webhook_url":"https://discord.com/api/webhooks/1/abc","created_at":1766000000,"last_triggered_at":1766000300,"last_message":"ETH hit $5001.0000 (above $5000.0000)","triggered_count":3,"manage_key":"ak_1","watch":[],"known":[],"misses":0,"outbox":[{"id":"al_old1-3","event":"price_above","text":"x","at":1766000300,"position":null,"tries":1,"next":1766000400}],"events":[[1766000300,"ETH hit"]]},
            {"id":"al_old2","kind":"lp_out_of_range","wallet":"0xw","created_at":1,"triggered_count":0}]"#;
        let l: Vec<Alert> = serde_json::from_str(old).unwrap();
        assert!(l.len() == 2 && l[0].outbox.len() == 1 && !l[0].on_change && l[0].telegram.is_none() && l[0].spike.is_none());
        assert_eq!(public(&l[0])["title"], "ETH above $5,000");
        // What this version writes loads again, with everything in it.
        let mut a = l[0].clone();
        (a.telegram, a.on_change, a.reached) = (Some("tc_1".into()), true, true);
        a.spike = Some(Spike { min_tvl: 1e6, max_risk: 'B', per_day: 3, told: vec![(u64::MAX, 2)], begun: true, sent: (5, 1) });
        a.tell("x", "y".into(), Value::Null, 9);
        let b: Vec<Alert> = serde_json::from_value(serde_json::to_value([&a]).unwrap()).unwrap();
        assert_eq!((b[0].spike.as_ref().unwrap().told[0], b[0].tg_outbox.len(), b[0].outbox.len(), b[0].reached), ((u64::MAX, 2), 1, 2, true));
        let shown = public(&a).to_string();
        for private in ["tc_1", "ak_1", "discord.com", "told"] { assert!(!shown.contains(private), "{private}"); }
    }

    #[test]
    fn once_until_it_goes_back_or_hourly_as_before() {
        let mut a: Alert = serde_json::from_value(json!({ "id": "p", "kind": "price_above", "token": "ETH", "threshold": 100.0, "created_at": 0, "triggered_count": 0 })).unwrap();
        let run = |a: &mut Alert, x: f64, now: i64| { let r = reading(true, x, 100.0, 0.01, "t".into()); let t = decide(a, &r, now); if t { a.last_triggered_at = Some(now); } t };
        assert_eq!([run(&mut a, 99.0, 0), run(&mut a, 101.0, 300), run(&mut a, 101.0, 600), run(&mut a, 101.0, 3900)], [false, true, false, true]);
        (a.on_change, a.last_triggered_at) = (true, None);
        // On the edge: told once. Back by more than 1% and up again: told again.
        let path = [101.0, 99.5, 101.0, 99.5, 120.0, 98.0, 101.0];
        let told: Vec<bool> = path.iter().enumerate().map(|(i, x)| run(&mut a, *x, 10_000 + i as i64 * 4_000)).collect();
        assert_eq!(told, [true, false, false, false, false, false, true]);
        let r = reading(false, 5.0, 10.0, 0.1, String::new());
        assert!(r.reached && !r.back && reading(false, 11.5, 10.0, 0.1, String::new()).back);
        assert_eq!((newest(100.0, Some(104.0)), newest(100.0, Some(300.0)), newest(100.0, None), newest(100.0, Some(f64::NAN))), (104.0, 100.0, 100.0, 100.0));
    }

    fn pool(id: &str, apr: f64, tvl: f64) -> crate::pools::Pool {
        crate::pools::Pool { id: id.into(), pair: "USDC-USDT".into(), chain: "Base".into(), project: "uniswap-v3".into(), dex: Some("Uniswap".into()), version: Some("V3".into()), tvl_usd: Some(tvl), volume_24h_usd: Some(tvl), apy: Some(apr), ..Default::default() }
    }

    fn spike(v: Value) -> Alert {
        let a = v.as_object().unwrap();
        let t = a["threshold"].as_f64();
        let mut al: Alert = serde_json::from_value(json!({ "id": "s", "kind": "apr_spike", "threshold": t, "chain": a.get("chain"), "created_at": 0, "triggered_count": 0 })).unwrap();
        al.spike = Some(spike_of(a, t).ok().unwrap());
        al
    }

    fn look(al: &mut Alert, pools: &[crate::pools::Pool], now: i64) -> usize {
        let n = al.triggered_count;
        let (high, seen) = survey(pools, al.threshold.unwrap() * FALL_BACK, now);
        step_spike(al, &high, &seen, now);
        (al.triggered_count - n) as usize
    }

    #[test]
    fn a_spike_is_told_once_until_it_falls_back() {
        let mut a = spike(json!({ "threshold": 50, "maxRisk": "E" }));
        // Above when it was made: only noted.
        assert_eq!(look(&mut a, &[pool("0xa", 80.0, 5e6), pool("0xb", 10.0, 5e6)], 1), 0);
        for _ in 0..5 { assert_eq!(look(&mut a, &[pool("0xa", 90.0, 5e6), pool("0xb", 10.0, 5e6)], 2), 0); }
        assert_eq!(look(&mut a, &[pool("0xa", 90.0, 5e6), pool("0xb", 60.0, 5e6)], 3), 1);
        let t = a.last_message.clone().unwrap();
        assert!(t.starts_with("A pool went above your 50% APR:\n\nUSDC/USDT on Base (Uniswap V3)\n60% APR, $5,000,000 in the pool, risk ") && t.contains("https://btb.finance/pools/base/0xb") && t.contains("last day of trading"), "{t}");
        // Swinging around the number, missing for a while, or no list at all: silent.
        for x in [48.0, 60.0, 46.0, 55.0] { assert_eq!(look(&mut a, &[pool("0xa", 90.0, 5e6), pool("0xb", x, 5e6)], 4), 0); }
        assert_eq!(look(&mut a, &[pool("0xa", 90.0, 5e6)], 5) + look(&mut a, &[], 5) + look(&mut a, &[pool("0xa", 90.0, 5e6), pool("0xb", 60.0, 5e6)], 5), 0);
        assert_eq!(look(&mut a, &[pool("0xb", 30.0, 5e6)], 6) + look(&mut a, &[pool("0xb", 60.0, 5e6)], 7), 1);
    }

    #[test]
    fn a_spike_keeps_to_its_filter_and_to_numbers_we_trust() {
        let mut a = spike(json!({ "threshold": 50, "chain": "base", "minTvlUsd": 1e6, "maxRisk": "B" }));
        look(&mut a, &[pool("0x0", 1.0, 5e6)], 1);
        let day = 86_400.0;
        let mut young = pool("0x1", 90.0, 2e7);
        (young.apr_range, young.range_yield) = (Some(90.0), Some(crate::pools::RangeYield { days: Some(5.0), ..Default::default() }));
        let mut other = pool("0x2", 90.0, 2e7);
        other.chain = "Ethereum".into();
        let mut stale = pool("0x3", 90.0, 2e7);
        stale.stats_at = Some(1.0);
        let mut risky = pool("0x4", 90.0, 2e7);
        (risky.volume_24h_usd, risky.pair, risky.tvl_usd) = (Some(0.0), "AAA-BBB".into(), Some(2e6));
        let odd = pool("0x5", f64::NAN, 2e7);
        let l = [young, other, stale, risky, pool("0x6", 90.0, 5e5), odd];
        assert_eq!(look(&mut a, &l, 3 * day as i64), 0, "{:?}", a.last_message);
        let mut old = l[0].clone();
        old.range_yield.as_mut().unwrap().days = Some(20.0);
        assert_eq!(look(&mut a, &[old], 3 * day as i64), 1);
        assert!(!a.last_message.as_ref().unwrap().contains("last day of trading"));
        let mut real = pool("0x7", 300.0, 2e7);
        real.pair = "AAA-BBB".into();
        real.measured = Some(json!([{ "range": "±5%", "highPct": 5.0, "aprPct": 21.5, "netPct": -1.5, "inRangePct": 30.0, "days": 30.0 }]));
        assert_eq!(look(&mut a, &[real], 3 * day as i64 + 1), 1);
        assert!(a.last_message.as_ref().unwrap().contains("300% APR") && a.last_message.as_ref().unwrap().contains("Measured over up to 30 days: 21.5%"), "{:?}", a.last_message);
        for bad in [json!({ "threshold": 1 }), json!({}), json!({ "threshold": 50, "maxRisk": "F" }), json!({ "threshold": 50, "maxRisk": "AB" }), json!({ "threshold": 50, "minTvlUsd": 5 }), json!({ "threshold": 50, "maxMessagesPerDay": 0 }), json!({ "threshold": 50, "maxMessagesPerDay": 21 })] {
            assert!(spike_of(bad.as_object().unwrap(), bad["threshold"].as_f64()).is_err(), "{bad}");
        }
    }

    #[test]
    fn spikes_have_a_limit_a_day_and_share_a_message() {
        let mut a = spike(json!({ "threshold": 50, "maxRisk": "E", "maxMessagesPerDay": 2 }));
        let many = |n: usize| (0..n).map(|i| pool(&format!("0x{i}"), 90.0, 5e6)).collect::<Vec<_>>();
        look(&mut a, &many(1), 10);
        assert_eq!(look(&mut a, &many(20), 11), 1);
        assert!(a.last_message.as_ref().unwrap().starts_with("19 pools") && a.last_message.as_ref().unwrap().contains("And 13 smaller ones"));
        assert_eq!((look(&mut a, &many(21), 12), look(&mut a, &many(25), 13)), (1, 0));
        assert!(a.last_message.as_ref().unwrap().ends_with("This was message 2 of 2 for today."));
        // The next day the ones that waited are told.
        assert_eq!(look(&mut a, &many(25), 86_400), 1);
        assert!(a.last_message.as_ref().unwrap().starts_with("4 pools"));
        // However many there are, what it remembers has an end.
        look(&mut a, &many(3 * MAX_TOLD), 2 * 86_400);
        assert_eq!(a.spike.as_ref().unwrap().told.len(), MAX_TOLD);
        assert_eq!(look(&mut a, &many(3 * MAX_TOLD), 3 * 86_400), 0);
        let mut b = spike(json!({ "threshold": 50, "maxRisk": "E" }));
        let (high, seen) = survey(&many(MAX_TOLD), 45.0, 1);
        assert!(begin_spike(&mut b, &high, &seen).is_err());
    }

    #[test]
    fn names_from_contracts_cannot_carry_a_link() {
        let mut p = pool("0xa/../b", 90.0, 5e6);
        p.pair = "free-money.com/claim-USDC.e".into();
        assert_eq!(pool_name(&p), "free/token/USDC.e on Base (Uniswap V3)");
        assert!(survey(&[p], 10.0, 1).0[0].link.is_empty());
        assert_eq!([clean("USD\u{20ae}0"), clean("t.me"), clean("a b"), clean(""), clean("x.e.e")], ["USDT0", "token", "token", "token", "token"]);
        let mut a: Alert = serde_json::from_value(json!({ "id": "p", "kind": "price_below", "token": "visit evil.com", "threshold": 0.0000012, "created_at": 0, "triggered_count": 0 })).unwrap();
        assert_eq!(title(&a), "Your choice below $0.0000012");
        (a.token, a.threshold) = (Some("ETH".into()), Some(1234567.5));
        assert_eq!(title(&a), "ETH below $1,234,567.50");
    }

    #[test]
    fn the_list_has_room_for_everybody() {
        let one = |w: Option<&str>| -> Alert { serde_json::from_value(json!({ "id": "x", "kind": "price_above", "wallet": w, "created_at": 0, "triggered_count": 0 })).unwrap() };
        let mut l: Vec<Alert> = (0..PER_WALLET).map(|_| one(Some("0xa"))).collect();
        assert!(has_room(&l, Some("0xa"), false, false).is_err() && has_room(&l, Some("0xb"), true, false).is_ok() && has_room(&l, None, false, false).is_ok());
        l[0].ended_at = Some(1);
        assert!(has_room(&l, Some("0xa"), false, false).is_ok());
        let lp: Vec<Alert> = (0..MAX_LP).map(|_| { let mut a = one(None); a.kind = "lp_range_change".into(); a }).collect();
        assert!(has_room(&lp, None, true, false).is_err() && has_room(&lp, None, false, false).is_ok());
        assert!(has_room(&(0..MAX_ALERTS).map(|_| one(None)).collect::<Vec<_>>(), None, false, false).is_err());
    }
}
