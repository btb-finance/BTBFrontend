//! Saved Ask chats, so people can come back and read them.
//!
//! A chat belongs to its owner: the wallet they signed in with (`btb_session`, so it follows them to other devices), or
//! else a random device token kept in an HttpOnly cookie (`btb_chat`, one year). Nobody can read a chat without one of
//! the two. Chats are deleted 90 days after their last message, or when the owner deletes them. Without a database the
//! Ask page keeps chats only in the browser tab.

use super::*;
use sqlx::PgPool;

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS ask_chats (id text PRIMARY KEY, owner text NOT NULL, title text NOT NULL, created bigint NOT NULL, updated bigint NOT NULL);
CREATE INDEX IF NOT EXISTS ask_chats_owner ON ask_chats (owner, updated DESC);
CREATE TABLE IF NOT EXISTS ask_msgs (id bigserial PRIMARY KEY, chat_id text NOT NULL, role text NOT NULL, content text NOT NULL, steps jsonb, model text, created bigint NOT NULL);
CREATE INDEX IF NOT EXISTS ask_msgs_chat ON ask_msgs (chat_id, id);
ALTER TABLE ask_msgs ADD COLUMN IF NOT EXISTS extra jsonb;
CREATE TABLE IF NOT EXISTS ask_shares (id text PRIMARY KEY, chat_id text NOT NULL, owner text NOT NULL, created bigint NOT NULL, expires bigint);
CREATE INDEX IF NOT EXISTS ask_shares_chat ON ask_shares (chat_id)";

const KEEP_DAYS: i64 = 90;
const MAX_CHATS: i64 = 100;

