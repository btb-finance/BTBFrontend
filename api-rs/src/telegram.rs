//! Alert messages in Telegram, through BTB's own bot. The bot's token comes only from the setting TELEGRAM_BOT_TOKEN;
//! without it nothing here runs and Telegram is not offered. The bot only tells: it never signs, sends or moves anything.
//!
//! A person gets a link with a one time code (15 minutes), presses Start, and that chat belongs to their `telegramKey`.
//! What people press is read with getUpdates, one long request at a time: nothing on our side is open to the internet,
//! so there is no address to guess and no header to check, and it needs no setup at Telegram. It fits one server; a
//! second one with the same token would be refused by Telegram (409) and waits.
//!
//! The chat id is private: it is in no answer, no log and no backup, and goes with the person's last alert.

use crate::alerts::{note_text, Alert, Note, RETRY_SECS};
use crate::tools::{bad, opt_str, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, RwLock};
use std::time::Duration;

/// How long a link works.
const CODE_SECS: i64 = 15 * 60;
/// A connected chat without any alert is forgotten after this long.
const IDLE_SECS: i64 = 86_400;
/// Chats and open links together, about 200 bytes each: under 1 MB.
const MAX_CHANNELS: usize = 4_000;
/// New links one address can ask for in a day.
const LINKS_PER_DAY: u32 = 30;
/// Alerts one chat can have at the same time.
pub const PER_CHAT: usize = 20;
/// Telegram allows about 30 messages a second to all chats together, and one a second to the same chat.
const GAP: Duration = Duration::from_millis(50);
const PASS: Duration = Duration::from_secs(2);
/// Answers to what one chat writes to the bot, in a minute.
const REPLIES_PER_MINUTE: u32 = 10;

/// One person's way to Telegram. `chat` is empty until Start is pressed.
#[derive(Clone, Serialize, Deserialize)]
pub struct Channel {
    /// What an alert keeps; says nothing about the person.
    pub id: String,
    /// Hash of the telegramKey.
    key: String,
    chat: Option<i64>,
    since: i64,
    #[serde(skip)]
    code: Option<String>,
}

#[derive(Default)]
pub struct Desk {
    list: Vec<Channel>,
}

impl Desk {
    fn by_key(&self, key: &str) -> Option<&Channel> {
        let h = hash(key.trim());
        self.list.iter().find(|c| c.key == h)
    }

    fn chat_of(&self, id: &str) -> Option<i64> {
        self.list.iter().find(|c| c.id == id)?.chat
    }

    fn drop_old_links(&mut self, now: i64) {
        self.list.retain(|c| c.chat.is_some() || c.since + CODE_SECS >= now);
    }

    fn save(&self) {
        // Tests keep their made up chats out of the real file.
        if cfg!(test) { return; }
        crate::persist::save("telegram", &self.list.iter().filter(|c| c.chat.is_some()).collect::<Vec<_>>());
    }
}

/// Always taken after the alerts, never before them.
pub fn desk() -> &'static Mutex<Desk> {
    static D: OnceLock<Mutex<Desk>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(Desk { list: crate::persist::load("telegram").unwrap_or_default() }))
}

fn hash(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

// ---- the bot ----

/// Why a call to Telegram failed. Never the request itself: its address holds the token.
#[derive(Debug, PartialEq)]
enum Fail {
    /// Too many messages: wait this many seconds.
    Wait(i64),
    /// The person blocked the bot, or the chat is no more.
    Gone,
    /// The token is wrong.
    Token,
    /// Another copy of the server reads the same bot.
    Twice,
    Status(u16),
    Down,
}

struct Bot {
    /// Address and token together; not for logs.
    base: String,
}

impl Bot {
    /// `test` is the address of a fake Telegram, taken only by a development build and only on this machine.
    fn new(token: &str, test: Option<&str>) -> Option<Bot> {
        let t = token.trim();
        let (id, rest) = t.split_once(':')?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) || rest.len() < 20 || !rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') { return None; }
        let host = test.filter(|u| cfg!(debug_assertions) && u.starts_with("http://127.0.0.1:")).unwrap_or("https://api.telegram.org");
        Some(Bot { base: format!("{}/bot{t}", host.trim_end_matches('/')) })
    }

    async fn call(&self, method: &str, body: Value) -> Result<Value, Fail> {
        static C: LazyLock<reqwest::Client> = LazyLock::new(|| reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(65)).build().expect("telegram client"));
        let r = C.post(format!("{}/{method}", self.base)).json(&body).send().await.map_err(|_| Fail::Down)?;
        let status = r.status().as_u16();
        let v: Value = r.json().await.map_err(|_| Fail::Down)?;
        if status == 200 && v["ok"] == true { return Ok(v["result"].clone()); }
        let why = v["description"].as_str().unwrap_or("").to_lowercase();
        Err(match status {
            429 => Fail::Wait(v["parameters"]["retry_after"].as_i64().unwrap_or(5).clamp(1, 86_400)),
            403 => Fail::Gone,
            400 if ["chat not found", "deactivated", "chat_id_invalid"].iter().any(|x| why.contains(x)) => Fail::Gone,
            401 | 404 => Fail::Token,
            409 => Fail::Twice,
            s => Fail::Status(s),
        })
    }

    async fn say(&self, chat: i64, text: &str) -> Result<(), Fail> {
        // Plain text, so nothing in a token's name can become a link or a style of its own.
        let text: String = text.chars().take(4_000).collect();
        self.call("sendMessage", json!({ "chat_id": chat, "text": text, "link_preview_options": { "is_disabled": true } })).await.map(|_| ())
    }
}

