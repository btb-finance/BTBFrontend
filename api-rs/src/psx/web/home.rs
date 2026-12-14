//! The home page: today's market as cards, industries, the AI card and the glossary.

use super::*;
use axum::extract::RawQuery;
use axum::response::Redirect;

const GUIDE_LINKS: [(&str, &str); 4] = [
    ("/learn/how-to-start-investing-in-psx", "How to start investing"),
    ("/learn/how-psx-dividends-work", "How dividends work"),
    ("/learn/shariah-investing-kmi-30", "Shariah investing"),
    ("/learn/how-to-read-pe-ratio", "Reading P/E"),
];

fn index_name(id: &str) -> &str {
    match id {
        "KSE30" => "KSE-30",
        "KMI30" => "KMI-30",
        "ALLSHR" => "All shares",
        "KMIALLSHR" => "KMI all",
        "PSXDIV20" => "Dividend 20",
        "BKTI" => "Banks",
        "OGTI" => "Oil & gas",
        "MII30" => "Meezan 30",
        "JSMFI" => "JS mutual",
        "NITPGI" => "NIT",
        "NBPPGI" => "NBP",
        "MZNPI" => "Meezan",
        "UPP9" => "UBL 9",
        "ACI" => "Al-Meezan",
        "JSGBKTI" => "JS banks",
        "KSE100PR" => "KSE-100 price",
        o => o,
    }
}

fn find_index<'a>(board: &'a Value, id: &str) -> Option<&'a Value> {
    board.at("indices").rows().iter().find(|i| i.at("index_id").st() == id)
}

fn int_commas(n: Option<f64>) -> String {
    n.map(|v| grouped(v, 0)).unwrap_or_default()
}

/// A filled line chart of closing levels as inline SVG; the dashed line is the first close.
pub fn area_chart(pts: &[f64], label: &str, up: bool) -> String {
    if pts.len() < 2 {
        return String::new();
    }
    let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    let span = (hi - lo).max(hi.abs() * 1e-6).max(1e-9);
    let (w, h) = (800.0, 200.0);
    let y = |v: f64| 12.0 + (hi - v) / span * (h - 24.0);
    let step = w / (pts.len() - 1) as f64;
    let line: Vec<String> = pts.iter().enumerate().map(|(i, v)| format!("{:.1} {:.1}", i as f64 * step, y(*v))).collect();
    let c = if up { "var(--s-up)" } else { "var(--s-down)" };
    format!(
        r#"<svg class="lx-chart" viewBox="0 0 800 200" preserveAspectRatio="none" role="img" aria-label="{a}"><defs><linearGradient id="lxg" x1="0" x2="0" y1="0" y2="1"><stop offset="0" stop-color="{c}" stop-opacity=".18"/><stop offset="1" stop-color="{c}" stop-opacity="0"/></linearGradient></defs><path d="M{l} L800 200 L0 200Z" fill="url(#lxg)"/><line x1="0" x2="800" y1="{b:.1}" y2="{b:.1}" stroke="var(--s-muted3)" stroke-dasharray="4 6" vector-effect="non-scaling-stroke"/><path d="M{l}" fill="none" stroke="{c}" stroke-width="2.5" stroke-linejoin="round" vector-effect="non-scaling-stroke"/></svg>"#,
        a = esc(label),
        l = line.join(" L"),
        b = y(pts[0])
    )
}

/// "14:02 PKT" from a UTC timestamp.
pub fn pkt_time(ts: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(ts).ok()?;
    Some(format!("{} PKT", (t.with_timezone(&chrono::FixedOffset::east_opt(5 * 3600)?)).format("%H:%M")))
}

fn signed(n: Option<f64>, dp: usize) -> String {
    n.map(|v| format!("{}{}", if v > 0.0 { "+" } else if v < 0.0 { "-" } else { "" }, grouped(v.abs(), dp))).unwrap_or_default()
}

