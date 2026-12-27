//! `/keys`: every API key on BTB for the owner of BTB: whose it is, when it was made, when it last called and how often.
//! Only for a signed-in wallet listed in ADMIN_WALLETS. The key itself is never known here, only its first letters.

use super::*;

fn day(v: &Value) -> String {
    v.as_i64().and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%b %-d, %Y").to_string()).unwrap_or_default()
}

fn last(v: &Value, now: i64) -> String {
    let Some(t) = v.as_i64() else { return "Not used yet".into() };
    match now - t {
        s if s < 120 => "Just now".into(),
        s if s < 5_400 => format!("{} min ago", s / 60),
        s if s < 172_800 => format!("{} hours ago", (s + 1_800) / 3_600),
        s => format!("{} days ago", s / 86_400),
    }
}

fn owner(w: &str) -> String {
    if w.starts_with("0x") && w.len() == 42 { format!("{}...{}", &w[..6], &w[38..]) } else { w.to_string() }
}

fn render(keys: &[Value], now: i64) -> String {
    let active = keys.iter().filter(|k| k["revoked"].is_null()).count();
    let used = keys.iter().filter(|k| k["lastUsed"].is_i64()).count();
    let mut b = format!(
        r#"{}<h1 class="sr">API keys</h1><div class="ptiles" style="grid-template-columns:repeat(3,minmax(0,1fr))"><div class="ptile"><div class="k">Keys</div><div class="v">{}</div></div><div class="ptile"><div class="k">Working</div><div class="v">{active}</div></div><div class="ptile"><div class="k">Used</div><div class="v">{used}</div></div></div>"#,
        pairs_page::STYLE,
        keys.len()
    );
    if keys.is_empty() {
        b.push_str(r#"<p class="sub">No keys yet. People make one on <a href="/account">their account page</a>.</p>"#);
        return b;
    }
    b.push_str(r#"<div class="pwrap"><table class="ptable"><thead><tr><th>Key</th><th class="opt">Made</th><th>Last used</th><th>Calls</th><th class="opt">Account, 30 days</th><th class="opt">Balance</th></tr></thead><tbody>"#);
    for k in keys {
        let who = s(k, "owner");
        let off = if k["revoked"].is_null() { "" } else { ", removed" };
        b.push_str(&format!(
            r#"<tr><td>{}<div style="color:var(--mute);font-size:var(--t-foot)"><span title="{}">{}</span>, {}...{off}</div></td><td class="opt">{}</td><td>{}</td><td>{}</td><td class="opt">{} calls</td><td class="opt">${:.2}</td></tr>"#,
            esc(s(k, "name")), esc(who), esc(&owner(who)), esc(s(k, "prefix")), day(&k["created"]), last(&k["lastUsed"], now), k["calls"], k["accountCalls30d"], k["balanceUsd"].as_f64().unwrap_or(0.0)
        ));
    }
    b.push_str(r#"</tbody></table></div><p class="sub" style="margin-top:12px">Calls of each key count from the day this page went live.<span class="opt"> The account column also has earlier calls that worked.</span></p><style>@media (max-width:760px){.sub .opt{display:none}}</style>"#);
    b
}

pub async fn page(State(app): State<App>, h: HeaderMap) -> Response {
    let mut pg = Page::new("All API keys", "account", None);
    pg.canonical = Some("/keys");
    pg.noindex = true;
    if crate::accounts::session_wallet(&h).filter(|w| crate::rewards::is_admin(w)).is_none() {
        return ok(pg.render(r#"<h1>API keys</h1><p class="sub">Admins only. <a href="/account">Sign in</a> with an admin wallet.</p>"#), "no-store");
    }
    let body = match crate::accounts::all_keys(&app.index.db).await {
        Ok(k) => render(&k, chrono::Utc::now().timestamp()),
        Err(e) => {
            tracing::warn!(error = %e, "keys page");
            r#"<h1>API keys</h1><p class="sub">The keys could not be read just now. Reload the page.</p>"#.into()
        }
    };
    ok(pg.render(&body), "no-store")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_each_key_and_says_when_one_was_never_used() {
        let k = [
            json!({ "name": "bot <1>", "prefix": "btb_12345678", "owner": "0x1111111111111111111111111111111111112222", "created": 1_798_000_000, "revoked": null, "calls": 12, "lastUsed": 1_798_350_000, "accountCalls30d": 9, "balanceUsd": 1.5 }),
            json!({ "name": "old", "prefix": "btb_87654321", "owner": "someone", "created": 1_797_000_000, "revoked": 1_797_100_000, "calls": 0, "lastUsed": null, "accountCalls30d": 0, "balanceUsd": 0.0 }),
        ];
        let h = render(&k, 1_798_353_600);
        for want in ["bot &lt;1&gt;", "0x1111...2222", "60 min ago", "Not used yet", ", removed", "$1.50", "9 calls"] {
            assert!(h.contains(want), "missing {want}");
        }
        assert!(render(&[], 0).contains("No keys yet"));
    }
}
