//! Index pages, the market summary sheet and the daily market wrap.

use super::*;
use axum::extract::Path;
use axum::response::Redirect;
use chrono::Datelike;

const INDEX_PAGES: [&str; 6] = ["KSE100", "KMI30", "KSE30", "ALLSHR", "KMIALLSHR", "PSXDIV20"];

fn level(n: Option<f64>) -> String {
    price(n)
}

/// Day-of-week name for a "YYYY-MM-DD" date.
fn weekday(d: &str, full: bool) -> String {
    match chrono::NaiveDate::parse_from_str(d.get(..10).unwrap_or(d), "%Y-%m-%d") {
        Ok(nd) => {
            let (s, f) = match nd.weekday() {
                chrono::Weekday::Mon => ("Mon", "Monday"),
                chrono::Weekday::Tue => ("Tue", "Tuesday"),
                chrono::Weekday::Wed => ("Wed", "Wednesday"),
                chrono::Weekday::Thu => ("Thu", "Thursday"),
                chrono::Weekday::Fri => ("Fri", "Friday"),
                chrono::Weekday::Sat => ("Sat", "Saturday"),
                chrono::Weekday::Sun => ("Sun", "Sunday"),
            };
            (if full { f } else { s }).to_string()
        }
        Err(_) => String::new(),
    }
}

/// Short weekday name ("Fri").
pub fn weekday_short(d: &str) -> String {
    weekday(d, false)
}

/// "Friday 4 December 2026".
pub fn long_day(d: &str) -> String {
    format!("{} {}", weekday(d, true), long_date(d)).trim().to_string()
}

fn tone0(n: Option<f64>) -> &'static str {
    match n {
        None => "text-ink3",
        Some(v) if v == 0.0 => "text-ink3",
        Some(v) if v > 0.0 => "text-up",
        _ => "text-down",
    }
}