/// The bot's name once Telegram has answered for it.
static NAME: RwLock<Option<String>> = RwLock::new(None);

/// Whether a person can connect Telegram now.
pub fn offered() -> bool {
    NAME.read().unwrap().is_some()
}

// ---- connecting ----

/// connect_telegram: a new link, or with `telegramKey` where that link stands. With `id` and `manageKey` that alert is
/// sent to the chat too.
pub fn connect(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let Some(bot) = NAME.read().unwrap().clone() else { return Err(bad("Telegram is not switched on at this server. Alerts work without it: read their messages with list_alerts, or give a webhookUrl.")) };
    let now = chrono::Utc::now().timestamp();
    let caller = crate::CALLER_IP.try_with(Clone::clone).unwrap_or_else(|_| "unknown".into());
    let mut alerts = crate::alerts::store().lock().unwrap();
    let mut desk = desk().lock().unwrap();
    let r = connect_on(&mut desk, &mut alerts, a, &bot, now, || crate::alerts::take_one(&format!("telegram {caller}"), now / 86_400, LINKS_PER_DAY));
    if a.contains_key("id") && r.is_ok() { crate::alerts::save(&alerts); }
    r
}

fn connect_on(desk: &mut Desk, alerts: &mut [Alert], a: &Map<String, Value>, bot: &str, now: i64, allowed: impl FnOnce() -> bool) -> Result<Value, ToolError> {
    let (key, id, manage) = (opt_str(a, "telegramKey")?, opt_str(a, "id")?, opt_str(a, "manageKey")?);
    desk.drop_old_links(now);
    let at = match &id {
        None => None,
        Some(i) => Some(alerts.iter().position(|x| &x.id == i && x.manage_key.is_some() && x.manage_key == manage).ok_or_else(|| bad("id and manageKey do not match an alert. Use the ones create_alert returned."))?),
    };
    let (ch, new) = match &key {
        Some(k) => match desk.by_key(k) {
            Some(c) => (c.clone(), None),
            None => return Ok(json!({ "connected": false, "state": "ended", "summary": "This Telegram connection has ended. Call connect_telegram without telegramKey for a new link." })),
        },
        None => {
            if desk.list.len() >= MAX_CHANNELS { return Err(bad("Too many people are connecting Telegram right now. Try again in a few minutes.")); }
            if !allowed() { return Err(bad(format!("Limit of {LINKS_PER_DAY} new Telegram links a day reached. Try again tomorrow."))); }
            let k = crate::alerts::random_hex("tk_", 24);
            let c = Channel { id: crate::alerts::random_hex("tc_", 8), key: hash(&k), chat: None, since: now, code: Some(crate::alerts::random_hex("", 24)) };
            desk.list.push(c.clone());
            (c, Some(k))
        }
    };
    if let Some(i) = at && alerts[i].telegram.as_ref() != Some(&ch.id) {
        room(desk, alerts, &ch.id)?;
        alerts[i].telegram = Some(ch.id.clone());
        alerts[i].tg_outbox.clear();
        alerts[i].tg_error = None;
    }
    let mut v = if ch.chat.is_some() {
        json!({ "connected": true, "state": "connected", "summary": "Telegram is connected. Messages go to that chat. /stop there ends them." })
    } else {
        json!({ "connected": false, "state": "waiting", "link": format!("https://t.me/{bot}?start={}", ch.code.as_deref().unwrap_or("")), "expiresInSeconds": ch.since + CODE_SECS - now,
            "summary": "Give the person the link. They open it in Telegram and press Start. It works once and ends after 15 minutes." })
    };
    if let Some(k) = new {
        v["telegramKey"] = json!(k);
        v["telegramKeyNote"] = json!("Keep this key: it is shown only once. Pass it to create_alert as telegramKey, here to see if Start was pressed, and to disconnect_telegram.");
    }
    if let Some(i) = at { v["alert"] = crate::alerts::public(&alerts[i]); }
    Ok(v)
}