fn mover_rows(rows: &[Value]) -> String {
    let mut s = String::from(r#"<div class="lx-rows">"#);
    for (i, r) in rows.iter().enumerate() {
        let sym = r.at("symbol").st();
        let ch = r.at("change_pct").f();
        let name = if r.at("name").st().is_empty() { sym } else { r.at("name").st() };
        s.push_str(&format!(
            r#"<a class="lx-row" href="/stocks/{sy}">{m}<span><strong>{sy}</strong><em>{name}</em></span><span class="r lx-num">{p}<span class="{t}">{c}</span></span></a>"#,
            sy = esc(sym),
            m = mark(sym, i, 36),
            name = esc(name),
            p = price(r.at("price").f()),
            t = lx_tone(ch),
            c = pct(ch)
        ));
    }
    s.push_str("</div>");
    s
}

async fn today(board: Option<Arc<Value>>, cal: Option<Arc<Value>>, sum: Option<Arc<Value>>, kse_hist: Option<Arc<Value>>, open: bool) -> String {
    let Some(board) = board else { return unavailable() };
    let ex = board.at("explain");
    if !ex.is_object() {
        return unavailable();
    }
    let sess = board.at("session");
    let b = board.at("breadth");
    let kse = find_index(&board, "KSE100");
    let take = |v: &Value, n: usize| -> Vec<Value> { v.rows().iter().take(n).cloned().collect() };
    let mood = ex.at("mood");
    let summary = sum.as_ref().map(|s| s.at("summary").clone()).unwrap_or(Value::Null);
    let empty = Value::Null;
    let cal_v: &Value = cal.as_deref().unwrap_or(&empty);

    let mut h = String::new();
    h.push_str(&format!(r#"<h1 class="sr-only">PSX today: {} {}</h1>"#, esc(ex.at("headline").st()), esc(ex.at("sentence").st())));
    h.push_str(r#"<div class="lx-wrap"><div class="lx-page"><div class="lx-col">"#);

    // KSE-100
    let kc = kse.and_then(|k| k.at("change_pct").f());
    let when = kse.and_then(|k| pkt_time(k.at("ts").st()));
    let stamp = if open {
        format!("Delayed about 10 min{}", when.map(|w| format!(" \u{b7} {w}")).unwrap_or_default())
    } else {
        format!("Close, {}", sess.at("date_short").st())
    };
    let hd = kse_hist.as_deref().map(|r| if r.at("data").at("history").is_array() { r.at("data") } else { r });
    let pts: Vec<f64> = hd.map(|d| d.at("history").rows().iter().filter_map(|x| x.at("value").f()).collect()).unwrap_or_default();
    let chart_note = hd.and_then(|d| d.at("history_start").as_str()).map(|s| format!("Daily closes since {}", short_date(s))).unwrap_or_default();
    h.push_str(&format!(
        r#"<section class="lx-card" aria-label="KSE-100"><div class="lx-head"><a href="/indices/KSE100" class="lx-label" style="font-size:14px;font-weight:600;color:var(--s-ink2)">KSE-100</a><span class="lx-pill{on}"><i></i>{st}</span></div><div class="lx-big lx-num">{v}</div><div class="lx-chg"><span class="lx-num {t}">{c} pts &nbsp;{p}</span><small>{stamp}</small></div>{chart}<div class="lx-label" style="margin-top:6px">{note}</div>"#,
        on = if open { " on" } else { "" },
        st = if open { "Market open" } else { "Market closed" },
        v = int_commas(kse.and_then(|k| k.at("value").f())),
        t = lx_tone(kc),
        c = signed(kse.and_then(|k| k.at("change").f()), 0),
        p = pct(kc),
        stamp = esc(&stamp),
        chart = area_chart(&pts, "KSE-100 daily closes", pts.last() >= pts.first()),
        note = esc(&chart_note)
    ));
    let (adv, unch, dec) = (b.at("advancing").f().unwrap_or(0.0), b.at("unchanged").f().unwrap_or(0.0), b.at("declining").f().unwrap_or(0.0));
    h.push_str(&format!(
        r#"<div class="lx-stats"><div><span class="lx-label">Mood</span><b><span class="lx-num">{ms}</span> {ml}</b></div><div><span class="lx-label">Rose / fell</span><b class="lx-num"><span class="lx-up">{adv:.0}</span> / <span class="lx-down">{dec:.0}</span></b><span class="lx-bar" role="img" aria-label="{adv:.0} rose, {unch:.0} unchanged, {dec:.0} fell"><span class="u" style="flex:{adv}"></span><span class="f" style="flex:{unch}"></span><span class="d" style="flex:{dec}"></span></span></div><div><span class="lx-label">{vl}</span><b class="lx-num">{val}</b></div><div><span class="lx-label">Market cap</span><b class="lx-num">{cap}</b></div></div></section>"#,
        ms = mood.at("score").f().map(|s| format!("{s:.0}")).unwrap_or_default(),
        ml = esc(mood.at("label").st()),
        vl = if b.at("value").is_present() { "Value traded" } else { "Volume" },
        val = if b.at("value").is_present() { rs(b.at("value").f()) } else { format!("{} shares", compact(b.at("volume").f())) },
        cap = rs(summary.at("market_cap").at("total").f())
    ));

    // plain words
    h.push_str(&format!(r#"<section class="lx-words"><span class="lx-label">Today in plain words</span><p>{} {}</p></section>"#, esc(ex.at("headline").st()), esc(ex.at("sentence").st())));

    // movers
    h.push_str(r#"<section class="lx-card lx-tabset"><input type="radio" name="lxmov" id="lxm1" aria-label="Gainers" checked><input type="radio" name="lxmov" id="lxm2" aria-label="Losers"><input type="radio" name="lxmov" id="lxm3" aria-label="Most traded"><div class="lx-head"><h2 class="lx-h2">Movers</h2><div class="lx-seg"><label for="lxm1">Gainers</label><label for="lxm2">Losers</label><label for="lxm3">Most traded</label></div></div>"#);
    for (n, (key, href)) in [("gainers", "/screener?o=gain&amp;every=1&amp;w=none"), ("losers", "/screener?o=loss&amp;every=1&amp;w=none"), ("by_value", "/screener?o=value")].into_iter().enumerate() {
        h.push_str(&format!(r#"<div class="lx-pane p{}">{}<a class="lx-more" href="{href}">See all in the screener</a></div>"#, n + 1, mover_rows(&take(board.at("movers").at(key), 5))));
    }
    h.push_str("</section></div>");

    // side: indices, dividends, portfolio
    h.push_str(r#"<aside class="lx-side"><section class="lx-card"><div class="lx-head"><h2 class="lx-h2">Indices</h2>"#);
    let others: Vec<&Value> = board.at("indices").rows().iter().filter(|i| i.at("index_id").st() != "KSE100" && i.at("change_pct").f().is_some()).collect();
    let up_n = others.iter().filter(|i| i.at("change_pct").f().unwrap_or(0.0) >= 0.0).count();
    h.push_str(&format!(r#"<span class="lx-label">{up_n} of {} up</span></div><div class="lx-rows">"#, others.len()));
    for id in ["KMI30", "KSE30", "ALLSHR", "BKTI", "OGTI"] {
        if let Some(i) = find_index(&board, id) {
            let c = i.at("change_pct").f();
            let href = if matches!(id, "KMI30" | "KSE30" | "ALLSHR") { format!("/indices/{id}") } else { "/sectors".into() };
            h.push_str(&format!(r#"<a class="lx-irow" href="{href}"><span>{}</span><span class="v lx-num"><span>{}</span><span class="{}">{}</span></span></a>"#, esc(index_name(id)), int_commas(i.at("value").f()), lx_tone(c), pct(c)));
        }
    }
    h.push_str("</div></section>");

    h.push_str(r#"<section class="lx-card"><div class="lx-head"><h2 class="lx-h2">Dividends</h2><a href="/dividends">Calendar</a></div>"#);
    let just_ex: Vec<&Value> = cal_v.at("just_ex").rows().iter().take(3).collect();
    let recent: Vec<&Value> = cal_v.at("recent").rows().iter().filter(|d| d.at("dps").is_present()).take(3).collect();
    let (note, list): (&str, Vec<(String, String, String)>) = if !just_ex.is_empty() {
        ("Just went ex-dividend", just_ex.iter().map(|x| (x.at("symbol").st().to_string(), short_date(x.at("ex_date").st()), x.at("cash_dividend").f().map(|v| format!("Rs {v}")).unwrap_or_default())).collect())
    } else {
        ("Latest to go ex-dividend", recent.iter().map(|x| (x.at("symbol").st().to_string(), short_date(x.at("ex_date").st()), x.at("dps").f().map(|v| format!("Rs {v}")).unwrap_or_default())).collect())
    };
    h.push_str(&format!(r#"<p class="lx-label" style="margin:4px 0 0">{note}</p><div class="lx-rows">"#));
    for (i, (s, d, amt)) in list.iter().enumerate() {
        h.push_str(&format!(r#"<a class="lx-row" href="/stocks/{s}">{m}<span><strong>{s}</strong><em>Ex {d}</em></span><span class="r lx-num">{amt}</span></a>"#, s = esc(s), m = mark(s, i, 36), d = esc(d), amt = esc(amt)));
    }
    h.push_str("</div></section>");
    h.push_str(r#"<section class="lx-tint"><h2 class="lx-h2">Track what you own</h2><p>Add your shares once. See your value, profit and dividends every day, in plain words.</p><a class="lx-btn" href="/portfolio">Start a portfolio</a></section></aside></div></div>"#);
    h
}

/// Every industry as a card with its three largest companies, in one sideways-scrolling row.
pub fn industry_row(res: &Option<Arc<Value>>) -> String {
    let Some(res) = res else { return String::new() };
    let mut sectors: Vec<&Value> = res.at("data").rows().iter().filter(|s| s.at("leaders").rows().len() > 0).collect();
    sectors.sort_by(|a, b| b.at("total_market_cap").f().unwrap_or(0.0).partial_cmp(&a.at("total_market_cap").f().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    if sectors.is_empty() {
        return String::new();
    }
    let mut h = format!(
        r#"<div class="mx-auto max-w-[1280px] px-4 sm:px-6"><section class="mx-auto flex w-full max-w-[1280px] flex-col gap-2"><div class="flex items-baseline justify-between gap-3"><h2 class="text-[16px] font-bold text-ink">Industries, biggest first</h2><a href="/sectors" class="text-[12.5px] font-semibold text-accent hover:underline">All {}</a></div><div class="flex snap-x snap-mandatory gap-3 overflow-x-auto pb-2 [scrollbar-width:thin]">"#,
        sectors.len()
    );
    for s in sectors {
        let name = if s.at("plain_name").st().is_empty() { s.at("name").st() } else { s.at("plain_name").st() };
        h.push_str(&format!(
            r#"<div class="flex flex-col gap-1 rounded-card border border-line bg-panel p-4 w-[330px] shrink-0 snap-start sm:w-[370px]"><a href="/screener?sec={}" class="lx-tap flex w-fit items-center gap-1 pb-1 text-[14px] font-bold text-ink hover:opacity-75">{}<span class="text-[12px] font-medium text-muted">&middot; {}</span><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class="text-muted"><path d="M9 6l6 6-6 6"/></svg></a>"#,
            enc(s.at("name").st()),
            esc(name),
            s.at("company_count").f().map(|v| format!("{v:.0}")).unwrap_or_default()
        ));
        for (i, r) in s.at("leaders").rows().iter().enumerate() {
            let c = r.at("change_pct").f();
            let chg = match c {
                Some(v) => format!(r#"<span class="block font-semibold {}">{} {:.2}%</span>"#, if v >= 0.0 { "text-up" } else { "text-down" }, arrow(c), v.abs()),
                None => String::new(),
            };
            let val = r.at("avg_value_traded_30d").f().map(|v| rs(Some(v))).unwrap_or_default();
            h.push_str(&format!(
                r#"<a href="/stocks/{s}" class="grid grid-cols-[14px_28px_minmax(0,1fr)_auto_auto] items-center gap-2.5 rounded-control px-1 py-1.5 hover:bg-panel2"><span class="tnum text-[12.5px] text-muted">{n}</span>{mk}<span class="truncate text-[14px] font-semibold text-ink">{s}</span><span class="tnum text-right text-[12px] leading-tight text-muted"><span class="block">Val <span class="text-ink2">{val}</span></span><span class="block">Cap <span class="text-ink2">Rs {cap}</span></span></span><span class="tnum min-w-[64px] text-right text-[12.5px] leading-tight"><span class="block font-semibold text-ink">{p}</span>{chg}</span></a>"#,
                s = esc(r.at("symbol").st()),
                n = i + 1,
                mk = mark(r.at("symbol").st(), i, 28),
                val = esc(&val),
                cap = compact(r.at("market_cap").f()),
                p = price(r.at("price").f())
            ));
        }
        h.push_str("</div>");
    }
    h.push_str("</div></section></div>");
    h
}

/// `/`: the market today.
pub async fn page(RawQuery(q): RawQuery) -> Response {
    if let Some(q) = q {
        for kv in q.split('&') {
            if let Some(v) = kv.strip_prefix("featured=") {
                let sym = v.trim().to_uppercase();
                if !sym.is_empty() && sym.len() <= 12 && sym.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return Redirect::permanent(&format!("/stocks/{sym}")).into_response();
                }
            }
        }
    }
    let (board, cal, sum, sectors, kse_hist, status) = tokio::join!(
        fetch("/v1/market/board?movers=5", 60),
        fetch("/v1/calendar/dividends?days=60&limit=300&past_days=30", 60),
        fetch("/v1/screener?summary=true&limit=1", 60),
        fetch("/v1/sectors/board", 60),
        fetch("/v1/indices/KSE100", 300),
        fetch("/v1/market/status", 60)
    );
    let open = status.as_ref().map(|s| body(s).at("is_open").as_bool().unwrap_or(false)).unwrap_or(false);
    let mut b = String::new();
    b.push_str(&today(board, cal, sum, kse_hist, open).await);
    b.push_str(r#"<div class="lx-wrap" style="margin-top:24px"><section class="lx-card"><h2 class="lx-h2">New to the PSX?</h2><p style="margin:8px 0 0;font-size:14px;line-height:1.7;color:var(--s-ink2);max-width:760px">PSX Lens explains the Pakistan Stock Exchange in plain language. After every session we read the prices from the exchange and say what happened: how the KSE-100 moved, which industries led and lagged, and which companies pay dividends soon. If you are new to investing, these guides cover the basics.</p><nav aria-label="Guides" class="lx-guides">"#);
    for (h, l) in GUIDE_LINKS {
        b.push_str(&format!(r#"<a href="{h}">{l}</a>"#));
    }
    b.push_str(r#"<a href="/learn" class="all">All guides</a></nav></section></div>"#);
    b.push_str(&industry_row(&sectors));
    b.push_str(r#"<div class="mx-auto max-w-[1280px] px-4 pb-6 sm:px-6">"#);
    b.push_str(include_str!("pages/home_ai.html"));
    b.push_str(include_str!("pages/home_words.html"));
    b.push_str("</div>");
    let mut p = Page::new(
        "Pakistan Stock Exchange Live — KSE 100 Today, PSX Gainers and Losers",
        "Pakistan Stock Exchange today: KSE 100, KSE 30, KMI 30 and All Share levels, market breadth, top gainers and losers, and sector performance. Free, updated through the session.",
        "/",
        "/",
        b,
    );
    p.ttl = 60;
    serve(p).await
}
