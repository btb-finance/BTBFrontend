//! Live price, pool APR and LP range alerts, kept on disk (`btb-alerts.json.gz`) and checked every 5 minutes, with
//! optional webhook delivery (Discord, Slack, Telegram Bot API or any HTTPS address). An alert only reads and tells: it
//! never signs, sends or moves anything.

use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use serde::{Deserialize, Serialize};
use futures::StreamExt;
use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const MAX_ALERTS: usize = 500;
/// New alerts one address can make in a day, so one caller cannot fill the list for everyone.
const PER_CALLER_DAY: u32 = 25;
const COOLDOWN_SECS: i64 = 3600;
const KINDS: [&str; 7] = ["price_above", "price_below", "pool_apr_below", "pool_apr_above", "lp_out_of_range", "lp_back_in_range", "lp_range_change"];
/// Waits between tries of a message whose webhook failed, about a day in all; after the last one it is given up.
const RETRY_SECS: [i64; 7] = [60, 300, 900, 3600, 3 * 3600, 6 * 3600, 12 * 3600];
/// An ended alert stays in list_alerts this long, so its last message can be read.
const ENDED_KEPT_SECS: i64 = 7 * 86_400;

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
}

impl Alert {
    fn is_lp(&self) -> bool { self.kind.starts_with("lp_") }

    /// Keeps a message and, with a webhook, puts it in line to be sent.
    fn tell(&mut self, event: &str, text: String, position: Value, now: i64) {
        self.triggered_count += 1;
        self.last_triggered_at = Some(now);
        self.last_message = Some(text.clone());
        self.events.insert(0, (now, text.clone()));
        self.events.truncate(10);
        if self.webhook_url.is_some() {
            self.outbox.push(Note { id: format!("{}-{}", self.id, self.triggered_count), event: event.into(), text, at: now, position, tries: 0, next: now });
            let over = self.outbox.len().saturating_sub(20);
            self.outbox.drain(..over);
        }
    }
}

/// What callers see: no manage key, and only whether a webhook is set (webhook URLs are private).
fn public(a: &Alert) -> Value {
    let mut v = serde_json::to_value(a).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("manage_key");
        o.remove("webhook_url");
        for k in ["watch", "known", "misses", "outbox", "events", "ended_at", "last_delivered_at", "delivery_error"] { o.remove(k); }
        o.insert("hasWebhook".into(), json!(a.webhook_url.is_some()));
        o.insert("status".into(), json!(if a.ended_at.is_some() { "ended" } else { "active" }));
        if a.is_lp() { o.insert("positions".into(), json!(a.watch.iter().map(shown).collect::<Vec<_>>())); }
        o.insert("messages".into(), json!(a.events.iter().map(|(at, text)| json!({ "at": at, "text": text })).collect::<Vec<_>>()));
        o.insert("delivery".into(), json!({ "waiting": a.outbox.len(), "lastDeliveredAt": a.last_delivered_at, "lastError": a.delivery_error }));
    }
    v
}

fn store() -> &'static Mutex<Vec<Alert>> {
    static S: OnceLock<Mutex<Vec<Alert>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(crate::persist::load::<Vec<Alert>>("alerts").unwrap_or_default()))
}

fn save(list: &[Alert]) {
    crate::persist::save("alerts", &list.to_vec());
}