/// The channel of a telegramKey, for an alert that is being made.
pub fn channel(desk: &Desk, key: &str, now: i64) -> Result<Channel, ToolError> {
    desk.by_key(key).filter(|c| c.chat.is_some() || c.since + CODE_SECS >= now).cloned().ok_or_else(|| bad("This Telegram connection has ended. Connect again with connect_telegram."))
}

impl Channel {
    pub fn connected(&self) -> bool { self.chat.is_some() }
}

/// No more than PER_CHAT alerts for one chat, whichever browser made them.
pub fn room(desk: &Desk, alerts: &[Alert], id: &str) -> Result<(), ToolError> {
    let chat = desk.chat_of(id);
    let n = alerts.iter().filter(|a| a.ended_at.is_none()).filter_map(|a| a.telegram.as_deref()).filter(|t| *t == id || chat.is_some() && desk.chat_of(t) == chat).count();
    if n >= PER_CHAT { return Err(bad(format!("This Telegram chat already has {PER_CHAT} alerts. Delete one first."))); }
    Ok(())
}

pub fn disconnect(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let key = opt_str(a, "telegramKey")?.ok_or_else(|| bad("telegramKey is required (connect_telegram returned it)"))?;
    let mut alerts = crate::alerts::store().lock().unwrap();
    let mut desk = desk().lock().unwrap();
    let Some(id) = desk.by_key(&key).map(|c| c.id.clone()) else { return Ok(json!({ "disconnected": false })) };
    drop_where(&mut desk, &mut alerts, |c| c.id == id);
    desk.save();
    crate::alerts::save(&alerts);
    Ok(json!({ "disconnected": true, "summary": "The chat is deleted from our records. The alerts stay, without Telegram." }))
}

/// Forgets chats, and takes them off the alerts that used them.
fn drop_where(desk: &mut Desk, alerts: &mut [Alert], gone: impl Fn(&Channel) -> bool) -> usize {
    let n = desk.list.len();
    desk.list.retain(|c| !gone(c));
    loosen(desk, alerts);
    n - desk.list.len()
}

fn loosen(desk: &Desk, alerts: &mut [Alert]) -> bool {
    let mut any = false;
    for a in alerts.iter_mut().filter(|a| a.telegram.as_ref().is_some_and(|t| !desk.list.iter().any(|c| &c.id == t))) {
        a.telegram = None;
        a.tg_outbox.clear();
        a.tg_error = None;
        any = true;
    }
    any
}

/// After an alert was deleted or has left the list: a chat without any other alert goes with it.
pub fn alert_gone(desk: &mut Desk, alerts: &mut [Alert], ids: &[String]) {
    let used = |c: &Channel| alerts.iter().any(|a| a.telegram.as_ref() == Some(&c.id));
    let n = desk.list.len();
    let left: Vec<Channel> = desk.list.iter().filter(|c| c.chat.is_none() || !ids.contains(&c.id) || used(c)).cloned().collect();
    desk.list = left;
    if desk.list.len() != n { desk.save(); }
}

/// With every check: links nobody used, and chats that never got an alert. Returns whether an alert changed.
pub fn sweep(desk: &mut Desk, alerts: &mut [Alert], now: i64) -> bool {
    let saved = desk.list.iter().filter(|c| c.chat.is_some()).count();
    desk.drop_old_links(now);
    desk.list.retain(|c| c.chat.is_none() || now - c.since < IDLE_SECS || alerts.iter().any(|a| a.telegram.as_ref() == Some(&c.id)));
    if desk.list.iter().filter(|c| c.chat.is_some()).count() != saved { desk.save(); }
    loosen(desk, alerts)
}

// ---- what people write to the bot ----

const HELP: &str = "I send your BTB alerts. Make one at https://btb.finance/alerts and press Connect Telegram there.\n\n/list shows the alerts of this chat.\n/stop ends all messages and deletes this chat from our records.";

