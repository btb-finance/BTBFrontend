//! Usage & caller analytics: every REST, MCP, and web tool call — by client, tool, API key/wallet, origin,
//! User-Agent, and hashed IP. Fast in-memory updates with background batched Postgres persistence (survives restarts).
//! Exposed via `GET /api/v1/stats` and rendered on `/status`.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPool;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Clone)]
struct Count {
    calls: u64,
    errors: u64,
    ms: u64,
}

#[derive(Clone)]
struct CallerRec {
    kind: String,       // "key" | "mcp" | "rest" | "x402"
    label: String,      // wallet/prefix, client name, or anon bucket
    user_agent: String, // truncated raw User-Agent
    origin: String,     // Origin or Referer host
    first_seen: i64,
    last_seen: i64,
    calls: u64,
    errors: u64,
    last_tool: String,
}

pub struct CallerInfo<'a> {
    pub transport: &'static str, // "rest" | "mcp" | "web"
    pub kind: &'static str,      // "key" | "x402" | "mcp" | "rest" | "web"
    pub client: &'a str,
    pub wallet: Option<&'a str>,
    pub ip: &'a str,
    pub user_agent: &'a str,
    pub origin: &'a str,
}

struct Stats {
    since: chrono::DateTime<chrono::Utc>,
    durable: bool,
    /// (client, tool) -> counts since startup.
    calls: HashMap<(String, String), Count>,
    /// MCP connections (initialize) by clientInfo.name.
    connects: HashMap<String, u64>,
    /// (day YYYY-MM-DD, client, tool, transport) -> cumulative counts (loaded from DB + live).
    daily: HashMap<(String, String, String, String), Count>,
    /// Unflushed deltas for `btb_api_daily`.
    pending_daily: HashMap<(String, String, String, String), Count>,
    /// caller_id -> CallerRec (loaded from DB + live).
    callers: HashMap<String, CallerRec>,
    /// Unflushed deltas for `btb_api_callers`: caller_id -> (delta_calls, delta_errors).
    pending_callers: HashMap<String, (u64, u64)>,
    /// AI search bot / crawler page fetches by bot name (ChatGPT-User, PerplexityBot, Claude-User, ...).
    ai_crawlers: HashMap<String, u64>,
    /// Human visits referred from AI assistants (chatgpt.com, perplexity.ai, claude.ai, gemini.google.com, ...).
    ai_referrals: HashMap<String, u64>,
    /// Unflushed deltas for `btb_ai_visibility`: (kind, name) -> (delta_hits, last_seen).
    pending_ai: HashMap<(String, String), (u64, i64)>,
}