/// Close-only sparkline as an SVG that stretches to its box.
pub fn sparkline(points: &[f64], class: &str) -> String {
    if points.len() < 2 {
        return format!(r#"<div class="flex items-center justify-center text-[12px] text-muted3 {class}">No price history</div>"#);
    }
    let (w, h, pad) = (1160.0, 260.0, 8.0);
    let min = points.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = points.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let span = if max - min == 0.0 { 1.0 } else { max - min };
    let n = (points.len() - 1) as f64;
    let x = |i: usize| i as f64 / n * (w - pad * 2.0) + pad;
    let y = |v: f64| h - pad - (v - min) / span * (h - pad * 2.0);
    let mut line = String::new();
    for (i, v) in points.iter().enumerate() {
        line.push_str(&format!("{}{:.1},{:.1} ", if i == 0 { "M" } else { "L" }, x(i), y(*v)));
    }
    let area = format!("{line}L{:.1},{h} L{:.1},{h} Z", x(points.len() - 1), x(0));
    let stroke = if points[points.len() - 1] >= points[0] { "#2fbe7e" } else { "#ff5c5c" };
    let grid: String = [40, 100, 160, 220].iter().map(|g| format!(r#"<line x1="0" y1="{g}" x2="{w}" y2="{g}" stroke="var(--color-linesoft)"/>"#)).collect();
    format!(
        r#"<svg viewBox="0 0 {w} {h}" preserveAspectRatio="none" class="{class}" role="img" aria-label="Price history"><defs><linearGradient id="spark" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="{stroke}" stop-opacity="0.2"/><stop offset="100%" stop-color="{stroke}" stop-opacity="0"/></linearGradient></defs>{grid}<path d="{area}" fill="url(#spark)"/><path d="{line}" fill="none" stroke="{stroke}" stroke-width="2" stroke-linejoin="round" vector-effect="non-scaling-stroke"/></svg>"#
    )
}

/// `/indices/{id}`.
pub async fn index_page(Path(raw): Path<String>) -> Response {
    let id = raw.to_uppercase();
    if raw != id {
        return Redirect::permanent(&format!("/indices/{id}")).into_response();
    }
    if !INDEX_PAGES.contains(&id.as_str()) {
        return not_found().await;
    }
    let Some(resp) = fetch(&format!("/v1/indices/{}", enc(&id)), 60).await else { return not_found().await };
    let d = if resp.at("data").at("history").is_array() { resp.at("data") } else { &resp };
    if !d.at("value").is_present() {
        return not_found().await;
    }
    let title_n = d.at("title").st();
    let value = d.at("value").f();
    let chp = d.at("change_pct").f();
    let move_s = format!("{}{}", level(value), chp.map(|c| format!(" ({}{:.2}%)", if c > 0.0 { "+" } else { "" }, c)).unwrap_or_default());
    let as_of = d.at("as_of").as_str();
    let cons = d.at("constituents").rows();
    let desc = format!(
        "{title_n} today on the Pakistan Stock Exchange (PSX): {move_s}{}. Chart and historical data, 1-week to 1-year returns{}. Free, delayed.",
        as_of.map(|a| format!(" as of {}", long_date(a))).unwrap_or_default(),
        if cons.is_empty() { String::new() } else { format!(", and all {} stocks in the index with today's move", cons.len()) }
    );
    let history: Vec<(String, f64)> = d.at("history").rows().iter().filter_map(|h| Some((h.at("date").st().to_string(), h.at("value").f()?))).collect();
    let pts: Vec<f64> = history.iter().map(|h| h.1).collect();
    let mut b = String::from(r#"<div class="mx-auto flex max-w-[1100px] flex-col gap-5 px-4 py-6 sm:px-6 sm:py-8"><nav class="inline-flex max-w-full flex-wrap items-center gap-0.5 rounded-[12px] bg-panel2 p-[3px]">"#);
    for x in INDEX_PAGES {
        let on = x == d.at("index_id").st();
        b.push_str(&format!(
            r#"<a href="/indices/{x}" class="inline-flex h-[32px] items-center gap-1.5 whitespace-nowrap rounded-[9px] px-2.5 text-[12.5px] font-semibold transition-colors {}">{x}</a>"#,
            if on { "bg-bg text-ink shadow-sm" } else { "text-muted hover:text-ink" }
        ));
    }
    let chg = d.at("change").f();
    b.push_str(&format!(
        r#"</nav><header class="flex flex-col gap-1"><h1 class="display text-[24px] text-ink sm:text-[32px]">{t} today</h1><div class="flex flex-wrap items-baseline gap-x-3"><span class="tnum text-[29px] font-bold text-ink sm:text-[36px]">{v}</span><span class="tnum text-[17px] font-semibold {tc}">{c} {p}</span></div><p class="text-[13px] text-muted">As of {a} &middot; delayed</p></header>"#,
        t = esc(title_n),
        v = level(value),
        tc = tone0(chg),
        c = chg.map(|c| format!("{}{}", if c > 0.0 { "+" } else { "" }, level(Some(c)))).unwrap_or_default(),
        p = pct(chp),
        a = esc(&as_of.map(long_date).unwrap_or_else(|| "the last session".into()))
    ));
    let r1y = d.at("range_1y");
    b.push_str(&format!(
        r#"<section class="rounded-card bg-panel p-4 sm:p-5"><h2 class="mb-3 text-[15px] font-bold text-ink">{t} chart</h2>{sp}<p class="mt-2 text-[12.5px] text-muted">Daily closing level{since}.{range}</p></section>"#,
        t = esc(title_n),
        sp = sparkline(&pts, "h-[180px] w-full sm:h-[260px]"),
        since = d.at("history_start").as_str().map(|s| format!(" since {}", long_date(s))).unwrap_or_default(),
        range = if r1y.is_object() { format!(" 1-year range {} \u{2013} {}.", level(r1y.at("low").f()), level(r1y.at("high").f())) } else { String::new() }
    ));
    b.push_str(r#"<dl class="grid gap-3" style="grid-template-columns:repeat(auto-fit,minmax(min(150px,45%),1fr))">"#);
    for (l, k) in [("1 week", "1w"), ("1 month", "1m"), ("3 months", "3m"), ("1 year", "1y")] {
        let v = d.at("returns").at(k).f();
        if v.is_none() {
            continue;
        }
        b.push_str(&format!(r#"<div class="rounded-card bg-panel px-4 py-3"><dt class="text-[12.5px] text-muted">{l}</dt><dd class="tnum text-[19px] font-bold {}">{}</dd></div>"#, tone0(v), pct(v)));
    }
    b.push_str("</dl>");
    if !cons.is_empty() {
        b.push_str(&format!(
            r#"<section class="overflow-hidden rounded-card bg-panel"><h2 class="flex items-baseline justify-between gap-3 px-4 pb-2 pt-4 text-[15px] font-bold text-ink sm:px-5"><span>Stocks in the {}</span><span class="text-[12.5px] font-normal text-muted">{} up &middot; {} down</span></h2><ul>"#,
            esc(title_n),
            d.at("breadth").at("up").f().map(|v| format!("{v:.0}")).unwrap_or_default(),
            d.at("breadth").at("down").f().map(|v| format!("{v:.0}")).unwrap_or_default()
        ));
        for c in cons {
            let cp = c.at("change_pct").f();
            b.push_str(&format!(
                r#"<li class="border-t border-linesoft"><a href="/stocks/{s}" class="flex items-center justify-between gap-3 px-4 py-2.5 hover:bg-panel2 sm:px-5"><span class="min-w-0"><strong class="block text-[14px] text-ink">{s}</strong><span class="block truncate text-[12px] text-muted">{n}</span></span><span class="tnum shrink-0 text-right"><span class="block text-[14px] font-semibold text-ink">{p}</span><span class="block text-[12.5px] {t}">{c}</span></span></a></li>"#,
                s = esc(c.at("symbol").st()),
                n = esc(c.at("name").st()),
                p = price(c.at("price").f()),
                t = tone0(cp),
                c = pct(cp)
            ));
        }
        b.push_str("</ul></section>");
    }
    if !history.is_empty() {
        b.push_str(&format!(r#"<section class="overflow-hidden rounded-card bg-panel"><h2 class="px-4 pb-2 pt-4 text-[15px] font-bold text-ink sm:px-5">{} historical data</h2><table class="tnum w-full text-[13px]"><thead><tr class="border-t border-linesoft text-left text-[12px] text-muted"><th class="px-4 py-2 font-medium sm:px-5">Date</th><th class="px-4 py-2 text-right font-medium sm:px-5">Close</th></tr></thead><tbody>"#, esc(title_n)));
        for (dt, v) in history.iter().rev().take(30) {
            b.push_str(&format!(r#"<tr class="border-t border-linesoft"><td class="px-4 py-2 text-ink3 sm:px-5">{}</td><td class="px-4 py-2 text-right text-ink sm:px-5">{}</td></tr>"#, long_date(dt), level(Some(*v))));
        }
        b.push_str(&format!(r#"</tbody></table><p class="px-4 pb-4 pt-2 text-[12.5px] text-muted sm:px-5">Last 30 sessions. The full series is free as JSON at <a href="/api-access" class="underline">/v1/indices/{}</a>.</p></section>"#, esc(d.at("index_id").st())));
    }
    b.push_str(r#"<p class="text-[12.5px] text-muted">See every share's close in the <a href="/market-summary" class="underline">PSX market summary</a>. Delayed data, not investment advice.</p></div>"#);
    let ld = serde_json::json!({
        "@context": "https://schema.org", "@type": "Dataset",
        "name": format!("{title_n} daily levels"),
        "description": format!("Daily closing level of the {title_n} on the Pakistan Stock Exchange."),
        "url": format!("{SITE}/indices/{}", d.at("index_id").st()),
        "license": "https://creativecommons.org/licenses/by/4.0/",
        "creator": {"@type": "Organization", "name": "PSX Lens", "url": SITE}
    });
    let mut p = Page::new(&titled(&format!("{title_n} Today {move_s} \u{2014} Live Level, Chart and Stocks")), &desc, &format!("/indices/{}", d.at("index_id").st()), "/", b);
    p.head = json_ld(&ld);
    p.ttl = 300;
    serve(p).await
}

/// A sector's name; the exchange lists some shares under none.
fn group(g: &Value) -> &str {
    let n = g.at("name").st();
    if n.is_empty() { "No sector given" } else { n }
}

/// `/market-summary`: the session's closing sheet, every traded share by sector.
pub async fn market_summary() -> Response {
    let resp = fetch("/v1/market/summary", 60).await;
    let s: Option<&Value> = resp.as_ref().map(|r| if r.at("data").at("sectors").is_array() { r.at("data") } else { &**r });
    let sectors: &[Value] = s.map(|s| s.at("sectors").rows()).unwrap_or(&[]);
    let t = s.map(|s| s.at("totals"));
    let date = s.and_then(|s| s.at("session_date").as_str()).map(long_day);
    let vol = |v: &Value| v.f().map(|n| grouped(n, 0)).unwrap_or_default();
    let int = |v: &Value| v.f().map(|n| format!("{n:.0}")).unwrap_or_default();
    let mut b = String::from(r#"<div class="mx-auto flex max-w-[1100px] flex-col gap-5 px-4 py-6 sm:px-6 sm:py-8"><header class="flex flex-col gap-2"><h1 class="display text-[24px] text-ink sm:text-[32px]">PSX market summary</h1><p class="text-[14px] text-ink3">"#);
    if let Some(d) = &date {
        b.push_str(&format!("Closing rates for <strong class=\"text-ink\">{}</strong>. ", esc(d)));
    }
    b.push_str(r#"Every share that traded on the Pakistan Stock Exchange, by sector. Delayed, updated after each session. <a href="/market-wrap" class="font-semibold text-accent">What happened today</a></p></header>"#);
    if let Some(t) = t.filter(|t| t.is_object()) {
        b.push_str(r#"<dl class="grid grid-cols-2 gap-3 sm:grid-cols-4">"#);
        for (l, v, c) in [("Traded", int(t.at("traded")), "text-ink"), ("Up", int(t.at("advancing")), "text-up"), ("Down", int(t.at("declining")), "text-down"), ("Volume", vol(t.at("volume")), "text-ink")] {
            b.push_str(&format!(r#"<div class="rounded-card bg-panel px-4 py-3"><dt class="text-[12.5px] text-muted">{l}</dt><dd class="tnum text-[19px] font-bold {c}">{v}</dd></div>"#));
        }
        b.push_str("</dl>");
    }
    if sectors.is_empty() {
        b.push_str(r#"<p class="rounded-card bg-panel px-5 py-5 text-[14px] text-muted">The market summary is not available right now. Try again shortly.</p>"#);
    } else {
        let anchor = |g: &Value| if g.at("id").st().is_empty() { g.at("name").st().to_string() } else { g.at("id").st().to_string() };
        b.push_str(&format!(r#"<details class="rounded-card bg-panel sm:hidden"><summary class="cursor-pointer px-4 py-3 text-[13px] font-semibold text-ink">Jump to a sector ({})</summary><nav aria-label="Sectors" class="grid grid-cols-2 gap-1.5 px-3 pb-3">"#, sectors.len()));
        for g in sectors {
            b.push_str(&format!(r##"<a href="#{}" class="truncate rounded-control bg-panel2 px-2.5 py-2 text-[12px] text-ink3">{} <span class="text-muted">{}</span></a>"##, esc(&anchor(g)), esc(g.at("name").st()), int(g.at("count"))));
        }
        b.push_str(r#"</nav></details><nav aria-label="Sectors" class="hidden flex-wrap gap-2 sm:flex">"#);
        for g in sectors {
            b.push_str(&format!(r##"<a href="#{}" class="lx-tap rounded-control bg-panel px-2.5 py-1 text-[12.5px] text-ink3 hover:bg-panel2">{} <span class="text-muted">{}</span></a>"##, esc(&anchor(g)), esc(group(g)), int(g.at("count"))));
        }
        b.push_str("</nav>");
        for g in sectors {
            b.push_str(&format!(
                r#"<section id="{}" class="scroll-mt-20 overflow-hidden rounded-card bg-panel"><h2 class="flex items-baseline justify-between gap-3 px-4 pb-2 pt-4 text-[15px] font-bold text-ink sm:px-5"><span class="min-w-0">{}</span><span class="shrink-0 text-[12.5px] font-normal text-muted">{} traded &middot; vol {}</span></h2><table class="lx-vol tnum w-full table-fixed text-[13px]"><thead><tr class="border-t border-linesoft text-left text-[12px] text-muted"><th class="w-[38%] px-4 py-2 font-medium sm:w-[28%] sm:px-5">Share</th><th class="hidden py-2 text-right font-medium sm:table-cell">LDCP</th><th class="hidden py-2 text-right font-medium sm:table-cell">Open</th><th class="hidden py-2 text-right font-medium sm:table-cell">High</th><th class="hidden py-2 text-right font-medium sm:table-cell">Low</th><th class="py-2 text-right font-medium">Close</th><th class="py-2 text-right font-medium">Change</th><th class="px-4 py-2 text-right font-medium sm:px-5">Volume</th></tr></thead><tbody>"#,
                esc(&anchor(g)),
                esc(group(g)),
                int(g.at("count")),
                vol(g.at("volume"))
            ));
            for r in g.at("rows").rows() {
                let ch = r.at("change").f();
                b.push_str(&format!(
                    r#"<tr class="border-t border-linesoft"><td class="px-4 py-2 sm:px-5"><a href="/stocks/{s}" class="lx-tapb block min-w-0 hover:underline"><strong class="block text-ink">{s}</strong><span class="block truncate text-[12px] text-muted">{n}</span></a></td><td class="hidden py-2 text-right text-ink3 sm:table-cell">{l}</td><td class="hidden py-2 text-right text-ink3 sm:table-cell">{o}</td><td class="hidden py-2 text-right text-ink3 sm:table-cell">{h}</td><td class="hidden py-2 text-right text-ink3 sm:table-cell">{lo}</td><td class="py-2 text-right font-semibold text-ink">{c}</td><td class="py-2 text-right {t}">{cp}</td><td class="px-4 py-2 text-right text-ink3 sm:px-5">{v}</td></tr>"#,
                    s = esc(r.at("symbol").st()),
                    n = esc(r.at("name").st()),
                    l = price(r.at("ldcp").f()),
                    o = price(r.at("open").f()),
                    h = price(r.at("high").f()),
                    lo = price(r.at("low").f()),
                    c = price(r.at("close").f()),
                    t = tone0(ch),
                    cp = pct(r.at("change_pct").f()),
                    v = vol(r.at("volume"))
                ));
            }
            b.push_str("</tbody></table></section>");
        }
    }
    if let Some(nt) = t.and_then(|t| t.at("not_traded").f()).filter(|n| *n > 0.0) {
        b.push_str(&format!(r#"<p class="text-[12.5px] text-muted">{nt:.0} listed shares did not trade in this session and are not shown.</p>"#));
    }
    let src = s.map(|s| s.at("source").st()).filter(|x| !x.is_empty()).unwrap_or("Delayed data.");
    b.push_str(&format!(r#"<p class="text-[12.5px] text-muted">{} Not investment advice. The same sheet is free as JSON at <a href="/api-access" class="underline">/v1/market/summary</a>.</p></div>"#, esc(src)));
    let tt = t.filter(|t| t.is_object());
    let title = format!("PSX Market Summary Today{} \u{2014} Closing Rates of All Shares", date.as_ref().map(|d| format!(" \u{2014} {d}")).unwrap_or_default());
    let desc = format!(
        "Pakistan Stock Exchange (KSE) market summary{}: open, high, low, close and volume for every traded share, by sector{}. Free, updated after each session.",
        date.as_ref().map(|d| format!(" for {d}")).unwrap_or_default(),
        tt.map(|t| format!(". {} up, {} down, {} unchanged", int(t.at("advancing")), int(t.at("declining")), int(t.at("unchanged")))).unwrap_or_default()
    );
    let mut p = Page::new(&titled(&title), &desc, "/market-summary", "/", b);
    p.ttl = 300;
    serve(p).await
}

fn mover_list(title: &str, rows: &[Value], volume: bool) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let mut s = format!(r#"<section class="overflow-hidden rounded-card bg-panel"><h2 class="px-4 pb-2 pt-4 text-[15px] font-bold text-ink sm:px-5">{}</h2><ul>"#, esc(title));
    for r in rows {
        let ch = r.at("change_pct").f();
        let second = if volume {
            format!(r#"<span class="block text-[12.5px] text-ink3">{} shares</span>"#, grouped(r.at("volume").f().unwrap_or(0.0), 0))
        } else {
            format!(r#"<span class="block text-[12.5px] {}">{}</span>"#, tone0(ch), pct(ch))
        };
        s.push_str(&format!(
            r#"<li class="border-t border-linesoft"><a href="/stocks/{sy}" class="flex items-center justify-between gap-3 px-4 py-2.5 hover:bg-panel2 sm:px-5"><span class="min-w-0"><strong class="block text-[14px] text-ink">{sy}</strong><span class="block truncate text-[12px] text-muted">{n}</span></span><span class="tnum shrink-0 text-right"><span class="block text-[14px] font-semibold text-ink">{p}</span>{second}</span></a></li>"#,
            sy = esc(r.at("symbol").st()),
            n = esc(r.at("name").st()),
            p = price(r.at("close").f())
        ));
    }
    s.push_str("</ul></section>");
    s
}

fn wrap_date(d: &str) -> String {
    format!("{} {} {}", weekday(d, false), short_date(d), d.get(..4).unwrap_or(""))
}

fn market_wrap_article(w: &Value) -> String {
    let b = w.at("breadth");
    let kse = w.at("kse100");
    let mut s = format!(
        r#"<article class="flex flex-col gap-5"><header class="flex flex-col gap-2"><p class="text-[13px] font-semibold text-accent">PSX market wrap &middot; {}</p><h1 class="display text-[22px] leading-tight text-ink sm:text-[30px]">{}</h1></header><dl class="grid grid-cols-2 gap-3 sm:grid-cols-4">"#,
        esc(&wrap_date(w.at("date").st())),
        esc(w.at("headline").st())
    );
    let kc = kse.at("change_pct").f();
    let cells = [
        ("KSE-100", if kse.is_object() { pct(kc) } else { String::new() }, tone0(kc)),
        ("Rose", b.at("up").f().map(|v| format!("{v:.0}")).unwrap_or_default(), "text-up"),
        ("Fell", b.at("down").f().map(|v| format!("{v:.0}")).unwrap_or_default(), "text-down"),
        ("Volume", grouped(w.at("volume").f().unwrap_or(0.0), 0), "text-ink"),
    ];
    // A tile with no figure (the KSE-100 level was not read that day) is left out rather than shown empty.
    for (l, v, c) in cells.into_iter().filter(|c| !c.1.is_empty()) {
        s.push_str(&format!(r#"<div class="min-w-0 rounded-card bg-panel px-4 py-3"><dt class="text-[12.5px] text-muted">{l}</dt><dd class="tnum truncate text-[19px] font-bold {c}">{}</dd></div>"#, esc(&v)));
    }
    s.push_str(r#"</dl><section class="flex flex-col gap-3 rounded-card bg-panel p-4 text-[15px] leading-relaxed text-ink2 sm:p-5">"#);
    for l in w.at("summary").rows() {
        s.push_str(&format!("<p>{}</p>", esc(l.st())));
    }
    s.push_str("</section>");
    if !w.at("analysis").rows().is_empty() {
        s.push_str(r#"<section class="flex flex-col gap-3 text-[15px] leading-relaxed text-ink2"><h2 class="text-[17px] font-bold text-ink sm:text-[19px]">What the session tells us</h2>"#);
        for l in w.at("analysis").rows() {
            s.push_str(&format!("<p>{}</p>", esc(l.st())));
        }
        s.push_str("</section>");
    }
    s.push_str(r#"<div class="grid gap-5 lg:grid-cols-3">"#);
    s.push_str(&mover_list("Top gainers", w.at("gainers").rows(), false));
    s.push_str(&mover_list("Top losers", w.at("losers").rows(), false));
    s.push_str(&mover_list("Most active", w.at("most_active").rows(), true));
    s.push_str("</div>");
    if !w.at("sectors").rows().is_empty() {
        s.push_str(r#"<section class="overflow-hidden rounded-card bg-panel"><h2 class="px-4 pb-2 pt-4 text-[15px] font-bold text-ink sm:px-5">Sectors (median move)</h2><ul class="grid sm:grid-cols-2">"#);
        for x in w.at("sectors").rows() {
            let c = x.at("median_change_pct").f();
            s.push_str(&format!(
                r#"<li class="flex min-w-0 items-center justify-between gap-3 border-t border-linesoft px-4 py-2 text-[13px] sm:px-5"><span class="min-w-0 truncate text-ink">{} <span class="text-muted">({})</span></span><span class="tnum shrink-0 {}">{}</span></li>"#,
                esc(x.at("name").st()),
                x.at("count").f().map(|v| format!("{v:.0}")).unwrap_or_default(),
                tone0(c),
                pct(c)
            ));
        }
        s.push_str("</ul></section>");
    }
    if !w.at("adjusted").rows().is_empty() {
        s.push_str(r#"<p class="text-[12.5px] text-muted">Not counted as trading moves (corporate actions such as ex-dividend): "#);
        let parts: Vec<String> = w.at("adjusted").rows().iter().map(|r| format!(r#"<span><a href="/stocks/{s}" class="underline">{s}</a> {}</span>"#, pct(r.at("change_pct").f()), s = esc(r.at("symbol").st()))).collect();
        s.push_str(&parts.join(", "));
        s.push_str(".</p>");
    }
    s.push_str(r#"<nav class="flex items-center justify-between gap-3 text-[13px] font-semibold">"#);
    match w.at("previous_date").as_str() {
        Some(p) => s.push_str(&format!(r#"<a href="/market-wrap/{p}" class="text-accent">Earlier: {}</a>"#, esc(&wrap_date(p)))),
        None => s.push_str("<span></span>"),
    }
    s.push_str(r#"<a href="/market-wrap" class="text-ink3">All sessions</a>"#);
    match w.at("next_date").as_str() {
        Some(p) => s.push_str(&format!(r#"<a href="/market-wrap/{p}" class="text-accent">Later: {}</a>"#, esc(&wrap_date(p)))),
        None => s.push_str("<span></span>"),
    }
    s.push_str(&format!(
        r#"</nav><p class="text-[12.5px] text-muted">{} {} See every share's close in the <a href="/market-summary" class="underline">market summary</a> or the <a href="/indices/KSE100" class="underline">KSE-100 page</a>.</p></article>"#,
        esc(w.at("rules").at("movers").st()),
        esc(w.at("source").st())
    ));
    s
}

fn wrap_value(r: &Arc<Value>) -> &Value {
    if r.at("data").at("headline").is_present() { r.at("data") } else { r }
}

fn clip(s: String, n: usize) -> String {
    s.chars().take(n).collect()
}

/// `/market-wrap`: the latest session's wrap, then every earlier session.
pub async fn market_wrap() -> Response {
    let (w, sessions) = tokio::join!(fetch("/v1/market/wrap", 60), fetch("/v1/market/wraps?limit=60", 60));
    let wv = w.as_ref().map(wrap_value).filter(|v| v.at("headline").is_present());
    let mut b = String::from(r#"<div class="mx-auto flex max-w-[1100px] flex-col gap-8 px-4 py-6 sm:px-6 sm:py-8">"#);
    match wv {
        Some(v) => b.push_str(&market_wrap_article(v)),
        None => b.push_str(r#"<p class="rounded-card bg-panel px-5 py-5 text-[14px] text-muted">The market wrap is not available right now. Try again shortly.</p>"#),
    }
    if let Some(sr) = sessions {
        let list = if sr.at("data").at("data").is_array() { sr.at("data").at("data") } else { sr.at("data") };
        let rows = list.rows();
        if rows.len() > 1 {
            b.push_str(r#"<section class="overflow-hidden rounded-card bg-panel"><h2 class="px-4 pb-2 pt-4 text-[15px] font-bold text-ink sm:px-5">Earlier sessions</h2><ul class="grid sm:grid-cols-2 lg:grid-cols-3">"#);
            for s in &rows[1..] {
                let d = s.at("date").st();
                b.push_str(&format!(r#"<li class="border-t border-linesoft"><a href="/market-wrap/{d}" class="block px-4 py-2.5 text-[13px] text-ink hover:bg-panel2 sm:px-5">{}</a></li>"#, esc(&long_day(d))));
            }
            b.push_str("</ul></section>");
        }
    }
    b.push_str("</div>");
    let (title, desc) = match wv {
        Some(v) => (
            titled(&format!("PSX Today: {}", v.at("headline").st())),
            if v.at("summary").rows().is_empty() { "What happened on the Pakistan Stock Exchange each session: the KSE-100 move, gainers, losers, most active shares and sectors.".to_string() } else { clip(v.at("summary").rows().iter().take(3).map(|x| x.st()).collect::<Vec<_>>().join(" "), 300) },
        ),
        None => (titled("PSX Today \u{2014} Daily Pakistan Stock Exchange Market Wrap"), "What happened on the Pakistan Stock Exchange each session: the KSE-100 move, gainers, losers, most active shares and sectors.".to_string()),
    };
    let mut p = Page::new(&title, &desc, "/market-wrap", "/", b);
    p.ttl = 300;
    serve(p).await
}

/// `/market-wrap/{date}`: one session at a permanent URL.
pub async fn market_wrap_date(Path(date): Path<String>) -> Response {
    let ok = date.len() == 10 && date.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
    if !ok {
        return not_found().await;
    }
    let Some(r) = fetch(&format!("/v1/market/wrap/{date}"), 60).await else { return not_found().await };
    let w = wrap_value(&r);
    if !w.at("headline").is_present() {
        return not_found().await;
    }
    let d = w.at("date").st();
    let summary: Vec<&str> = w.at("summary").rows().iter().map(|x| x.st()).collect();
    let body_text: Vec<&str> = summary.iter().copied().chain(w.at("analysis").rows().iter().map(|x| x.st())).collect();
    let ld = serde_json::json!({
        "@context": "https://schema.org", "@type": "NewsArticle",
        "headline": w.at("headline").st(),
        "datePublished": format!("{d}T17:00:00+05:00"), "dateModified": format!("{d}T17:00:00+05:00"),
        "articleBody": body_text.join(" "),
        "author": {"@type": "Organization", "name": "PSX Lens", "url": SITE},
        "publisher": {"@type": "Organization", "name": "PSX Lens", "logo": {"@type": "ImageObject", "url": format!("{SITE}/icon.png")}},
        "mainEntityOfPage": format!("{SITE}/market-wrap/{d}"),
        "image": format!("{SITE}/opengraph-image.png")
    });
    let body_html = format!(r#"<div class="mx-auto max-w-[1100px] px-4 py-6 sm:px-6 sm:py-8">{}</div>"#, market_wrap_article(w));
    let mut p = Page::new(&titled(w.at("headline").st()), &clip(summary.iter().take(3).cloned().collect::<Vec<_>>().join(" "), 300), &format!("/market-wrap/{d}"), "/", body_html);
    p.og_title = Some(format!("{} | PSX Lens", w.at("headline").st()));
    p.og_type = "article";
    p.head = json_ld(&ld);
    p.ttl = 3600;
    serve(p).await
}
