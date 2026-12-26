//! Search for agents: `/.well-known/search?q=...` answers with the parts of this site that fit a question, in Markdown,
//! so an agent does not have to crawl pages. The convention is Cloudflare's "Search for Agents"; ours runs here, over an
//! index in memory of the public pages (the sitemap), llms.txt and the API tools, built again every hour.

use axum::{
    body::Bytes,
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

/// Results in one answer, and how many of them may come from one page.
const RESULTS: usize = 10;
const PER_PAGE: usize = 3;
/// About 400 tokens: a part an agent can quote without reading the page.
const PART: usize = 1600;

struct Part {
    path: String,
    title: String,
    text: String,
    words: HashMap<String, f64>,
    len: f64,
}

#[derive(Default)]
struct Index {
    parts: Vec<Part>,
    /// How many parts hold each word.
    seen: HashMap<String, f64>,
    avg: f64,
}

static INDEX: LazyLock<RwLock<Option<Arc<Index>>>> = LazyLock::new(Default::default);

/// For /health.
pub fn mem_stats() -> serde_json::Value {
    let Some(ix) = INDEX.read().unwrap().clone() else { return crate::memreport::line(0, 0) };
    let bytes = ix.parts.iter().map(|p| 150 + p.path.len() + p.title.len() + p.text.len() + p.words.capacity() * 48).sum::<usize>() + ix.seen.capacity() * 48;
    crate::memreport::line(ix.parts.len(), bytes)
}

/// Lower case words without the ones every text has; "pools" and "pool" are the same word.
fn words(s: &str) -> Vec<String> {
    const COMMON: &[&str] = &["the", "a", "an", "and", "or", "of", "to", "in", "is", "are", "for", "on", "it", "do", "does", "how", "what", "i", "my", "can", "with", "by", "be", "this", "that", "from", "at", "as", "you", "your", "me", "we"];
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !COMMON.contains(w))
        .map(|w| if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") { w[..w.len() - 1].to_string() } else { w.to_string() })
        .collect()
}

/// A page cut at its headings, long sections cut again at line ends.
fn cut(md: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let (mut head, mut text) = (String::new(), String::new());
    let mut flush = |head: &str, text: &mut String| {
        if text.trim().len() > 40 {
            out.push((head.to_string(), text.trim().to_string()));
        }
        text.clear();
    };
    for l in md.lines() {
        if l.starts_with('#') {
            flush(&head, &mut text);
            head = l.trim_start_matches('#').trim().replace('\\', "");
        } else {
            if text.len() + l.len() > PART {
                flush(&head, &mut text);
            }
            text.extend(l.chars().take(PART));
            text.push('\n');
        }
    }
    flush(&head, &mut text);
    out
}

impl Index {
    fn add(&mut self, path: &str, title: &str, text: &str) {
        let mut w: HashMap<String, f64> = HashMap::new();
        words(text).into_iter().for_each(|x| *w.entry(x).or_default() += 1.0);
        // A word in the title says more about a part than one in its text.
        words(title).into_iter().for_each(|x| *w.entry(x).or_default() += 3.0);
        let len = w.values().sum();
        w.keys().for_each(|x| *self.seen.entry(x.clone()).or_default() += 1.0);
        self.avg += (len - self.avg) / (self.parts.len() + 1) as f64;
        self.parts.push(Part { path: path.into(), title: title.into(), text: text.into(), words: w, len });
    }

    fn page(&mut self, path: &str, md: &str) {
        let name = md.lines().find_map(|l| l.strip_prefix("# ")).unwrap_or(path).trim_end_matches(" | BTB Finance").to_string();
        for (head, text) in cut(md) {
            let title = if head.is_empty() || head.starts_with(&name) || name.starts_with(&head) { name.clone() } else { format!("{name}: {head}") };
            self.add(path, &title, &text);
        }
    }

    /// The best parts for a question (BM25), best first, and their scores.
    fn find(&self, q: &str) -> Vec<(&Part, f64)> {
        let q: HashSet<String> = words(q).into_iter().collect();
        let n = self.parts.len() as f64;
        let mut hits: Vec<(&Part, f64)> = self
            .parts
            .iter()
            .map(|p| {
                let score = q.iter().filter_map(|w| {
                    let (tf, df) = (p.words.get(w)?, self.seen.get(w)?);
                    let rare = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                    Some(rare * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * p.len / self.avg)))
                });
                (p, score.sum::<f64>())
            })
            .filter(|h| h.1 > 0.0)
            .collect();
        hits.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut from: HashMap<&str, usize> = HashMap::new();
        hits.retain(|(p, _)| {
            let c = from.entry(&p.path).or_default();
            *c += 1;
            *c <= PER_PAGE || p.path == "/openapi.json"
        });
        hits.truncate(RESULTS);
        hits
    }
}