pub async fn init(db: &Option<PgPool>) {
    if let Some(db) = db {
        for q in SCHEMA.split(";\n") {
            if let Err(e) = sqlx::query(q).execute(db).await {
                tracing::warn!(error = %e, "ask chat tables could not be created");
            }
        }
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn sha_hex(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(n: usize) -> String {
    let mut raw = vec![0u8; n];
    getrandom::fill(&mut raw).expect("random");
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

/// Who is asking: `(owner, cookie to set)`. A signed in wallet wins over the device token.
pub fn owner(h: &HeaderMap) -> (String, Option<String>) {
    if let Some(w) = crate::accounts::session_wallet(h) {
        return (format!("w:{}", w.to_lowercase()), None);
    }
    let cookie = h.get("cookie").and_then(|v| v.to_str().ok()).unwrap_or("");
    let tok = cookie.split(';').map(str::trim).find_map(|c| c.strip_prefix("btb_chat=")).filter(|t| t.len() == 32 && t.chars().all(|c| c.is_ascii_hexdigit()));
    match tok {
        Some(t) => (format!("d:{}", sha_hex(t)), None),
        None => {
            let t = random_hex(16);
            let secure = crate::base_url(h).starts_with("https://");
            let c = format!("btb_chat={t}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" });
            (format!("d:{}", sha_hex(&t)), Some(c))
        }
    }
}

pub struct ChatRow {
    pub id: String,
    pub title: String,
    pub updated: i64,
}

pub async fn list(db: &PgPool, owner: &str) -> Vec<ChatRow> {
    sqlx::query_as::<_, (String, String, i64)>("SELECT id, title, updated FROM ask_chats WHERE owner = $1 ORDER BY updated DESC LIMIT 50")
        .bind(owner).fetch_all(db).await.unwrap_or_default().into_iter().map(|(id, title, updated)| ChatRow { id, title, updated }).collect()
}

pub async fn owns(db: &PgPool, owner: &str, id: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM ask_chats WHERE id = $1 AND owner = $2").bind(id).bind(owner).fetch_one(db).await.unwrap_or(0) > 0
}

/// A chat's messages, oldest first, only for its owner.
pub async fn messages(db: &PgPool, owner: &str, id: &str) -> Option<Vec<Value>> {
    if !owns(db, owner, id).await {
        return None;
    }
    let rows = sqlx::query_as::<_, (String, String, Option<Value>, Option<Value>)>("SELECT role, content, steps, extra FROM ask_msgs WHERE chat_id = $1 ORDER BY id LIMIT 400").bind(id).fetch_all(db).await.ok()?;
    Some(rows.into_iter().map(|(role, content, steps, extra)| json!({ "role": role, "content": content, "steps": steps.unwrap_or(Value::Null), "extra": extra.unwrap_or(Value::Null) })).collect())
}

/// The last turns of a chat, for the model.
pub async fn history(db: &PgPool, id: &str, n: i64) -> Vec<Value> {
    let mut rows = sqlx::query_as::<_, (String, String)>("SELECT role, content FROM ask_msgs WHERE chat_id = $1 ORDER BY id DESC LIMIT $2").bind(id).bind(n).fetch_all(db).await.unwrap_or_default();
    rows.reverse();
    rows.into_iter().map(|(role, content)| json!({ "role": role, "content": content.chars().take(3000).collect::<String>() })).collect()
}

/// Opens a new chat for the owner, titled by its first question, and clears out old ones.
pub async fn create(db: &PgPool, owner: &str, first: &str) -> Option<String> {
    let id = random_hex(8);
    let title: String = first.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    let t = now();
    sqlx::query("INSERT INTO ask_chats (id, owner, title, created, updated) VALUES ($1, $2, $3, $4, $4)").bind(&id).bind(owner).bind(title).bind(t).execute(db).await.ok()?;
    // Past the cap the oldest go; anything not touched for KEEP_DAYS goes too.
    let _ = sqlx::query("DELETE FROM ask_msgs WHERE chat_id IN (SELECT id FROM ask_chats WHERE updated < $1 OR id IN (SELECT id FROM ask_chats WHERE owner = $2 ORDER BY updated DESC OFFSET $3))").bind(t - KEEP_DAYS * 86_400).bind(owner).bind(MAX_CHATS).execute(db).await;
    let _ = sqlx::query("DELETE FROM ask_chats WHERE updated < $1 OR id IN (SELECT id FROM ask_chats WHERE owner = $2 ORDER BY updated DESC OFFSET $3)").bind(t - KEEP_DAYS * 86_400).bind(owner).bind(MAX_CHATS).execute(db).await;
    Some(id)
}

/// Adds a message to a chat the owner owns.
pub async fn add(db: &PgPool, owner: &str, id: &str, role: &str, content: &str, steps: Option<&[String]>, model: Option<&str>, extra: Option<&Value>) -> bool {
    if !owns(db, owner, id).await {
        return false;
    }
    let t = now();
    let ok = sqlx::query("INSERT INTO ask_msgs (chat_id, role, content, steps, model, extra, created) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(id).bind(role).bind(content.chars().take(8000).collect::<String>()).bind(steps.map(|s| json!(s))).bind(model).bind(extra).bind(t).execute(db).await.is_ok();
    let _ = sqlx::query("UPDATE ask_chats SET updated = $1 WHERE id = $2").bind(t).bind(id).execute(db).await;
    ok
}

pub async fn delete(db: &PgPool, owner: &str, id: &str) -> bool {
    if !owns(db, owner, id).await {
        return false;
    }
    let _ = sqlx::query("DELETE FROM ask_shares WHERE chat_id = $1").bind(id).execute(db).await;
    let _ = sqlx::query("DELETE FROM ask_msgs WHERE chat_id = $1").bind(id).execute(db).await;
    sqlx::query("DELETE FROM ask_chats WHERE id = $1 AND owner = $2").bind(id).bind(owner).execute(db).await.is_ok()
}

pub async fn delete_all(db: &PgPool, owner: &str) {
    let _ = sqlx::query("DELETE FROM ask_shares WHERE owner = $1").bind(owner).execute(db).await;
    let _ = sqlx::query("DELETE FROM ask_msgs WHERE chat_id IN (SELECT id FROM ask_chats WHERE owner = $1)").bind(owner).execute(db).await;
    let _ = sqlx::query("DELETE FROM ask_chats WHERE owner = $1").bind(owner).execute(db).await;
}

/// The share link of a chat, when there is one: `(id, expires)`; `expires` 0 means never.
pub async fn share_get(db: &PgPool, owner: &str, chat_id: &str) -> Option<(String, i64)> {
    sqlx::query_as::<_, (String, Option<i64>)>("SELECT id, expires FROM ask_shares WHERE chat_id = $1 AND owner = $2 AND (expires IS NULL OR expires > $3) LIMIT 1")
        .bind(chat_id).bind(owner).bind(now()).fetch_optional(db).await.ok().flatten().map(|(i, e)| (i, e.unwrap_or(0)))
}

/// Turns sharing on (or changes the expiry): anyone with the link can read the chat until it expires. `days` 0 means never.
pub async fn share_set(db: &PgPool, owner: &str, chat_id: &str, days: i64) -> Option<(String, i64)> {
    if !owns(db, owner, chat_id).await {
        return None;
    }
    let expires: Option<i64> = if days > 0 { Some(now() + days.min(365) * 86_400) } else { None };
    if let Some((id, _)) = share_get(db, owner, chat_id).await {
        sqlx::query("UPDATE ask_shares SET expires = $1 WHERE id = $2").bind(expires).bind(&id).execute(db).await.ok()?;
        return Some((id, expires.unwrap_or(0)));
    }
    let id = random_hex(8);
    sqlx::query("INSERT INTO ask_shares (id, chat_id, owner, created, expires) VALUES ($1, $2, $3, $4, $5)").bind(&id).bind(chat_id).bind(owner).bind(now()).bind(expires).execute(db).await.ok()?;
    Some((id, expires.unwrap_or(0)))
}

pub async fn share_off(db: &PgPool, owner: &str, chat_id: &str) {
    let _ = sqlx::query("DELETE FROM ask_shares WHERE chat_id = $1 AND owner = $2").bind(chat_id).bind(owner).execute(db).await;
}

/// A shared chat for its public page: title and messages, without the owner. Approval cards are left out: they are only for the owner.
pub async fn shared(db: &PgPool, share_id: &str) -> Option<(String, Vec<Value>)> {
    let (chat_id,): (String,) = sqlx::query_as("SELECT chat_id FROM ask_shares WHERE id = $1 AND (expires IS NULL OR expires > $2)").bind(share_id).bind(now()).fetch_optional(db).await.ok().flatten()?;
    let (title,): (String,) = sqlx::query_as("SELECT title FROM ask_chats WHERE id = $1").bind(&chat_id).fetch_optional(db).await.ok().flatten()?;
    let rows = sqlx::query_as::<_, (String, String, Option<Value>, Option<Value>)>("SELECT role, content, steps, extra FROM ask_msgs WHERE chat_id = $1 ORDER BY id LIMIT 400").bind(&chat_id).fetch_all(db).await.ok()?;
    let msgs = rows.into_iter().map(|(role, content, steps, extra)| {
        let mut ex = extra.unwrap_or(Value::Null);
        if let Some(o) = ex.as_object_mut() {
            o.remove("cards");
        }
        json!({ "role": role, "content": content, "steps": steps.unwrap_or(Value::Null), "extra": ex })
    }).collect();
    Some((title, msgs))
}

#[cfg(test)]
mod tests {
    #[test]
    fn device_owner_is_stable_and_private() {
        let mut h = axum::http::HeaderMap::new();
        let (o1, set) = super::owner(&h);
        assert!(o1.starts_with("d:") && set.as_deref().unwrap().starts_with("btb_chat="));
        let tok = set.unwrap().split(';').next().unwrap().trim_start_matches("btb_chat=").to_string();
        h.insert("cookie", format!("btb_chat={tok}").parse().unwrap());
        let (o2, set2) = super::owner(&h);
        assert_eq!(o1, o2);
        assert!(set2.is_none());
        // The stored owner is a hash, never the cookie value.
        assert!(!o1.contains(&tok));
        h.insert("cookie", "btb_chat=not-a-token".parse().unwrap());
        assert_ne!(super::owner(&h).0, o1);
    }
}