static S: LazyLock<Mutex<Stats>> = LazyLock::new(|| {
    Mutex::new(Stats {
        since: chrono::Utc::now(),
        durable: false,
        calls: HashMap::new(),
        connects: HashMap::new(),
        daily: HashMap::new(),
        pending_daily: HashMap::new(),
        callers: HashMap::new(),
        pending_callers: HashMap::new(),
        ai_crawlers: HashMap::new(),
        ai_referrals: HashMap::new(),
        pending_ai: HashMap::new(),
    })
});

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS btb_api_daily (
    day text NOT NULL,
    client text NOT NULL,
    tool text NOT NULL,
    transport text NOT NULL,
    calls bigint NOT NULL DEFAULT 0,
    errors bigint NOT NULL DEFAULT 0,
    total_ms bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (day, client, tool, transport)
);
CREATE TABLE IF NOT EXISTS btb_api_callers (
    caller_id text PRIMARY KEY,
    kind text NOT NULL,
    label text NOT NULL,
    user_agent text NOT NULL DEFAULT '',
    origin text NOT NULL DEFAULT '',
    first_seen bigint NOT NULL,
    last_seen bigint NOT NULL,
    total_calls bigint NOT NULL DEFAULT 0,
    total_errors bigint NOT NULL DEFAULT 0,
    last_tool text NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS btb_api_callers_last ON btb_api_callers (last_seen DESC);
CREATE TABLE IF NOT EXISTS btb_ai_visibility (
    kind text NOT NULL,
    name text NOT NULL,
    hits bigint NOT NULL DEFAULT 0,
    last_seen bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (kind, name)
);
";

/// Initialize Postgres persistence, load the last 30 days of daily stats + top 500 callers, and start the 10s flusher.
pub async fn init(db: &Option<PgPool>) {
    let Some(pool) = db.clone() else { return };
    for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = sqlx::query(stmt).execute(&pool).await {
            eprintln!("stats schema error: {e}");
            return;
        }
    }
    let cutoff_day = (chrono::Utc::now() - chrono::Duration::days(30)).format("%Y-%m-%d").to_string();
    let daily_rows: Vec<(String, String, String, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT day, client, tool, transport, calls, errors, total_ms FROM btb_api_daily WHERE day >= $1",
    )
    .bind(&cutoff_day)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    let caller_rows: Vec<(String, String, String, String, String, i64, i64, i64, i64, String)> = sqlx::query_as(
        "SELECT caller_id, kind, label, user_agent, origin, first_seen, last_seen, total_calls, total_errors, last_tool FROM btb_api_callers ORDER BY total_calls DESC LIMIT 500",
    )
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    let ai_rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT kind, name, hits FROM btb_ai_visibility",
    )
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    if let Ok(mut s) = S.lock() {
        s.durable = true;
        for (kind, name, hits) in ai_rows {
            let n = hits.max(0) as u64;
            if kind == "crawler" {
                *s.ai_crawlers.entry(name).or_default() += n;
            } else if kind == "referral" {
                *s.ai_referrals.entry(name).or_default() += n;
            }
        }
        for (day, client, tool, transport, calls, errors, ms) in daily_rows {
            let e = s.daily.entry((day, client, tool, transport)).or_default();
            e.calls += calls.max(0) as u64;
            e.errors += errors.max(0) as u64;
            e.ms += ms.max(0) as u64;
        }
        for (id, kind, label, ua, origin, first_seen, last_seen, calls, errors, last_tool) in caller_rows {
            s.callers.entry(id).or_insert(CallerRec {
                kind,
                label,
                user_agent: ua,
                origin,
                first_seen,
                last_seen,
                calls: calls.max(0) as u64,
                errors: errors.max(0) as u64,
                last_tool,
            });
        }
    }

    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        loop {
            tick.tick().await;
            flush(&pool).await;
        }
    });
}

/// Immediately flush any pending stats deltas to Postgres (used during graceful shutdown).
pub async fn flush_now(db: &Option<PgPool>) {
    if let Some(pool) = db {
        flush(pool).await;
    }
}

async fn flush(pool: &PgPool) {
    let (daily_batch, caller_batch, ai_batch): (Vec<_>, Vec<_>, Vec<_>) = {
        let Ok(mut s) = S.lock() else { return };
        if s.pending_daily.is_empty() && s.pending_callers.is_empty() && s.pending_ai.is_empty() {
            return;
        }
        let d: Vec<_> = s.pending_daily.drain().collect();
        let pending_c: Vec<_> = s.pending_callers.drain().collect();
        let c: Vec<_> = pending_c
            .into_iter()
            .filter_map(|(id, (dc, de))| s.callers.get(&id).cloned().map(|rec| (id, rec, dc, de)))
            .collect();
        let a: Vec<_> = s.pending_ai.drain().collect();
        (d, c, a)
    };
    for ((day, client, tool, transport), c) in daily_batch {
        let _ = sqlx::query(
            "INSERT INTO btb_api_daily (day, client, tool, transport, calls, errors, total_ms) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (day, client, tool, transport) DO UPDATE SET \
             calls = btb_api_daily.calls + EXCLUDED.calls, \
             errors = btb_api_daily.errors + EXCLUDED.errors, \
             total_ms = btb_api_daily.total_ms + EXCLUDED.total_ms",
        )
        .bind(&day)
        .bind(&client)
        .bind(&tool)
        .bind(&transport)
        .bind(c.calls as i64)
        .bind(c.errors as i64)
        .bind(c.ms as i64)
        .execute(pool)
        .await;
    }
    for (id, rec, dc, de) in caller_batch {
        let _ = sqlx::query(
            "INSERT INTO btb_api_callers (caller_id, kind, label, user_agent, origin, first_seen, last_seen, total_calls, total_errors, last_tool) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT (caller_id) DO UPDATE SET \
             kind = EXCLUDED.kind, \
             label = EXCLUDED.label, \
             user_agent = CASE WHEN EXCLUDED.user_agent <> '' THEN EXCLUDED.user_agent ELSE btb_api_callers.user_agent END, \
             origin = CASE WHEN EXCLUDED.origin <> '' THEN EXCLUDED.origin ELSE btb_api_callers.origin END, \
             last_seen = GREATEST(btb_api_callers.last_seen, EXCLUDED.last_seen), \
             total_calls = btb_api_callers.total_calls + EXCLUDED.total_calls, \
             total_errors = btb_api_callers.total_errors + EXCLUDED.total_errors, \
             last_tool = EXCLUDED.last_tool",
        )
        .bind(&id)
        .bind(&rec.kind)
        .bind(&rec.label)
        .bind(&rec.user_agent)
        .bind(&rec.origin)
        .bind(rec.first_seen)
        .bind(rec.last_seen)
        .bind(dc as i64)
        .bind(de as i64)
        .bind(&rec.last_tool)
        .execute(pool)
        .await;
    }
    for ((kind, name), (hits, last_seen)) in ai_batch {
        let _ = sqlx::query(
            "INSERT INTO btb_ai_visibility (kind, name, hits, last_seen) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (kind, name) DO UPDATE SET \
             hits = btb_ai_visibility.hits + EXCLUDED.hits, \
             last_seen = GREATEST(btb_ai_visibility.last_seen, EXCLUDED.last_seen)",
        )
        .bind(&kind)
        .bind(&name)
        .bind(hits as i64)
        .bind(last_seen)
        .execute(pool)
        .await;
    }
}

