//! IndexNow: tells search engines about new and changed pages of btb.finance and psxlens.com, once a day.
//! Each engine is asked by itself, so one that refuses (Bing until it has verified a site) never holds back the
//! others, and what it refused is sent again the next day. Only the live server sends anything.

use axum::response::{IntoResponse, Response};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

/// Public by design: each site shows its key at /{key}.txt, which proves that the list comes from the site's owner.
pub const BTB_KEY: &str = "btbfinanceindexnow2026a9f3c7e1b4";
pub const PSX_KEY: &str = "psxlensindexnow2026d5b8e2f6a1c9";

const ENGINES: [(&str, &str); 6] = [
    ("bing", "https://www.bing.com/indexnow"),
    ("yandex", "https://yandex.com/indexnow"),
    ("naver", "https://searchadvisor.naver.com/indexnow"),
    ("seznam", "https://search.seznam.cz/indexnow"),
    ("yep", "https://indexnow.yep.com/indexnow"),
    ("amazon", "https://indexnow.amazonbot.amazon/indexnow"),
];
const DAY: Duration = Duration::from_hours(24);
/// The most pages one call may name.
const MOST: usize = 10_000;

/// "bing btb.finance" -> page -> the change date the engine was told of (empty when the sitemap gives none).
type Told = BTreeMap<String, BTreeMap<String, String>>;

pub async fn key_file(key: &'static str) -> Response {
    ([("content-type", "text/plain; charset=utf-8"), ("cache-control", "public, max-age=86400")], key).into_response()
}

/// Page -> day of its last change, from a sitemap.
fn pages(xml: &str) -> BTreeMap<String, String> {
    let part = |s: &str, tag: &str| s.split_once(&format!("<{tag}>")).and_then(|(_, r)| r.split_once(&format!("</{tag}>"))).map(|(v, _)| v.replace("&amp;", "&"));
    xml.split("<url>").skip(1).filter_map(|u| Some((part(u, "loc")?, part(u, "lastmod").unwrap_or_default().chars().take(10).collect()))).collect()
}

/// The pages an engine has not been told of, or that changed since.
fn news(now: &BTreeMap<String, String>, told: Option<&BTreeMap<String, String>>) -> Vec<String> {
    now.iter().filter(|(u, d)| told.and_then(|t| t.get(*u)) != Some(d)).map(|(u, _)| u.clone()).take(MOST).collect()
}

async fn send(http: &reqwest::Client, url: &str, host: &str, key: &str, list: &[String]) -> Result<(), String> {
    let body = json!({ "host": host, "key": key, "keyLocation": format!("https://{host}/{key}.txt"), "urlList": list });
    let r = http.post(url).json(&body).timeout(Duration::from_secs(20)).send().await.map_err(|e| e.without_url().to_string())?;
    if r.status().is_success() { Ok(()) } else { Err(r.status().to_string()) }
}

async fn round(app: &crate::App, told: &mut Told) {
    let http = &app.http;
    let btb = crate::web::legal::sitemap_xml() + &crate::web::live_sitemap_xml(app).await;
    for (host, key, xml) in [("btb.finance", BTB_KEY, btb), ("psxlens.com", PSX_KEY, crate::psx::web::sitemap_xml().await)] {
        let now = pages(&xml);
        for (engine, url) in ENGINES {
            let id = format!("{engine} {host}");
            let list = news(&now, told.get(&id));
            if list.is_empty() {
                continue;
            }
            match send(http, url, host, key, &list).await {
                Ok(()) => {
                    tracing::info!("indexnow: {id} took {} pages", list.len());
                    let t = told.entry(id).or_default();
                    t.extend(list.into_iter().filter_map(|u| now.get(&u).map(|d| (u.clone(), d.clone()))));
                    t.retain(|u, _| now.contains_key(u));
                }
                Err(e) => tracing::warn!("indexnow: {id} refused {} pages: {e}", list.len()),
            }
        }
    }
}

pub fn start(app: crate::App) {
    tokio::spawn(async move {
        // The stock pages are in the list only once the market data is read.
        tokio::time::sleep(Duration::from_mins(5)).await;
        if !crate::autolp::is_live() {
            return;
        }
        let mut told: Told = crate::persist::load("indexnow").unwrap_or_default();
        loop {
            round(&app, &mut told).await;
            crate::persist::save("indexnow", &told);
            tokio::time::sleep(DAY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_and_changed_pages_are_sent() {
        let xml = "<urlset><url><loc>https://x.com/a?b=1&amp;c=2</loc><lastmod>2026-12-30T04:00:00Z</lastmod></url><url><loc>https://x.com/b</loc><priority>0.3</priority></url></urlset>";
        let now = pages(xml);
        assert_eq!(now.get("https://x.com/a?b=1&c=2").map(String::as_str), Some("2026-12-30"));
        assert_eq!(news(&now, None).len(), 2);
        assert!(news(&now, Some(&now)).is_empty());
        let mut old = now.clone();
        old.insert("https://x.com/a?b=1&c=2".into(), "2026-12-29".into());
        assert_eq!(news(&now, Some(&old)), ["https://x.com/a?b=1&c=2"]);
        old = now.clone();
        old.remove("https://x.com/b");
        assert_eq!(news(&now, Some(&old)), ["https://x.com/b"]);
    }

    #[test]
    fn the_site_list_names_only_its_own_pages() {
        let p = pages(&crate::web::legal::sitemap_xml());
        assert!(p.len() > 50 && p.keys().all(|u| u.starts_with("https://btb.finance")));
        assert!([BTB_KEY, PSX_KEY].iter().all(|k| (8..=128).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric())));
    }
}