/// One update from Telegram: what to answer, and in which chat. Only private chats count.
fn handle(desk: &mut Desk, alerts: &mut [Alert], u: &Value, now: i64) -> Option<(i64, String)> {
    let m = &u["my_chat_member"];
    if m["chat"]["type"] == "private" && m["new_chat_member"]["status"] == "kicked" {
        let chat = m["chat"]["id"].as_i64()?;
        drop_where(desk, alerts, |c| c.chat == Some(chat));
        return None;
    }
    let m = &u["message"];
    if m["chat"]["type"] != "private" { return None; }
    let chat = m["chat"]["id"].as_i64()?;
    let mut words = m["text"].as_str().unwrap_or("").split_whitespace();
    let command = words.next().unwrap_or("").split('@').next().unwrap_or("").to_lowercase();
    Some((chat, match (command.as_str(), words.next()) {
        ("/start", Some(code)) => {
            match desk.list.iter().position(|c| c.chat.is_none() && c.code.as_deref() == Some(code) && c.since + CODE_SECS >= now) {
                Some(i) => {
                    let c = &mut desk.list[i];
                    (c.chat, c.code, c.since) = (Some(chat), None, now);
                    let mine = lines(desk, alerts, chat);
                    format!("Connected. Your BTB alerts come here now.{}\n\n/list shows them. /stop ends all messages and deletes this chat from our records.", if mine.is_empty() { String::new() } else { format!("\n\n{}", mine.join("\n")) })
                }
                None if desk.list.iter().any(|c| c.chat == Some(chat)) => "This link was used before. This chat is connected: /list shows its alerts.".into(),
                None => "This link has ended or was used before. Press Connect Telegram again at https://btb.finance/alerts".into(),
            }
        }
        ("/stop", _) => {
            if drop_where(desk, alerts, |c| c.chat == Some(chat)) > 0 { "Done. No more messages come here, and this chat is deleted from our records. Your alerts are still at https://btb.finance/alerts".into() } else { "This chat has no alerts, and we keep nothing about it.".into() }
        }
        ("/list", _) => {
            let l = lines(desk, alerts, chat);
            if l.is_empty() { "This chat has no alerts. Make one at https://btb.finance/alerts".into() } else { format!("{}\n\n/stop ends all messages.", l.join("\n")) }
        }
        _ => HELP.into(),
    }))
}

fn lines(desk: &Desk, alerts: &[Alert], chat: i64) -> Vec<String> {
    alerts.iter().filter(|a| a.ended_at.is_none() && a.telegram.as_deref().and_then(|t| desk.chat_of(t)) == Some(chat)).enumerate().map(|(i, a)| format!("{}. {}", i + 1, crate::alerts::title(a))).collect()
}

async fn listen(bot: &Bot) {
    let (mut offset, mut wait) = (0i64, 1u64);
    let mut replies: (i64, HashMap<i64, u32>) = Default::default();
    loop {
        let began = std::time::Instant::now();
        match bot.call("getUpdates", json!({ "offset": offset, "timeout": 50, "allowed_updates": ["message", "my_chat_member"] })).await {
            Ok(v) => {
                wait = 1;
                for u in v.as_array().into_iter().flatten() {
                    offset = offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                    let now = chrono::Utc::now().timestamp();
                    if replies.0 != now / 60 { replies = (now / 60, HashMap::new()); }
                    let from = u["message"]["chat"]["id"].as_i64().unwrap_or(0);
                    let n = replies.1.entry(from).or_insert(0);
                    *n += 1;
                    // /stop always works, however much was written before it.
                    if *n > REPLIES_PER_MINUTE && !u["message"]["text"].as_str().unwrap_or("").starts_with("/stop") { continue; }
                    let answer = {
                        let mut alerts = crate::alerts::store().lock().unwrap();
                        let mut desk = desk().lock().unwrap();
                        let before = desk.list.iter().filter(|c| c.chat.is_some()).count();
                        let r = handle(&mut desk, &mut alerts, u, now);
                        if desk.list.iter().filter(|c| c.chat.is_some()).count() != before {
                            desk.save();
                            crate::alerts::save(&alerts);
                        }
                        r
                    };
                    if let Some((chat, text)) = answer { let _ = bot.say(chat, &text).await; }
                }
                if began.elapsed() < Duration::from_millis(500) { tokio::time::sleep(Duration::from_millis(500)).await; }
            }
            Err(e) => {
                wait = (wait * 2).min(60);
                let s = match e {
                    Fail::Wait(s) => s as u64,
                    Fail::Twice => { tracing::warn!("telegram: another copy of the server reads the same bot; waiting"); 30 }
                    Fail::Token => { tracing::warn!("telegram: the token is not accepted any more"); 600 }
                    _ => wait,
                };
                tokio::time::sleep(Duration::from_secs(s)).await;
            }
        }
    }
}

// ---- sending ----

/// Notes how a message went. True when Telegram asks for a pause.
#[allow(clippy::too_many_arguments)]
fn settle(alerts: &Mutex<Vec<Alert>>, desk: &Mutex<Desk>, paused: &AtomicI64, id: &str, chat: i64, n: &Note, sent: Result<(), Fail>, now: i64) -> bool {
    let mut l = alerts.lock().unwrap();
    if sent == Err(Fail::Gone) {
        let mut d = desk.lock().unwrap();
        drop_where(&mut d, &mut l, |c| c.chat == Some(chat));
        d.save();
        return false;
    }
    let stop = matches!(sent, Err(Fail::Wait(_)));
    if let Some(a) = l.iter_mut().find(|a| a.id == id) && let Some(i) = a.tg_outbox.iter().position(|x| x.id == n.id) {
        match sent {
            Ok(()) => { a.tg_outbox.remove(i); a.last_delivered_at = Some(now); a.tg_error = None; }
            // Not a failed try: Telegram asks for a pause, everyone waits a little and this chat as long as it says.
            Err(Fail::Wait(s)) => { a.tg_outbox[i].next = now + s; paused.store(now + s.min(60), Ordering::Relaxed); }
            Err(e) => {
                let why = match e { Fail::Down => "Telegram could not be reached".to_string(), Fail::Status(s) => format!("Telegram answered {s}"), _ => "Telegram did not accept the message".into() };
                let tries = n.tries + 1;
                match RETRY_SECS.get(n.tries) {
                    Some(wait) => { a.tg_outbox[i].tries = tries; a.tg_outbox[i].next = now + wait; a.tg_error = Some(format!("{why} (try {tries}); trying again")); }
                    None => { a.tg_outbox.remove(i); a.tg_error = Some(format!("{why}; one message was given up after {tries} tries")); }
                }
            }
        }
    }
    stop
}

