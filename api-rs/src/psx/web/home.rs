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

fn card_head(title: &str, href: Option<&str>) -> String {
    let chev = r#"<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class="text-muted"><path d="M9 6l6 6-6 6"/></svg>"#;
    match href {
        Some(h) => format!(r#"<a href="{}" class="w-fit hover:opacity-75"><span class="flex items-center gap-1 text-[13px] font-bold text-ink">{}{chev}</span></a>"#, esc(h), esc(title)),
        None => format!(r#"<span class="flex items-center gap-1 text-[13px] font-bold text-ink">{}</span>"#, esc(title)),
    }
}

fn tile(label: &str, href: Option<&str>, inner: &str) -> String {
    let cls = "flex min-w-0 flex-col gap-1.5 rounded-control border border-line bg-bg/60 p-2.5";
    let body = format!(r#"<span class="truncate text-[11px] text-muted">{}</span>{inner}"#, esc(label));
    match href {
        Some(h) => format!(r#"<a href="{}" class="{cls} hover:bg-panel2">{body}</a>"#, esc(h)),
        None => format!(r#"<div class="{cls}">{body}</div>"#),
    }
}

fn mood_dial(score: f64, label: &str) -> String {
    let a = std::f64::consts::PI * (1.0 - score / 100.0);
    let (x, y) = (50.0 + 38.0 * a.cos(), 46.0 - 38.0 * a.sin());
    let seg = |from: f64, to: f64, c: &str| {
        let a1 = std::f64::consts::PI * (1.0 - from);
        let a2 = std::f64::consts::PI * (1.0 - to);
        format!(
            r#"<path d="M{:.1} {:.1} A38 38 0 0 1 {:.1} {:.1}" fill="none" stroke="{c}" stroke-width="6" stroke-linecap="round"/>"#,
            50.0 + 38.0 * a1.cos(),
            46.0 - 38.0 * a1.sin(),
            50.0 + 38.0 * a2.cos(),
            46.0 - 38.0 * a2.sin()
        )
    };
    let t = if score < 45.0 { "bg-down" } else if score <= 55.0 { "bg-[#d99a00]" } else { "bg-up" };
    format!(
        r#"<div class="relative"><svg viewBox="0 0 100 52" class="h-[58px] w-full" role="img" aria-label="Market mood {score:.0} of 100: {l}">{}{}{}{}{}<circle cx="{x:.1}" cy="{y:.1}" r="4.5" fill="var(--color-panel)" stroke="var(--color-ink)" stroke-width="2.5"/></svg><div class="absolute inset-x-0 bottom-0 flex flex-col items-center gap-0.5"><span class="tnum text-[14px] font-extrabold leading-none text-ink">{score:.0}</span><span class="rounded-full px-1.5 py-px text-[9.5px] font-bold text-white {t}">{l}</span></div></div>"#,
        seg(0.02, 0.28, "#d9480f"),
        seg(0.32, 0.46, "#f08c00"),
        seg(0.5, 0.62, "#e8c000"),
        seg(0.66, 0.8, "#82c91e"),
        seg(0.84, 0.98, "#0e8a62"),
        l = esc(label)
    )
}

fn mover_list(rows: &[Value]) -> String {
    let mut s = String::from(r#"<ol class="flex flex-col">"#);
    for (i, r) in rows.iter().enumerate() {
        let sym = r.at("symbol").st();
        let ch = r.at("change_pct").f();
        let name = if r.at("name").st().is_empty() { sym } else { r.at("name").st() };
        s.push_str(&format!(
            r#"<li><a href="/stocks/{sy}" title="{name}" class="grid grid-cols-[12px_minmax(0,1fr)_auto_auto] items-center gap-2 rounded-control px-1 py-1.5 hover:bg-panel2"><span class="tnum text-[12px] text-muted">{n}</span><span class="truncate text-[12.5px] font-semibold text-ink">{sy}</span><span class="tnum whitespace-nowrap text-[12px] text-ink2">{p}</span><span class="tnum whitespace-nowrap text-right text-[12px] font-semibold {t}">{ar}{c:.2}%</span></a></li>"#,
            sy = esc(sym),
            name = esc(name),
            n = i + 1,
            p = price(r.at("price").f()),
            t = tone(ch),
            ar = arrow(ch),
            c = ch.unwrap_or(0.0).abs()
        ));
    }
    s.push_str("</ol>");
    s
}

fn find_index<'a>(board: &'a Value, id: &str) -> Option<&'a Value> {
    board.at("indices").rows().iter().find(|i| i.at("index_id").st() == id)
}

fn int_commas(n: Option<f64>) -> String {
    n.map(|v| grouped(v, 0)).unwrap_or_default()
}

async fn today(board: Option<Arc<Value>>, cal: Option<Arc<Value>>, sum: Option<Arc<Value>>) -> String {
    let Some(board) = board else { return unavailable() };
    let ex = board.at("explain");
    if !ex.is_object() {
        return unavailable();
    }
    let sess = board.at("session");
    let b = board.at("breadth");
    let kse = find_index(&board, "KSE100");
    let kmi = find_index(&board, "KMI30");
    let take = |v: &Value, n: usize| -> Vec<Value> { v.rows().iter().take(n).cloned().collect() };
    let active = take(board.at("movers").at("by_value"), 5);
    let gainers = take(board.at("movers").at("gainers"), 5);
    let losers = take(board.at("movers").at("losers"), 5);
    let others: Vec<&Value> = board.at("indices").rows().iter().filter(|i| i.at("index_id").st() != "KSE100" && i.at("change_pct").f().is_some()).take(12).collect();
    let idx_max = others.iter().filter_map(|i| i.at("change_pct").f()).map(f64::abs).fold(0.01, f64::max);
    let mood = ex.at("mood");
    let summary = sum.as_ref().map(|s| s.at("summary").clone()).unwrap_or(Value::Null);
    let total_cap = summary.at("market_cap").at("total").f();
    let empty = Value::Null;
    let cal_v: &Value = cal.as_deref().unwrap_or(&empty);
    let cs = cal_v.at("summary");
    let just_ex: Vec<&Value> = cal_v.at("just_ex").rows().iter().take(3).collect();
    let recent_paid: Vec<&Value> = cal_v.at("recent").rows().iter().filter(|d| d.at("dps").is_present()).take(4).collect();

    let mut h = String::new();
    h.push_str(&format!(r#"<h1 class="sr-only">PSX today: {} {}</h1>"#, esc(ex.at("headline").st()), esc(ex.at("sentence").st())));
    h.push_str(&format!(
        r#"<section class="mx-auto flex max-w-[1280px] flex-col gap-3 px-4 pt-4 sm:px-6 sm:pt-6"><p class="text-[14px] text-ink3 sm:text-[15px]"><strong class="font-semibold text-ink">Free Pakistan Stock Exchange research, explained in plain words.</strong> Prices are delayed, read after each session.</p>{}<div data-psx-mystocks="1"></div><div class="flex flex-wrap gap-1.5"><a href="/screener?w=pays" class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold text-ink hover:bg-line">Find dividend stocks</a><a href="/portfolio" class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold text-ink hover:bg-line">Track my portfolio</a></div></section>"#,
        search_box()
    ));
    h.push_str(r#"<section class="mx-auto grid max-w-[1280px] grid-cols-1 gap-2.5 px-4 sm:px-6 md:grid-cols-3 pt-4 sm:pt-6">"#);

    // market status
    h.push_str(r#"<div class="flex flex-col gap-3 rounded-card border border-line bg-panel p-3">"#);
    h.push_str(&card_head("Market status", Some("/sectors")));
    h.push_str(r#"<div class="grid grid-cols-2 gap-2">"#);
    let mood_inner = if let Some(sc) = mood.at("score").f() {
        mood_dial(sc, mood.at("label").st())
    } else if b.is_object() {
        let adv = b.at("advancing").f().unwrap_or(0.0);
        let dec = b.at("declining").f().unwrap_or(0.0);
        format!(
            r#"<span class="tnum text-[14px] font-bold text-ink">{:.0}% rose</span><span class="text-[12px] font-semibold {}">{}</span>"#,
            adv / (adv + dec).max(1.0) * 100.0,
            if adv >= dec { "text-up" } else { "text-down" },
            if adv >= dec { "More rose than fell" } else { "More fell than rose" }
        )
    } else {
        r#"<span class="text-[12px] text-muted">&mdash;</span>"#.to_string()
    };
    h.push_str(&tile("Mood", None, &mood_inner));
    let kc = kse.and_then(|k| k.at("change_pct").f());
    let pts = kse.and_then(|k| k.at("change").f()).map(|c| format!(" \u{b7} {} pts", grouped(c.abs(), 0))).unwrap_or_default();
    h.push_str(&tile(
        "KSE-100",
        Some("/indices/KSE100"),
        &format!(
            r#"<span class="tnum whitespace-nowrap text-[14px] font-bold text-ink">{}</span><span class="tnum text-[12px] font-semibold {}">{} {}{}</span>"#,
            int_commas(kse.and_then(|k| k.at("value").f())),
            tone(kc),
            arrow(kc),
            pct(kc),
            esc(&pts)
        ),
    ));
    h.push_str(&tile(
        "Market cap",
        None,
        &format!(
            r#"<span class="tnum whitespace-nowrap text-[14px] font-bold text-ink">{}</span><span class="text-[12px] text-muted">{}</span>"#,
            if total_cap.is_some() { rs(total_cap) } else { String::new() },
            match summary.at("count").f() {
                Some(c) => format!("{c:.0} companies"),
                None => "listed companies".into(),
            }
        ),
    ));
    let mc = kmi.and_then(|k| k.at("change_pct").f());
    h.push_str(&tile(
        "KMI-30 (Shariah)",
        Some("/indices/KMI30"),
        &format!(
            r#"<span class="tnum whitespace-nowrap text-[14px] font-bold text-ink">{}</span><span class="tnum text-[12px] font-semibold {}">{} {}</span>"#,
            int_commas(kmi.and_then(|k| k.at("value").f())),
            tone(mc),
            arrow(mc),
            pct(mc)
        ),
    ));
    h.push_str("</div>");
    if b.is_object() {
        let adv = b.at("advancing").f().unwrap_or(0.0);
        let unch = b.at("unchanged").f().unwrap_or(0.0);
        let dec = b.at("declining").f().unwrap_or(0.0);
        let tot = (adv + unch + dec).max(1.0);
        h.push_str(&format!(
            r#"<div class="flex flex-col gap-1.5 rounded-control border border-line bg-bg/60 p-2.5"><div class="flex items-center justify-between text-[11px]"><span class="text-muted">Breadth, {sd}</span><span class="tnum text-muted">{un:.0} didn't trade</span></div><span class="flex h-[8px] gap-[2px] overflow-hidden rounded-full" role="img" aria-label="{adv:.0} rose, {unch:.0} unchanged, {dec:.0} fell"><span class="rounded-l-full bg-up" style="width:{w1:.2}%"></span><span class="bg-muted3/60" style="width:{w2:.2}%"></span><span class="flex-1 rounded-r-full bg-down"></span></span><div class="tnum flex justify-between text-[12px] font-semibold"><span class="text-up">&#9650; {adv:.0} rose</span><span class="text-muted">{unch:.0} flat</span><span class="text-down">&#9660; {dec:.0} fell</span></div></div>"#,
            sd = esc(if sess.at("date_short").st().is_empty() { "last session" } else { sess.at("date_short").st() }),
            un = b.at("untraded").f().unwrap_or(0.0),
            w1 = adv / tot * 100.0,
            w2 = unch / tot * 100.0
        ));
    }
    h.push_str("</div>");

    // indices
    h.push_str(r#"<div class="flex flex-col gap-2 rounded-card border border-line bg-panel p-3">"#);
    h.push_str(&card_head("Indices", None));
    let aria: Vec<String> = others.iter().map(|i| format!("{} {}", index_name(i.at("index_id").st()), pct(i.at("change_pct").f()))).collect();
    h.push_str(&format!(r#"<div class="relative flex h-[96px] items-stretch gap-[4px] rounded-control border border-line bg-bg/60 px-2.5 py-2" role="img" aria-label="{}"><span class="pointer-events-none absolute inset-x-2.5 top-1/2 h-px bg-muted3/50" aria-hidden="true"></span><span class="tnum pointer-events-none absolute left-1 top-1/2 -translate-y-1/2 text-[8.5px] text-muted" aria-hidden="true">0</span>"#, esc(&aria.join(", "))));
    for i in &others {
        let v = i.at("change_pct").f().unwrap_or(0.0);
        let ht = format!("{:.2}%", (v.abs() / idx_max * 100.0).max(6.0));
        let (top, bot) = if v >= 0.0 { (format!(r#"<span class="w-full rounded-t-[3px] bg-up" style="height:{ht}"></span>"#), String::new()) } else { (String::new(), format!(r#"<span class="w-full rounded-b-[3px] bg-down" style="height:{ht}"></span>"#)) };
        h.push_str(&format!(
            r#"<span title="{}: {}" class="flex flex-1 flex-col"><span class="flex flex-1 items-end">{top}</span><span class="flex flex-1 items-start">{bot}</span></span>"#,
            esc(index_name(i.at("index_id").st())),
            pct(Some(v))
        ));
    }
    h.push_str("</div>");
    h.push_str(&format!(r#"<div class="grid grid-cols-2 gap-2">{}{}</div>"#, tile("Value traded", None, &format!(r#"<span class="tnum whitespace-nowrap text-[14px] font-bold text-ink">{}</span>"#, if b.at("value").is_present() { rs(b.at("value").f()) } else { String::new() })), tile("Volume", None, &format!(r#"<span class="tnum whitespace-nowrap text-[14px] font-bold text-ink">{}</span>"#, compact(b.at("volume").f())))));
    h.push_str(r#"<div class="flex flex-col">"#);
    for id in ["KSE30", "ALLSHR", "BKTI", "OGTI"] {
        if let Some(i) = find_index(&board, id) {
            let c = i.at("change_pct").f();
            h.push_str(&format!(
                r#"<div class="grid grid-cols-[minmax(0,1fr)_auto_58px] items-center gap-2 px-1 py-1"><span class="truncate text-[12px] font-semibold text-ink2">{}</span><span class="tnum text-[12px] text-ink2">{}</span><span class="tnum text-right text-[12px] font-semibold {}">{}{:.2}%</span></div>"#,
                esc(index_name(id)),
                int_commas(i.at("value").f()),
                tone(c),
                arrow(c),
                c.unwrap_or(0.0).abs()
            ));
        }
    }
    h.push_str("</div>");
    let up_n = others.iter().filter(|i| i.at("change_pct").f().unwrap_or(0.0) >= 0.0).count();
    h.push_str(&format!(r#"<span class="mt-auto text-[11px] text-muted">{up_n} of {} indices up &middot; {}</span></div>"#, others.len(), esc(sess.at("date_short").st())));

    // dividends
    h.push_str(r#"<div class="flex flex-col gap-2 rounded-card border border-line bg-panel p-3">"#);
    h.push_str(&card_head("Dividends", Some("/dividends")));
    let tnum_tile = |l: &str, v: String| tile(l, None, &format!(r#"<span class="tnum whitespace-nowrap text-[14px] font-bold text-ink">{v}</span>"#));
    h.push_str(&format!(
        r#"<div class="grid grid-cols-2 gap-2">{}{}</div>"#,
        tnum_tile("Open to buy", format!("{:.0}", cs.at("open_count").f().unwrap_or(0.0))),
        tnum_tile("Ex, 90 days", format!("{:.0}", cs.at("ex_last_90_days").f().unwrap_or(0.0)))
    ));
    if just_ex.is_empty() && !recent_paid.is_empty() {
        h.push_str(r#"<div class="flex flex-col"><span class="pt-1 text-[11px] text-muted">Latest to go ex-dividend</span>"#);
        for x in &recent_paid {
            let dps = x.at("dps");
            let dps_s = dps.f().map(|v| format!("{v}")).unwrap_or_default();
            h.push_str(&format!(
                r#"<a href="/stocks/{s}" class="grid grid-cols-[minmax(0,1fr)_auto_auto] items-center gap-2 rounded-control px-1 py-1.5 hover:bg-panel2"><span class="truncate text-[12.5px] font-semibold text-ink">{s}</span><span class="tnum text-[11px] text-muted">{d}</span><span class="tnum w-[52px] text-right text-[12px] text-ink2">Rs {dps}</span></a>"#,
                s = esc(x.at("symbol").st()),
                d = short_date(x.at("ex_date").st()),
                dps = esc(&dps_s)
            ));
        }
        h.push_str("</div>");
    }
    if !just_ex.is_empty() {
        h.push_str(r#"<div class="flex flex-col"><span class="pt-1 text-[12px] text-muted">Just went ex-dividend</span>"#);
        for x in &just_ex {
            let cd = x.at("cash_dividend").f().map(|v| format!("Rs {v}")).unwrap_or_default();
            let star = if x.at("cash_dividend_source").st() == "implied_from_reference_price" { r#"<sup class="text-muted">*</sup>"# } else { "" };
            h.push_str(&format!(
                r#"<a href="/stocks/{s}" class="flex items-center justify-between gap-2 rounded-control px-1 py-1.5 hover:bg-panel2"><span class="text-[12.5px] font-semibold text-ink">{s}</span><span class="tnum text-[12.5px] text-ink2">{cd}{star}</span></a>"#,
                s = esc(x.at("symbol").st()),
                cd = esc(&cd)
            ));
        }
        h.push_str("</div>");
    }
    if let Some(rt) = cal_v.at("records_through").as_str() {
        let imp = if just_ex.iter().any(|x| x.at("cash_dividend_source").st() == "implied_from_reference_price") { " \u{b7} * from the price drop" } else { "" };
        h.push_str(&format!(r#"<span class="mt-auto text-[12px] text-muted">Records to {}{imp}</span>"#, short_date(rt)));
    }
    h.push_str("</div></section>");

    h.push_str(r#"<section class="mx-auto grid max-w-[1280px] grid-cols-1 gap-2.5 px-4 sm:px-6 md:grid-cols-3 pb-3 pt-2.5">"#);
    for (title, href, rows) in [("Top gainers", "/screener?o=gain&every=1&w=none", &gainers), ("Top losers", "/screener?o=loss&every=1&w=none", &losers), ("Most traded", "/screener?o=value", &active)] {
        h.push_str(&format!(r#"<div class="flex flex-col gap-2 rounded-card border border-line bg-panel p-3">{}{}</div>"#, card_head(title, Some(href)), mover_list(rows)));
    }
    h.push_str("</section>");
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
            r#"<div class="flex flex-col gap-1 rounded-card border border-line bg-panel p-4 w-[330px] shrink-0 snap-start sm:w-[370px]"><a href="/screener?sec={}" class="flex w-fit items-center gap-1 pb-1 text-[14px] font-bold text-ink hover:opacity-75">{}<span class="text-[12px] font-medium text-muted">&middot; {}</span><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class="text-muted"><path d="M9 6l6 6-6 6"/></svg></a>"#,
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
    let (board, cal, sum, sectors) = tokio::join!(
        fetch("/v1/market/board?movers=5", 60),
        fetch("/v1/calendar/dividends?days=60&limit=300&past_days=30", 60),
        fetch("/v1/screener?summary=true&limit=1", 60),
        fetch("/v1/sectors/board", 60)
    );
    let mut b = String::new();
    b.push_str(r#"<section class="mx-auto max-w-[1200px] px-4 pt-5 sm:px-6"><div class="rounded-card bg-panel px-4 py-4 sm:px-5"><p class="text-[14px] leading-relaxed text-ink2">PSX Lens explains the Pakistan Stock Exchange in plain language. After every session we read the prices from the exchange and say what happened: how the KSE-100 moved, which industries led and lagged, and which companies pay dividends soon. If you are new to investing, the guides below cover the basics.</p><nav aria-label="Guides" class="mt-3 flex flex-wrap gap-2">"#);
    for (h, l) in GUIDE_LINKS {
        b.push_str(&format!(r#"<a href="{h}" class="rounded-full bg-panel2 px-3 py-1 text-[12.5px] font-medium text-ink2 hover:text-ink">{l}</a>"#));
    }
    b.push_str(r#"<a href="/learn" class="rounded-full px-3 py-1 text-[12.5px] font-semibold text-accent hover:underline">All guides</a></nav></div></section>"#);
    b.push_str(&today(board, cal, sum).await);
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