async fn read_page(http: reqwest::Client, port: u16, p: &'static str) -> (&'static str, Option<String>) {
    let r = http.get(format!("http://127.0.0.1:{port}{p}")).header("user-agent", "Mozilla/5.0 (BTB site search)").header("accept", "text/html").timeout(Duration::from_secs(20)).send().await;
    let html = match r {
        Ok(r) if r.status().is_success() => r.text().await.ok(),
        _ => None,
    };
    (p, html.map(|h| crate::agentready::to_markdown(&h)))
}

/// Reads every public page from this server itself and builds the index, a minute after the start and then hourly.
pub fn start(port: u16) {
    tokio::spawn(async move {
        let http = reqwest::Client::new();
        tokio::time::sleep(Duration::from_secs(45)).await;
        loop {
            let mut pages: Vec<(&'static str, Option<String>)> = Vec::new();
            // Two at a time: this must not be felt by visitors.
            for two in crate::web::public_pages().collect::<Vec<_>>().chunks(2) {
                pages.extend(futures::future::join_all(two.iter().map(|p| read_page(http.clone(), port, p))).await);
            }
            let read = pages.iter().filter(|p| p.1.is_some()).count();
            let mut ix = Index::default();
            for (p, md) in &pages {
                if let Some(md) = md {
                    ix.page(if p.is_empty() { "/" } else { p }, md);
                }
            }
            ix.page("/llms.txt", include_str!("../assets/llms.txt"));
            for t in crate::tools::definitions() {
                if let (Some(n), Some(d)) = (t["name"].as_str(), t["description"].as_str()) {
                    ix.add("/openapi.json", &format!("API tool {n}"), d);
                }
            }
            tracing::info!(pages = read, of = pages.len(), parts = ix.parts.len(), "agent search index built");
            // A bad moment does not replace a good index with a thin one.
            let good = read * 2 > pages.len();
            if good || INDEX.read().unwrap().is_none() {
                *INDEX.write().unwrap() = Some(Arc::new(ix));
            }
            // The pages are in the index now; kept until the next round they were 5 MB more.
            drop(pages);
            tokio::time::sleep(Duration::from_secs(if good { 3600 } else { 120 })).await;
        }
    });
}

fn answer(ix: &Index, base: &str, q: &str) -> String {
    let hits = ix.find(q);
    let asked = q.replace(['\n', '\r'], " ");
    if hits.is_empty() {
        return format!("# Search: {asked}\n\nNothing on this site fits. The full list of what BTB Finance offers is at {base}/llms.txt\n");
    }
    let mut o = format!("# Search: {asked}\n\n{} results from {base}, best first.\n", hits.len());
    for (i, (p, s)) in hits.iter().enumerate() {
        o.push_str(&format!("\n## {}. {}\n\nSource: {base}{}\nScore: {s:.2}\n\n{}\n", i + 1, p.title, p.path, p.text));
    }
    o
}

fn reply(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, "text/markdown; charset=utf-8".parse().unwrap());
    let cache = if status == StatusCode::OK { "public, max-age=300" } else { "no-store" };
    h.insert(header::CACHE_CONTROL, cache.parse().unwrap());
    if status == StatusCode::SERVICE_UNAVAILABLE {
        h.insert(header::RETRY_AFTER, "30".parse().unwrap());
    }
    if status == StatusCode::METHOD_NOT_ALLOWED {
        h.insert(header::ALLOW, "GET, HEAD, QUERY".parse().unwrap());
    }
    r
}