/// Sends the oldest waiting message of each chat. One that fails stays and is tried again later, as with webhooks. A chat
/// that blocked the bot is forgotten. Returns whether anything changed.
async fn deliver(bot: &Bot, alerts: &Mutex<Vec<Alert>>, desk: &Mutex<Desk>, paused: &AtomicI64, now: i64) -> bool {
    if paused.load(Ordering::Relaxed) > now { return false; }
    let mut due: HashMap<i64, (String, Note)> = HashMap::new();
    {
        let (l, d) = (alerts.lock().unwrap(), desk.lock().unwrap());
        for a in l.iter() {
            let Some(n) = a.tg_outbox.first().filter(|n| n.next <= now) else { continue };
            let Some(chat) = a.telegram.as_deref().and_then(|t| d.chat_of(t)) else { continue };
            if due.get(&chat).is_none_or(|x| x.1.at > n.at) { due.insert(chat, (a.id.clone(), n.clone())); }
        }
    }
    let any = !due.is_empty();
    for (chat, (id, n)) in due {
        // Deleted or stopped while it waited its turn: nothing more is sent.
        let there = {
            let (l, d) = (alerts.lock().unwrap(), desk.lock().unwrap());
            l.iter().any(|a| a.id == id && a.telegram.as_deref().and_then(|t| d.chat_of(t)) == Some(chat))
        };
        if !there { continue; }
        let sent = bot.say(chat, &note_text(&n, now)).await;
        let stop = settle(alerts, desk, paused, &id, chat, &n, sent, now);
        if stop { break; }
        tokio::time::sleep(GAP).await;
    }
    any
}

