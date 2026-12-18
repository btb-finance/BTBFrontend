//! The portfolio page (a small client app over `/api/me/app/{fn}`) and the OAuth consent screen.

use super::*;
use axum::extract::Query;

const FEATURES: [(&str, &str, &str); 4] = [
    ("Holdings and P&L", "What you own, what it cost, what it is worth and the gain or loss, per company and in total.", "var(--color-accent)"),
    ("Dividend income", "Cash received, per company and in total, next to what the holding cost you.", "var(--color-up)"),
    ("Allocation", "How the book splits across companies and sectors, largest first.", "#f6c34a"),
    ("Against the market", "Your return set beside the KSE-100 over the same dates.", "#c88bf0"),
];

/// `/portfolio`: server-rendered frame; `app.js` fills it from the account API.
pub async fn page() -> Response {
    let mut feats = String::new();
    for (t, b, c) in FEATURES {
        feats.push_str(&format!(r#"<div class="flex flex-col gap-2 rounded-hero bg-panel2 p-5"><span class="h-[12px] w-[12px] rounded-[4px]" style="background:{c}"></span><div class="mt-1 text-[15px] font-semibold tracking-[-0.015em] text-ink">{t}</div><p class="text-[13px] leading-snug text-muted">{b}</p></div>"#));
    }
    let body = format!(
        r#"<div class="enter mx-auto flex max-w-[1280px] flex-col gap-3 px-4 py-3 sm:gap-5 sm:px-6 sm:py-6"><h1 class="sr-only">Portfolio</h1><div id="psx-portfolio" data-state="loading"><section class="flex flex-col gap-5 rounded-hero bg-panel p-6 sm:p-8" aria-busy="true"><p class="text-[13px] text-muted">Opening your portfolio&hellip;</p></section></div><template id="psx-pf-signedout"><section id="pf-error" hidden role="alert" class="rounded-hero bg-down/10 p-5 text-[14px] text-ink"></section><section class="grid gap-8 rounded-hero bg-panel p-6 sm:p-10 lg:grid-cols-[minmax(0,1.05fr)_minmax(0,1fr)] lg:gap-12"><div class="flex min-w-0 flex-col items-start"><span class="tnum inline-flex items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:var(--color-accent);background:color-mix(in srgb, var(--color-accent) 14%, transparent)">Free &middot; No broker link</span><h2 class="mt-4 text-[27px] font-semibold leading-[1.08] tracking-[-0.035em] text-ink sm:text-[36px]">Sign in to keep a portfolio</h2><p class="mt-4 max-w-[54ch] text-[14px] leading-relaxed text-muted sm:text-[15px]">Record your trades once and see what you hold against the latest prices. Because the portfolio belongs to your Google account, it is the same on your phone and laptop, and it survives clearing site data.</p><div class="mt-7"><a href="/api/auth/google?next=%2Fportfolio" class="inline-flex items-center justify-center rounded-full bg-ink px-6 py-3 text-[14px] font-semibold text-bg hover:opacity-90">Sign in with Google</a></div><ul class="mt-6 flex flex-col gap-2 text-[13px] text-muted"><li>&#10003; We only read your name and email address from Google.</li><li>&#10003; Nothing is traded: there is no brokerage behind this.</li><li>&#10003; Only you can see your ledger.</li></ul></div><div class="grid min-w-0 content-start gap-3 sm:grid-cols-2">{feats}</div></section><section class="grid gap-3 sm:grid-cols-3"><div class="flex gap-4 rounded-hero bg-panel p-5"><span class="tnum grid h-[32px] w-[32px] shrink-0 place-items-center rounded-full bg-ink text-[13px] font-semibold text-bg">1</span><div class="min-w-0"><div class="text-[14px] font-semibold text-ink">Sign in with Google</div><p class="mt-1 text-[13px] leading-snug text-muted">One click. The ledger is tied to your Google account, not this browser.</p></div></div><div class="flex gap-4 rounded-hero bg-panel p-5"><span class="tnum grid h-[32px] w-[32px] shrink-0 place-items-center rounded-full bg-ink text-[13px] font-semibold text-bg">2</span><div class="min-w-0"><div class="text-[14px] font-semibold text-ink">Record what you did</div><p class="mt-1 text-[13px] leading-snug text-muted">Buys, sells, dividends, bonus issues and splits, each with its trade date.</p></div></div><div class="flex gap-4 rounded-hero bg-panel p-5"><span class="tnum grid h-[32px] w-[32px] shrink-0 place-items-center rounded-full bg-ink text-[13px] font-semibold text-bg">3</span><div class="min-w-0"><div class="text-[14px] font-semibold text-ink">Read your book</div><p class="mt-1 text-[13px] leading-snug text-muted">Holdings, P&amp;L, income and allocation are worked out from those entries.</p></div></div></section></template>{cav}</div>"#,
        cav = r#"<p class="flex items-start gap-2.5 rounded-2xl bg-warn/[0.07] px-4 py-3 text-[12.5px] leading-relaxed text-ink2"><span class="mt-[6px] h-[7px] w-[7px] shrink-0 rounded-full bg-warn"></span><span>PSX Lens is a tracker, not a broker. Prices are the latest the site holds and can trail the exchange; figures are for your own records, not tax or investment advice. Want the numbers in code instead? <a href="/api-access" class="font-medium text-ink underline underline-offset-2">See API access</a>.</span></p>"#
    );
    let mut p = Page::new(
        "Portfolio Tracker — PSX Holdings, P&L and Dividend Income | PSX Lens",
        "Track your Pakistan Stock Exchange holdings: cost basis, live P&L, dividend income, allocation and performance against the market. Free.",
        "/portfolio",
        "/portfolio",
        body,
    );
    p.noindex = true;
    p.ttl = 60;
    serve(p).await
}

fn problem(text: &str) -> String {
    format!(
        r#"<div class="enter mx-auto flex max-w-[520px] flex-col gap-4 px-3 py-6 sm:py-12"><h1 class="display text-[24px] text-ink sm:text-[30px]">Can't connect</h1><p class="text-[14px] leading-relaxed text-muted">{}</p><p class="text-[12.5px] text-muted2">Start again from your AI app. If it keeps happening, email hello@btb.finance.</p></div>"#,
        esc(text)
    )
}

/// `/oauth/authorize`: the one-click "allow this app" screen.
pub async fn authorize(headers: HeaderMap, Query(sp): Query<HashMap<String, String>>) -> Response {
    let g = |k: &str| sp.get(k).cloned().unwrap_or_default();
    let (client_id, redirect_uri) = (g("client_id"), g("redirect_uri"));
    let mk = |body: String| {
        let mut p = Page::new(&titled("Connect an app"), "Allow an app to use your PSX Lens account.", "/oauth/authorize", "/portfolio", body);
        p.noindex = true;
        p.ttl = 1;
        p
    };
    if sp.get("response_type").map(|r| r != "code").unwrap_or(false) {
        return serve(mk(problem("This app asked for a sign-in type PSX Lens does not support."))).await;
    }
    if client_id.is_empty() || redirect_uri.is_empty() || g("code_challenge").is_empty() {
        return serve(mk(problem("The link from your AI app is missing details (client, return address or security code)."))).await;
    }
    let cp = format!("/v1/oauth/client?client_id={}", enc(&client_id));
    let Some(c) = fetch_fresh(&cp).await else { return serve(mk(problem("This app is not registered with PSX Lens."))).await };
    if !c.at("redirect_uris").rows().iter().any(|u| u.st() == redirect_uri) {
        return serve(mk(problem("This app's return address does not match what it registered."))).await;
    }
    let client_name = c.at("client_name").st().to_string();
    let mut here_q: Vec<String> = sp.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect();
    here_q.sort();
    let here = format!("/oauth/authorize?{}", here_q.join("&"));
    let has_session = account::cookie(&headers, "psx_session").is_some();
    let sep = if redirect_uri.contains('?') { '&' } else { '?' };
    let mut deny = format!("{redirect_uri}{sep}error=access_denied");
    if !g("state").is_empty() {
        deny.push_str(&format!("&state={}", enc(&g("state"))));
    }
    const KNOWN: [&str; 5] = ["profile:read", "watchlist:read", "watchlist:write", "portfolio:read", "portfolio:write"];
    let mut asked: Vec<&str> = g("scope").split_whitespace().filter(|x| KNOWN.contains(x)).map(|x| KNOWN[KNOWN.iter().position(|k| k == &x).unwrap_or(0)]).collect();
    if asked.is_empty() {
        asked = vec!["portfolio:read", "portfolio:write"];
    }
    let read_only: Vec<String> = asked.iter().map(|x| x.replace(":write", ":read")).collect();
    let full_scope: String = KNOWN.iter().filter(|x| asked.contains(x)).cloned().collect::<Vec<_>>().join(" ");
    let read_scope: String = KNOWN.iter().filter(|x| read_only.iter().any(|r| r == **x)).cloned().collect::<Vec<_>>().join(" ");
    let wants_write = full_scope != read_scope;
    let line = |x: &str| match x {
        "profile:read" => "See your email address and when you joined",
        "watchlist:read" => "See your watchlist and the day's news on it",
        "watchlist:write" => "Add and remove stocks on your watchlist",
        "portfolio:read" => "See your portfolios, holdings and profit & loss",
        _ => "Record, edit and delete trades and portfolios",
    };
    let (host, https, local) = match redirect_uri.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.split('/').next().unwrap_or("");
            let hn = host.split(':').next().unwrap_or("");
            (if scheme == "http" || scheme == "https" { host.to_string() } else { format!("{scheme}://{host}") }, scheme == "https", ["localhost", "127.0.0.1", "[::1]"].contains(&hn))
        }
        None => (redirect_uri.clone(), false, false),
    };
    let mut b = format!(
        r#"<div class="enter mx-auto flex max-w-[520px] flex-col gap-4 px-3 py-6 sm:py-12"><span class="w-fit rounded-full bg-lime px-2.5 py-0.5 text-[12px] font-semibold text-black">Sign in with PSX Lens</span><h1 class="display text-[24px] leading-[1.1] text-ink sm:text-[30px]">Allow <span class="text-accent">{}</span> to use your PSX Lens account?</h1><p class="text-[13px] text-ink3">It will be sent back to <strong class="tnum break-all font-semibold text-ink">{}</strong>{}.</p>"#,
        esc(&client_name),
        esc(&host),
        if !https && !local { r#"<span class="text-warn"> (an app on your device, not a website)</span>"# } else { "" }
    );
    if client_name.ends_with("(unverified)") {
        b.push_str(r#"<p role="alert" class="rounded-control bg-warn/10 px-4 py-2.5 text-[13px] text-warn">This app uses the name of a well-known AI app, but its return address does not belong to that app. Only continue if you started this from an app you trust.</p>"#);
    }
    if let Some(e) = sp.get("error") {
        b.push_str(&format!(r#"<p role="alert" class="rounded-control bg-down/10 px-4 py-2.5 text-[13px] text-down">{}</p>"#, esc(e)));
    }
    b.push_str(r#"<ul class="flex flex-col gap-2 rounded-card bg-panel p-4 text-[13px] text-ink2">"#);
    for x in KNOWN.iter().filter(|x| asked.contains(x) || (x.ends_with(":read") && asked.contains(&x.replace(":read", ":write").as_str()))) {
        b.push_str(&format!("<li>&#10003; {}</li>", esc(line(x))));
    }
    b.push_str(r#"<li>&#10003; Read public PSX market and company data</li><li class="text-muted2">&#10007; It can never place orders or move money</li></ul>"#);
    if !has_session {
        b.push_str(&format!(r#"<a href="/api/auth/google?next={}" class="flex items-center justify-center rounded-control bg-ink px-5 py-3.5 text-[14px] font-semibold text-bg">Sign in with Google to continue</a>"#, enc(&here)));
    } else {
        b.push_str(r#"<form method="post" action="/api/oauth/approve" class="flex flex-col gap-2">"#);
        let method = if g("code_challenge_method").is_empty() { "S256".to_string() } else { g("code_challenge_method") };
        for (k, v) in [("client_id", client_id.clone()), ("redirect_uri", redirect_uri.clone()), ("code_challenge", g("code_challenge")), ("code_challenge_method", method), ("state", g("state"))] {
            b.push_str(&format!(r#"<input type="hidden" name="{k}" value="{}">"#, esc(&v)));
        }
        b.push_str(&format!(r#"<button name="scope" value="{}" class="rounded-control bg-ink px-5 py-3.5 text-[14px] font-semibold text-bg">{}</button>"#, esc(&read_scope), if wants_write { "Allow read-only" } else { "Allow" }));
        if wants_write {
            b.push_str(&format!(r#"<button name="scope" value="{}" class="rounded-control border border-line bg-panel px-5 py-3.5 text-[14px] font-semibold text-ink">Allow full access (it can also make changes)</button>"#, esc(&full_scope)));
        }
        b.push_str(&format!(r#"<a href="{}" class="py-2 text-center text-[13px] text-muted2 hover:text-ink">Cancel</a></form>"#, esc(&deny)));
    }
    b.push_str(r#"<p class="text-[12px] leading-relaxed text-muted2">You can disconnect any app later from your API &amp; AI page. PSX Lens never gives an app your Google password.</p></div>"#);
    serve(mk(b)).await
}

/// An uncached read (consent decisions must not use a stale client record).
async fn fetch_fresh(path: &str) -> Option<Value> {
    let r = client().get(format!("{}{}", api_base(), path)).header("accept", "application/json").header("x-internal-key", crate::psx::edge::internal_key()).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    serde_json::from_slice(&r.bytes().await.ok()?).ok()
}