/// The question of a QUERY request: plain text, or JSON with a q field.
fn asked(h: &HeaderMap, body: &[u8]) -> Option<String> {
    let json = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("application/json"));
    if json {
        return serde_json::from_slice::<serde_json::Value>(body).ok()?["q"].as_str().map(String::from);
    }
    String::from_utf8(body.to_vec()).ok()
}

/// `GET /.well-known/search?q=...`, or the HTTP QUERY method with the question in the body.
pub async fn search(method: Method, axum::extract::Query(p): axum::extract::Query<HashMap<String, String>>, h: HeaderMap, body: Bytes) -> Response {
    let q = match method.as_str() {
        "GET" | "HEAD" => p.get("q").cloned(),
        "QUERY" => asked(&h, &body),
        _ => return reply(StatusCode::METHOD_NOT_ALLOWED, "Use GET with ?q= or the QUERY method.\n".into()),
    };
    let q: String = q.unwrap_or_default().trim().chars().take(300).collect();
    if q.is_empty() {
        return reply(StatusCode::BAD_REQUEST, "Say what to search for: /.well-known/search?q=wallet+portfolio\n".into());
    }
    let Some(ix) = INDEX.read().unwrap().clone() else {
        return reply(StatusCode::SERVICE_UNAVAILABLE, "The index is being built. Try again in 30 seconds.\n".into());
    };
    reply(StatusCode::OK, answer(&ix, &crate::base_url(&h), &q))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> Index {
        let mut ix = Index::default();
        ix.page("/pricing", "# Pricing | BTB Finance\n\nThe API is free: twenty calls a minute without a key, more with a free key.\n\n## Paying per call\n\nAbove the limit an agent pays per call in USDC, with no account needed at all.\n");
        ix.page("/logos", "# Prices & Logos | BTB Finance\n\n## Prices \\& Logos\n\nEvery token picture, small and fast, for any address you have.\n");
        ix.page("/pools", "# Liquidity pools\n\nPools ranked by the fees they really earned, on every chain we read.\n");
        ix.add("/openapi.json", "API tool wallet_portfolio", "Everything a wallet holds: tokens, deposits, loans.");
        ix
    }

    #[test]
    fn finds_the_right_part_first() {
        let ix = index();
        assert_eq!(ix.find("how does paying per call work?")[0].0.title, "Pricing: Paying per call");
        assert_eq!(ix.find("best pool fees")[0].0.path, "/pools");
        assert_eq!(ix.find("wallet portfolio")[0].0.path, "/openapi.json");
        assert_eq!(ix.find("token picture")[0].0.title, "Prices & Logos");
        assert!(ix.find("zebra").is_empty() && ix.find("how is the").is_empty());
        let a = answer(&ix, "https://x.test", "pool\nfees");
        assert!(a.starts_with("# Search: pool fees\n") && a.contains("Source: https://x.test/pools\nScore: "));
    }

    #[test]
    fn long_pages_are_cut_and_one_page_does_not_fill_the_answer() {
        let mut ix = Index::default();
        ix.page("/long", &format!("# Long\n\n{}", "liquidity in a line of its own, as tables have\n".repeat(400)));
        assert!(ix.parts.len() > 5 && ix.parts.iter().all(|p| p.text.len() <= PART + 60));
        assert_eq!(ix.find("liquidity").len(), PER_PAGE);
    }

    #[test]
    fn a_query_body_is_text_or_json() {
        let mut h = HeaderMap::new();
        assert_eq!(asked(&h, b"lp fees").as_deref(), Some("lp fees"));
        h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        assert_eq!(asked(&h, br#"{"q":"lp fees"}"#).as_deref(), Some("lp fees"));
        assert_eq!(asked(&h, b"{}"), None);
    }
}