fn hash_ip(ip: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"btb-caller-v1:");
    h.update(ip.as_bytes());
    let d = h.finalize();
    format!("{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}", d[0], d[1], d[2], d[3], d[4], d[5])
}

fn clean_text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Which assistant or kind of client a request comes from, by its User-Agent.
pub fn client_of(user_agent: &str) -> &'static str {
    let ua = user_agent.to_lowercase();
    if ua.contains("claude") || ua.contains("anthropic") {
        "Claude"
    } else if ua.contains("openai") || ua.contains("chatgpt") {
        "ChatGPT"
    } else if ua.contains("cursor") || ua.contains("grok build") || ua.contains("grokbuild") {
        "Cursor"
    } else if ua.contains("vscode") || ua.contains("visual studio code") || ua.contains("copilot") {
        "VS Code"
    } else if ua.contains("gemini") || ua.contains("google") {
        "Gemini"
    } else if ua.contains("perplexity") {
        "Perplexity"
    } else if ua.contains("curl") || ua.contains("python") || ua.contains("node") || ua.contains("axios") || ua.contains("go-http") || ua.contains("reqwest") || ua.contains("httpie") {
        "Scripts"
    } else if ua.is_empty() {
        "Unknown"
    } else {
        "Other"
    }
}

/// Simple call recorder (for internal web UI calls).
pub fn record(client: &str, tool: &str, ok: bool, started: Instant) {
    record_caller(
        CallerInfo {
            transport: "web",
            kind: "web",
            client,
            wallet: None,
            ip: "",
            user_agent: "",
            origin: "",
        },
        tool,
        ok,
        started,
    );
}