/// Counts one new alert for a caller (memory only, today's numbers); false when it had its share for the day.
fn take_one(caller: &str, day: i64) -> bool {
    static MADE: std::sync::LazyLock<Mutex<(i64, std::collections::HashMap<String, u32>)>> = std::sync::LazyLock::new(Default::default);
    let mut m = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if m.0 != day {
        *m = (day, Default::default());
    }
    let n = m.1.entry(caller.to_string()).or_insert(0);
    *n += 1;
    *n <= PER_CALLER_DAY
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

fn random_hex(prefix: &str, n: usize) -> String {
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
fn webhook(url: &str) -> Result<String, ToolError> {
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

/// How the person will hear of it, said plainly.
fn told_by(webhook: Option<&str>) -> String {
    match webhook {
        Some(u) => format!("Messages go to your webhook at {}. If it does not answer, they are tried again for about a day.", reqwest::Url::parse(u).ok().and_then(|p| p.host_str().map(String::from)).unwrap_or_default()),
        None => "No webhook was given, so nobody is messaged. The alert is still checked: read its messages with list_alerts. To be messaged, create it with webhookUrl: a Discord or Slack webhook, or your own Telegram bot as https://api.telegram.org/bot<token>/sendMessage?chat_id=<your chat id>. BTB does not send emails.".into(),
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
    if store().lock().unwrap().len() >= MAX_ALERTS {
        return Err(bad("The alert list is full right now. Try again later."));
    }
    let caller = crate::CALLER_IP.try_with(Clone::clone).unwrap_or_else(|_| "unknown".into());
    if !take_one(&caller, now / 86_400) {
        return Err(bad(&format!("Limit of {PER_CALLER_DAY} new alerts a day reached. Try again tomorrow.")));
    }

    let mut state = "Watching from the next check.".to_string();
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
    };
    if !rows.is_empty() {
        begin(&mut alert, &rows);
        if !alert.watch.is_empty() { state = at_start(&alert, &rows); }
    }

    {
        let mut list = store().lock().unwrap();
        list.push(alert.clone());
        save(&list);
    }
    Ok(json!({
        "created": true,
        "summary": format!("{state} {}", if alert.webhook_url.is_some() { "You will be told by webhook." } else { "No webhook was given, so read its messages with list_alerts." }),
        "alert": public(&alert),
        "delivery": told_by(alert.webhook_url.as_deref()),
        "manageKey": alert.manage_key,
        "manageKeyNote": "Keep this key: it is shown only once and is needed to delete the alert.",
        "note": if lp { "Checked every 5 minutes. A change counts when two checks in a row see it, so a message comes 5 to 10 minutes after the price moved, once per change. The alert only tells: it never signs or moves anything." } else { "Checked every 5 minutes. While the condition stays true it is told again at most once an hour. If webhookUrl is set, a JSON POST { text, alert, triggeredAt } is sent." }
    }))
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

/// What is posted: Slack refuses fields it does not know, the others ignore them.
fn body(url: &str, al: &Alert, n: &Note, now: i64) -> Value {
    let late = if now - n.at > 900 { format!(" (This happened at {} UTC.)", chrono::DateTime::from_timestamp(n.at, 0).map(|t| t.format("%b %-d, %H:%M").to_string()).unwrap_or_default()) } else { String::new() };
    let text = format!("{}{late}", n.text);
    if url.starts_with("https://hooks.slack.com/") { return json!({ "text": text }); }
    json!({ "text": text, "content": text, "allowed_mentions": { "parse": [] }, "event": n.event, "position": n.position, "deliveryId": n.id, "attempt": n.tries + 1, "triggeredAt": n.at, "alert": public(al) })
}

/// True when every address of the host is a public one.
async fn public_host(url: &str) -> bool {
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
    if wallet.is_none() && id.is_none() {
        return Err(bad("Pass wallet (0x...) or id to list alerts."));
    }
    let rows: Vec<Value> = store()
        .lock()
        .unwrap()
        .iter()
        .filter(|al| wallet.as_ref().is_none_or(|w| al.wallet.as_deref() == Some(w.as_str())))
        .filter(|al| id.as_ref().is_none_or(|i| &al.id == i))
        .map(public)
        .collect();
    Ok(json!({ "count": rows.len(), "alerts": rows }))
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
    list.retain(|a| a.id != id);
    let removed = list.len() < before;
    if removed {
        save(&list);
    }
    Ok(json!({ "deleted": removed, "id": id }))
}

async fn check_one(app: &crate::App, snap: Option<&crate::snapshot::Snapshot>, al: &Alert) -> Option<String> {
    let http = &app.http;
    match al.kind.as_str() {
        "pool_apr_below" | "pool_apr_above" => {
            let snap = snap?;
            let key = al.pool.as_deref()?.to_lowercase();
            let thresh = al.threshold?;
            let p = snap.pools.iter().find(|p| crate::pools::pool_key(p).to_lowercase() == key || p.id.eq_ignore_ascii_case(&key))?;
            let apr = crate::pools::headline_apr(p);
            if al.kind == "pool_apr_below" && apr < thresh {
                Some(format!("{} ({}) APR dropped to {:.1}% (below {:.1}%)", p.pair, p.chain, apr, thresh))
            } else if al.kind == "pool_apr_above" && apr > thresh {
                Some(format!("{} ({}) APR rose to {:.1}% (above {:.1}%)", p.pair, p.chain, apr, thresh))
            } else {
                None
            }
        }
        "price_above" | "price_below" => {
            let tok = al.token.as_deref()?;
            let thresh = al.threshold?;
            let chain_id = al.chain.as_deref().and_then(crate::lite::token_chain_id).unwrap_or(8453);
            let list = crate::tokens::token_list(http, chain_id).await;
            let tl = tok.to_lowercase();
            let hit = list.iter().find(|t| t.address == tl || t.symbol.to_lowercase() == tl)?;
            let price = hit.price?;
            if al.kind == "price_above" && price >= thresh {
                Some(format!("{} hit ${:.4} (above ${:.4})", hit.symbol, price, thresh))
            } else if al.kind == "price_below" && price <= thresh {
                Some(format!("{} dropped to ${:.4} (below ${:.4})", hit.symbol, price, thresh))
            } else {
                None
            }
        }
        _ => None,
    }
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
            let now_list: Vec<Alert> = store().lock().unwrap().clone();
            if now_list.is_empty() {
                continue;
            }
            let now = chrono::Utc::now().timestamp();
            let snap = app.snap.read().await.clone();
            let mut updates: Vec<(String, String)> = Vec::new();
            for al in now_list.iter().filter(|a| !a.is_lp() && a.last_triggered_at.is_none_or(|t| now - t >= COOLDOWN_SECS)) {
                if let Some(msg) = check_one(&app, snap.as_deref(), al).await { updates.push((al.id.clone(), msg)); }
            }
            if let Some(s) = snap.as_deref() { check_lp(&app, s, &now_list).await; }
            let mut list = store().lock().unwrap();
            for (id, msg) in updates {
                if let Some(al) = list.iter_mut().find(|a| a.id == id) { let kind = al.kind.clone(); al.tell(&kind, msg, Value::Null, now); }
            }
            list.retain(|a| a.ended_at.is_none_or(|t| now - t < ENDED_KEPT_SECS));
            save(&list);
        }
    });
}

pub async fn dispatch(name: &str, a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    match name {
        "create_alert" => create(a, ctx).await,
        "list_alerts" => list(a),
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
            "title": "Create a price, APR, or LP range alert",
            "description": "Subscribe to live alerts checked every 5 minutes: token price above/below a USD target, pool APR above/below a %, or an LP position leaving its range, coming back into it, or both (staked and Uniswap V4 positions too). An LP alert is told once per change, says at creation if the position is already out, follows a rebalanced position to its new tokenId and ends when it is closed. Messages go to webhookUrl (Discord, Slack, a Telegram bot or your own address) and are tried again when it fails; without one, nobody is messaged and they are read with list_alerts. Tell the person which of the two applies.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": KINDS, "description": "lp_out_of_range: told when it leaves its range. lp_back_in_range: told when it comes back. lp_range_change: both." },
                    "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "Wallet address (required for LP alerts; optional owner filter for other alerts)." },
                    "chain": { "type": "string", "description": "Chain name or ID: for price alerts (default base), and for LP alerts to say which position is meant." },
                    "token": { "type": "string", "description": "Token symbol or 0x address for price_above / price_below." },
                    "pool": { "type": "string", "description": "Pool key (e.g. base:0x...) for pool_apr_below / pool_apr_above." },
                    "tokenId": { "type": "string", "description": "LP alerts: only this position. Without it, every position of the wallet." },
                    "positionManager": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "LP alerts: the contract the tokenId belongs to, when the same tokenId exists on more than one." },
                    "warnWithinPct": { "type": "number", "minimum": 0.1, "maximum": 50, "description": "LP alerts: also warn once when the price is within this % of an end of the range, e.g. 2." },
                    "threshold": { "type": "number", "description": "Target USD price or APR %." },
                    "webhookUrl": { "type": "string", "description": "https:// address to message. Telegram: https://api.telegram.org/bot<token>/sendMessage?chat_id=<id>." }
                },
                "required": ["kind"]
            },
            "annotations": write
        }),
        json!({
            "name": "list_alerts",
            "title": "List active price and LP alerts",
            "description": "List alerts for a wallet address or one alert id, including when each last triggered and its last message. Webhook URLs and manage keys are never shown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
                    "id": { "type": "string", "description": "One alert id from create_alert." }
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
        let made = (0..100).filter(|_| take_one("test-caller", i64::MAX)).count();
        assert_eq!(made, PER_CALLER_DAY as usize);
        assert!(take_one("another", i64::MAX));
    }
}