/// Reads the setting and starts the bot, or does nothing.
pub fn start() {
    let Some(token) = crate::keys::get("TELEGRAM_BOT_TOKEN") else { return };
    if token.trim().is_empty() { return; }
    let test = std::env::var("BTB_TELEGRAM_TEST_URL").ok();
    let Some(bot) = Bot::new(&token, test.as_deref()) else {
        tracing::warn!("telegram: TELEGRAM_BOT_TOKEN does not look like a bot token; Telegram stays off");
        return;
    };
    let bot = std::sync::Arc::new(bot);
    tokio::spawn(async move {
        loop {
            match bot.call("getMe", json!({})).await {
                Ok(me) => if let Some(n) = me["username"].as_str().filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) {
                    *NAME.write().unwrap() = Some(n.to_string());
                    break;
                },
                Err(Fail::Token) => tracing::warn!("telegram: the token is not accepted"),
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        tracing::info!("telegram: the alert bot is on");
        let sender = bot.clone();
        tokio::spawn(async move {
            let paused = AtomicI64::new(0);
            loop {
                tokio::time::sleep(PASS).await;
                if deliver(&sender, crate::alerts::store(), desk(), &paused, chrono::Utc::now().timestamp()).await { crate::alerts::save(&crate::alerts::store().lock().unwrap()); }
            }
        });
        listen(&bot).await;
    });
}

pub fn definitions(write: &Value) -> Vec<Value> {
    let key = json!({ "type": "string", "description": "The secret key connect_telegram returned." });
    vec![
        json!({
            "name": "connect_telegram",
            "title": "Get alerts in Telegram",
            "description": "Alerts in Telegram through BTB's own bot, free, with no bot of your own. Without arguments: a t.me link that works once, for 15 minutes, and a telegramKey. The person opens the link and presses Start. Pass telegramKey to create_alert, or call this again with telegramKey plus an alert's id and manageKey to send that alert there. With telegramKey alone it says whether Start was pressed. In the chat /list shows the alerts and /stop ends all messages. The bot only tells: it never signs or moves anything.",
            "inputSchema": { "type": "object", "properties": { "telegramKey": key.clone(), "id": { "type": "string", "description": "An alert to send to this chat." }, "manageKey": { "type": "string", "description": "The key create_alert returned for that alert." } } },
            "annotations": write
        }),
        json!({
            "name": "disconnect_telegram",
            "title": "Stop alerts in Telegram",
            "description": "Ends the messages to a connected Telegram chat and deletes the chat from BTB's records. The alerts stay.",
            "inputSchema": { "type": "object", "properties": { "telegramKey": key }, "required": ["telegramKey"] },
            "annotations": write
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAsecret";

    fn alert(id: &str) -> Alert {
        serde_json::from_value(json!({ "id": id, "kind": "price_above", "token": "ETH", "threshold": 5000.0, "created_at": 0, "triggered_count": 0, "manage_key": format!("ak_{id}"), "label": "ETH on Base" })).unwrap()
    }
    fn args(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }
    fn wrote(chat: i64, text: &str) -> Value { json!({ "update_id": 1, "message": { "chat": { "id": chat, "type": "private" }, "text": text } }) }

    /// A link for a new person, with the alert `id` on it: (key, code).
    fn link(d: &mut Desk, l: &mut [Alert], id: Option<&str>, now: i64) -> (String, String) {
        let a = id.map(|i| args(json!({ "id": i, "manageKey": format!("ak_{i}") }))).unwrap_or_default();
        let v = connect_on(d, l, &a, "BtbBot", now, || true).ok().unwrap();
        (v["telegramKey"].as_str().unwrap().into(), v["link"].as_str().unwrap().strip_prefix("https://t.me/BtbBot?start=").unwrap().into())
    }

    #[test]
    fn a_link_works_once_for_one_person_and_ends() {
        let (mut d, mut l) = (Desk::default(), vec![alert("a"), alert("b")]);
        let (key, code) = link(&mut d, &mut l, Some("a"), 100);
        let (key2, code2) = link(&mut d, &mut l, Some("b"), 100);
        assert!(code.len() == 48 && code != code2 && key != key2);
        let ask = |d: &mut Desk, l: &mut Vec<Alert>, k: &str, now| connect_on(d, l, &args(json!({ "telegramKey": k })), "BtbBot", now, || false).ok().unwrap();
        assert_eq!(ask(&mut d, &mut l, &key, 101)["state"], "waiting");
        // Wrong codes, nothing, and a group change nothing.
        for t in ["/start", "/start x", "/start 000000000000000000000000000000000000000000000000", "hello"] { handle(&mut d, &mut l, &wrote(7, t), 101); }
        let mut group = wrote(-5, &format!("/start {code}"));
        group["message"]["chat"]["type"] = json!("group");
        assert!(handle(&mut d, &mut l, &group, 101).is_none() && d.list.iter().all(|c| c.chat.is_none()));
        let (chat, said) = handle(&mut d, &mut l, &wrote(7, &format!("/start {code}")), 102).unwrap();
        assert!(chat == 7 && said.starts_with("Connected.") && said.contains("1. ETH on Base above $5,000") && !said.contains("2."));
        assert_eq!(ask(&mut d, &mut l, &key, 102)["state"], "connected");
        assert_eq!(ask(&mut d, &mut l, &key2, 102)["state"], "waiting");
        // A second person with the same code gets nothing.
        assert!(handle(&mut d, &mut l, &wrote(8, &format!("/start {code}")), 103).unwrap().1.contains("used before"));
        assert!(d.list.iter().all(|c| c.chat != Some(8)));
        // The other link was never used and ends; its alert lets go of it.
        assert!(handle(&mut d, &mut l, &wrote(9, &format!("/start {code2}")), 100 + CODE_SECS + 1).unwrap().1.contains("ended"));
        assert!(sweep(&mut d, &mut l, 100 + CODE_SECS + 1));
        assert_eq!((l[0].telegram.is_some(), l[1].telegram.is_some(), d.list.len()), (true, false, 1));
        assert_eq!(ask(&mut d, &mut l, &key2, 2_000)["state"], "ended");
    }

    #[test]
    fn nobody_else_can_attach_an_alert_and_links_are_limited() {
        let (mut d, mut l) = (Desk::default(), vec![alert("a")]);
        for a in [json!({ "id": "a" }), json!({ "id": "a", "manageKey": "ak_wrong" }), json!({ "id": "zz", "manageKey": "ak_a" }), json!({ "telegramKey": 5 })] {
            assert!(connect_on(&mut d, &mut l, &args(a), "B", 1, || true).is_err());
        }
        // An alert from before manage keys has none, so nothing opens it.
        l[0].manage_key = None;
        assert!(connect_on(&mut d, &mut l, &args(json!({ "id": "a" })), "B", 1, || true).is_err());
        assert!(connect_on(&mut d, &mut l, &Map::new(), "B", 1, || false).is_err());
        assert!(d.list.is_empty() && l[0].telegram.is_none());
    }

    #[test]
    fn stop_and_a_block_delete_the_chat() {
        let (mut d, mut l) = (Desk::default(), vec![alert("a"), alert("b")]);
        for id in ["a", "b"] { let (_, c) = link(&mut d, &mut l, Some(id), 1); handle(&mut d, &mut l, &wrote(7, &format!("/start {c}")), 2); }
        l[0].tell("price_above", "x".into(), Value::Null, 3);
        assert_eq!(l[0].tg_outbox.len(), 1);
        assert!(handle(&mut d, &mut l, &wrote(7, "/list"), 3).unwrap().1.contains("2. ETH"));
        assert!(handle(&mut d, &mut l, &wrote(8, "/list"), 3).unwrap().1.contains("no alerts"));
        assert!(handle(&mut d, &mut l, &wrote(7, "/stop@BtbBot"), 4).unwrap().1.starts_with("Done."));
        assert!(d.list.is_empty() && l.iter().all(|a| a.telegram.is_none() && a.tg_outbox.is_empty()) && l.len() == 2);
        let (_, c) = link(&mut d, &mut l, Some("a"), 5);
        handle(&mut d, &mut l, &wrote(7, &format!("/start {c}")), 6);
        assert!(handle(&mut d, &mut l, &json!({ "update_id": 3, "my_chat_member": { "chat": { "id": 7, "type": "private" }, "new_chat_member": { "status": "kicked" } } }), 7).is_none());
        assert!(d.list.is_empty() && l[0].telegram.is_none());
    }

    #[test]
    fn the_chat_goes_with_the_last_alert_and_is_never_shown() {
        let (mut d, mut l) = (Desk::default(), vec![alert("a"), alert("b")]);
        let (key, code) = link(&mut d, &mut l, Some("a"), 1);
        handle(&mut d, &mut l, &wrote(987654321, &format!("/start {code}")), 2);
        connect_on(&mut d, &mut l, &args(json!({ "telegramKey": key, "id": "b", "manageKey": "ak_b" })), "B", 3, || false).ok().unwrap();
        let id = l[0].telegram.clone().unwrap();
        for a in &l {
            let t = crate::alerts::public(a).to_string();
            assert!(!t.contains("987654321") && !t.contains(&id) && t.contains(r#""hasTelegram":true"#), "{t}");
        }
        assert!(!serde_json::to_string(&d.list).unwrap().contains(&key), "only the key's hash is stored");
        l.remove(0);
        alert_gone(&mut d, &mut l, &[id.clone()]);
        assert_eq!(d.list.len(), 1);
        l.remove(0);
        alert_gone(&mut d, &mut l, &[id]);
        assert!(d.list.is_empty());
        // Connected and never used: gone after a day.
        let (_, code) = link(&mut d, &mut [], None, 1);
        handle(&mut d, &mut [], &wrote(5, &format!("/start {code}")), 2);
        sweep(&mut d, &mut [], 3);
        assert_eq!(d.list.len(), 1);
        sweep(&mut d, &mut [], 2 + IDLE_SECS);
        assert!(d.list.is_empty());
    }

    #[test]
    fn one_chat_has_a_limit_whatever_the_browser() {
        let mut l: Vec<Alert> = (0..PER_CHAT + 1).map(|i| alert(&format!("a{i}"))).collect();
        let mut d = Desk::default();
        let (k1, c1) = link(&mut d, &mut l, None, 1);
        let (k2, c2) = link(&mut d, &mut l, None, 1);
        for c in [c1, c2] { handle(&mut d, &mut l, &wrote(7, &format!("/start {c}")), 2); }
        let mut put = |i: usize, k: &str| connect_on(&mut d, &mut l, &args(json!({ "telegramKey": k, "id": format!("a{i}"), "manageKey": format!("ak_a{i}") })), "B", 3, || false);
        for i in 0..PER_CHAT { assert!(put(i, if i % 2 == 0 { &k1 } else { &k2 }).is_ok()); }
        assert!(put(PER_CHAT, &k1).is_err());
    }

    #[test]
    fn only_a_real_token_and_only_this_machine_for_tests() {
        for t in ["", "abc", "12:short", "x1:AAAAAAAAAAAAAAAAAAAAAAAAsecret", "123456:AAAAAAAAAAAAAAAAAAAAAA/../secret"] { assert!(Bot::new(t, None).is_none(), "{t}"); }
        for bad in ["https://evil.example", "http://127.0.0.1.evil.example:80", "http://10.0.0.1:80"] { assert!(Bot::new(TOKEN, Some(bad)).unwrap().base.starts_with("https://api.telegram.org/bot")); }
        assert!(Bot::new(TOKEN, Some("http://127.0.0.1:9/")).unwrap().base.starts_with("http://127.0.0.1:9/bot"));
    }

    /// A Telegram on this machine that answers each message with the next of `answers`, then with 200.
    async fn fake(answers: Vec<(u16, Value)>) -> (Bot, Arc<Mutex<Vec<Value>>>) {
        let got = Arc::new(Mutex::new(Vec::<Value>::new()));
        let (g, left) = (got.clone(), Arc::new(Mutex::new(answers.into_iter())));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bot = Bot::new(TOKEN, Some(&format!("http://{}", l.local_addr().unwrap()))).unwrap();
        let app = axum::Router::new().route(&format!("/bot{TOKEN}/sendMessage"), axum::routing::post(move |axum::Json(v): axum::Json<Value>| { let (g, left) = (g.clone(), left.clone()); async move {
            let (s, a) = left.lock().unwrap().next().unwrap_or((200, json!({ "ok": true, "result": {} })));
            if s == 200 { g.lock().unwrap().push(v); }
            (axum::http::StatusCode::from_u16(s).unwrap(), axum::Json(a))
        } }));
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (bot, got)
    }

    fn ready(chats: &[i64]) -> (Mutex<Vec<Alert>>, Mutex<Desk>) {
        let mut l: Vec<Alert> = chats.iter().map(|c| alert(&format!("a{c}"))).collect();
        let mut d = Desk::default();
        for c in chats { let (_, code) = link(&mut d, &mut l, Some(&format!("a{c}")), 1); handle(&mut d, &mut l, &wrote(*c, &format!("/start {code}")), 2); }
        for (i, a) in l.iter_mut().enumerate() { a.tell("price_above", format!("message {i}"), Value::Null, 10); }
        (Mutex::new(l), Mutex::new(d))
    }

    #[tokio::test]
    async fn messages_arrive_once_and_failures_are_tried_again() {
        let (bot, got) = fake(vec![(500, json!({ "ok": false })), (429, json!({ "ok": false, "parameters": { "retry_after": 30 } }))]).await;
        let (l, d) = ready(&[7]);
        let p = AtomicI64::new(0);
        assert!(deliver(&bot, &l, &d, &p, 100).await);
        let v = crate::alerts::public(&l.lock().unwrap()[0])["delivery"]["telegram"].clone();
        assert_eq!((v["waiting"].as_i64(), v["lastError"].as_str()), (Some(1), Some("Telegram answered 500 (try 1); trying again")));
        assert!(!deliver(&bot, &l, &d, &p, 130).await);
        // Told to wait: nothing at all goes out until then, and it does not count as a try.
        deliver(&bot, &l, &d, &p, 160).await;
        assert!(!deliver(&bot, &l, &d, &p, 189).await && l.lock().unwrap()[0].tg_outbox[0].tries == 1);
        for t in [191, 192, 500] { deliver(&bot, &l, &d, &p, t).await; }
        let g = got.lock().unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!((g[0]["chat_id"].as_i64(), g[0]["text"].as_str(), g[0]["parse_mode"].is_null()), (Some(7), Some("message 0"), true));
        assert!(l.lock().unwrap()[0].tg_outbox.is_empty());
    }

    #[tokio::test]
    async fn a_chat_that_blocked_the_bot_is_dropped_and_the_others_go_on() {
        let (bot, got) = fake(vec![(403, json!({ "ok": false, "description": "Forbidden: bot was blocked by the user" }))]).await;
        let (l, d) = ready(&[7, 8, 9]);
        let p = AtomicI64::new(0);
        deliver(&bot, &l, &d, &p, 100).await;
        assert_eq!((got.lock().unwrap().len(), d.lock().unwrap().list.len()), (2, 2));
        assert_eq!(l.lock().unwrap().iter().filter(|a| a.telegram.is_none() && a.tg_outbox.is_empty()).count(), 1);
        // Stopped with a message waiting: it is never sent.
        l.lock().unwrap().iter_mut().for_each(|a| a.tell("x", "late".into(), Value::Null, 200));
        let left: Vec<i64> = d.lock().unwrap().list.iter().filter_map(|c| c.chat).collect();
        handle(&mut d.lock().unwrap(), &mut l.lock().unwrap(), &wrote(left[0], "/stop"), 201);
        deliver(&bot, &l, &d, &p, 202).await;
        assert_eq!(got.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn the_token_is_in_no_error() {
        // Nobody listens there: the plain request error would name the whole address.
        let bot = Bot::new(TOKEN, Some("http://127.0.0.1:1")).unwrap();
        let (l, d) = ready(&[7]);
        deliver(&bot, &l, &d, &AtomicI64::new(0), 100).await;
        let l = l.into_inner().unwrap();
        let all = format!("{} {}", crate::alerts::public(&l[0]), serde_json::to_string(&l).unwrap());
        assert!(all.contains("Telegram could not be reached") && !all.contains("secret") && !all.contains("123456:"));
        for s in [401u16, 404, 409] {
            let (bot, _) = fake(vec![(s, json!({ "ok": false, "description": format!("bad {TOKEN}") }))]).await;
            assert!(!format!("{:?}", bot.say(1, "x").await).contains("secret"));
        }
    }
}