/// Full call recorder for REST & MCP callers: tracks client, tool, daily rollups, and unique caller identity.
pub fn record_caller(info: CallerInfo<'_>, tool: &str, ok: bool, started: Instant) {
    let ms = started.elapsed().as_millis() as u64;
    let now = chrono::Utc::now();
    let day = now.format("%Y-%m-%d").to_string();
    let ts = now.timestamp();
    let tool_clean: String = tool.chars().take(64).collect();

    let Ok(mut s) = S.lock() else { return };
    if s.calls.len() <= 5_000 || s.calls.contains_key(&(info.client.to_string(), tool_clean.clone())) {
        let c = s.calls.entry((info.client.to_string(), tool_clean.clone())).or_default();
        c.calls += 1;
        c.ms += ms;
        if !ok {
            c.errors += 1;
        }
    }

    // Daily rollup
    let dk = (day, info.client.to_string(), tool_clean.clone(), info.transport.to_string());
    let bump = |map: &mut HashMap<(String, String, String, String), Count>| {
        if map.len() <= 20_000 || map.contains_key(&dk) {
            let e = map.entry(dk.clone()).or_default();
            e.calls += 1;
            e.ms += ms;
            if !ok {
                e.errors += 1;
            }
        }
    };
    bump(&mut s.daily);
    bump(&mut s.pending_daily);

    // Track external callers (REST / MCP / keyed / x402), skip internal "Web app" page renders.
    if info.transport == "web" {
        return;
    }
    let (caller_id, label) = if let Some(w) = info.wallet {
        let short = if w.len() > 10 { format!("{}…{}", &w[..6], &w[w.len() - 4..]) } else { w.to_string() };
        (format!("key:{}", w.to_lowercase()), format!("Key {short}"))
    } else {
        let h = hash_ip(info.ip);
        let id = format!("{}:{}:{}", info.transport, info.client.to_lowercase(), h);
        let lbl = format!("{} #{}", info.client, &h[..6]);
        (id, lbl)
    };
    let ua = clean_text(info.user_agent, 120);
    let origin = clean_text(info.origin, 120);
    if s.callers.len() <= 2_000 || s.callers.contains_key(&caller_id) {
        let rec = s.callers.entry(caller_id.clone()).or_insert_with(|| CallerRec {
            kind: info.kind.to_string(),
            label: label.clone(),
            user_agent: ua.clone(),
            origin: origin.clone(),
            first_seen: ts,
            last_seen: ts,
            calls: 0,
            errors: 0,
            last_tool: tool_clean.clone(),
        });
        rec.last_seen = ts;
        rec.calls += 1;
        if !ok {
            rec.errors += 1;
        }
        rec.last_tool = tool_clean;
        if !ua.is_empty() {
            rec.user_agent = ua;
        }
        if !origin.is_empty() {
            rec.origin = origin;
        }
        let pd = s.pending_callers.entry(caller_id).or_insert((0, 0));
        pd.0 += 1;
        if !ok {
            pd.1 += 1;
        }
    }
}

/// Record an AI crawler hit (e.g. ChatGPT-User, PerplexityBot) or an AI assistant referral (chatgpt.com, claude.ai).
pub fn record_ai_crawler(bot: &str) {
    let ts = chrono::Utc::now().timestamp();
    if let Ok(mut s) = S.lock() {
        if s.ai_crawlers.len() < 128 || s.ai_crawlers.contains_key(bot) {
            *s.ai_crawlers.entry(bot.to_string()).or_default() += 1;
            let e = s.pending_ai.entry(("crawler".to_string(), bot.to_string())).or_insert((0, ts));
            e.0 += 1;
            e.1 = ts;
        }
    }
}

pub fn record_ai_referral(source: &str) {
    let ts = chrono::Utc::now().timestamp();
    if let Ok(mut s) = S.lock() {
        if s.ai_referrals.len() < 64 || s.ai_referrals.contains_key(source) {
            *s.ai_referrals.entry(source.to_string()).or_default() += 1;
            let e = s.pending_ai.entry(("referral".to_string(), source.to_string())).or_insert((0, ts));
            e.0 += 1;
            e.1 = ts;
        }
    }
}

/// An MCP client connected (initialize), with the name it reports, e.g. "claude-ai" or "cursor-vscode".
pub fn connected(name: &str) {
    let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    if let Ok(mut s) = S.lock() {
        if s.connects.len() < 1_000 || s.connects.contains_key(&name) {
            *s.connects.entry(if name.is_empty() { "unnamed".into() } else { name }).or_default() += 1;
        }
    }
}

pub fn report() -> Value {
    let s = S.lock().unwrap();
    let mut by_client: HashMap<&str, Count> = HashMap::new();
    let mut by_tool: HashMap<&str, Count> = HashMap::new();
    let mut total = Count::default();
    for ((client, tool), c) in &s.calls {
        for e in [by_client.entry(client.as_str()).or_default(), by_tool.entry(tool.as_str()).or_default()] {
            e.calls += c.calls;
            e.errors += c.errors;
            e.ms += c.ms;
        }
        total.calls += c.calls;
        total.errors += c.errors;
        total.ms += c.ms;
    }
    let row = |name: &str, c: &Count| json!({ "name": name, "calls": c.calls, "errors": c.errors, "avgMs": if c.calls > 0 { c.ms / c.calls } else { 0 } });
    let sorted = |m: &HashMap<&str, Count>| {
        let mut v: Vec<(&&str, &Count)> = m.iter().collect();
        v.sort_by(|a, b| b.1.calls.cmp(&a.1.calls));
        v.into_iter().map(|(k, c)| row(k, c)).collect::<Vec<_>>()
    };
    let mut connects: Vec<(&String, &u64)> = s.connects.iter().collect();
    connects.sort_by(|a, b| b.1.cmp(a.1));

    // Daily rollup (last 14 days, newest first)
    let mut by_day: HashMap<&str, Count> = HashMap::new();
    for ((day, _, _, _), c) in &s.daily {
        let e = by_day.entry(day.as_str()).or_default();
        e.calls += c.calls;
        e.errors += c.errors;
        e.ms += c.ms;
    }
    let mut days: Vec<(&&str, &Count)> = by_day.iter().collect();
    days.sort_by(|a, b| b.0.cmp(a.0));
    let daily: Vec<Value> = days
        .into_iter()
        .take(14)
        .map(|(day, c)| json!({ "day": day, "calls": c.calls, "errors": c.errors, "avgMs": if c.calls > 0 { c.ms / c.calls } else { 0 } }))
        .collect();

    // Unique callers (top 40 by total calls)
    let cutoff_24h = chrono::Utc::now().timestamp() - 86_400;
    let unique_24h = s.callers.values().filter(|c| c.last_seen >= cutoff_24h).count();
    let unique_keyed = s.callers.values().filter(|c| c.kind == "key").count();
    let mut callers: Vec<(&String, &CallerRec)> = s.callers.iter().collect();
    callers.sort_by(|a, b| b.1.calls.cmp(&a.1.calls));
    let top_callers: Vec<Value> = callers
        .into_iter()
        .take(40)
        .map(|(id, c)| {
            json!({
                "id": id,
                "kind": c.kind,
                "label": c.label,
                "origin": c.origin,
                "userAgent": c.user_agent,
                "calls": c.calls,
                "errors": c.errors,
                "lastTool": c.last_tool,
                "firstSeen": chrono::DateTime::from_timestamp(c.first_seen, 0).map(|d| d.to_rfc3339()),
                "lastSeen": chrono::DateTime::from_timestamp(c.last_seen, 0).map(|d| d.to_rfc3339()),
            })
        })
        .collect();

    let mut crawlers: Vec<(&String, &u64)> = s.ai_crawlers.iter().collect();
    crawlers.sort_by(|a, b| b.1.cmp(a.1));
    let mut referrals: Vec<(&String, &u64)> = s.ai_referrals.iter().collect();
    referrals.sort_by(|a, b| b.1.cmp(a.1));

    json!({
        "since": s.since.to_rfc3339(),
        "durable": s.durable,
        "total": { "calls": total.calls, "errors": total.errors, "avgMs": if total.calls > 0 { total.ms / total.calls } else { 0 } },
        "uniqueCallers": { "allTime": s.callers.len(), "last24h": unique_24h, "keyed": unique_keyed },
        "aiVisibility": {
            "crawlers": crawlers.into_iter().map(|(k, v)| json!({ "bot": k, "hits": v })).collect::<Vec<_>>(),
            "referrals": referrals.into_iter().map(|(k, v)| json!({ "source": k, "visits": v })).collect::<Vec<_>>(),
        },
        "clients": sorted(&by_client),
        "tools": sorted(&by_tool),
        "connects": connects.into_iter().map(|(k, v)| json!({ "client": k, "count": v })).collect::<Vec<_>>(),
        "daily": daily,
        "topCallers": top_callers,
    })
}

/// Whether an MCP JSON-RPC answer is not an error.
pub fn ok_of(v: &Option<Value>) -> bool {
    let Some(v) = v else { return true };
    v.get("error").is_none() && v["result"]["isError"].as_bool() != Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_clients_by_user_agent() {
        assert_eq!(client_of("Claude-User/1.0"), "Claude");
        assert_eq!(client_of("OpenAI-MCP/2026"), "ChatGPT");
        assert_eq!(client_of("Cursor/0.45"), "Cursor");
        assert_eq!(client_of("curl/8.7.1"), "Scripts");
        assert_eq!(client_of(""), "Unknown");
    }

    #[test]
    fn hashes_ip_consistently() {
        assert_eq!(hash_ip("1.2.3.4"), hash_ip("1.2.3.4"));
        assert_ne!(hash_ip("1.2.3.4"), hash_ip("5.6.7.8"));
        assert_eq!(hash_ip("1.2.3.4").len(), 12);
    }
}
