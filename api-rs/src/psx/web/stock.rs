//! Stock pages: the company page, its dividend record and the embeddable price card.

use super::*;
use axum::extract::{Path, Query};
use axum::response::Redirect;

fn fact(label: &str, value: &str, note: &str) -> String {
    format!(
        r#"<div class="flex min-w-0 flex-col gap-1 bg-panel px-3.5 py-3 sm:gap-1.5 sm:px-4 sm:py-3.5"><span class="eyebrow">{}</span><span class="tnum break-words text-[14px] leading-tight text-ink sm:text-[17px]">{}</span>{}</div>"#,
        esc(label),
        esc(value),
        if note.is_empty() { String::new() } else { format!(r#"<span class="text-[11px] leading-snug text-muted3">{}</span>"#, esc(note)) }
    )
}

fn fact_grid(cols: u8, inner: &str) -> String {
    let c = match cols { 2 => "sm:grid-cols-2", 3 => "sm:grid-cols-3", _ => "sm:grid-cols-4" };
    format!(r#"<div class="grid grid-cols-2 gap-px overflow-hidden rounded-xl bg-line {c}">{inner}</div>"#)
}

fn section_head(title: &str, tag: &str, q: &str) -> String {
    format!(
        r#"<div class="flex flex-col gap-1.5 pb-1 sm:pb-3.5"><div class="flex flex-wrap items-center gap-2.5"><h2 class="text-[16px] font-semibold tracking-[-0.01em] text-ink">{}</h2>{}</div><p class="hidden max-w-[70ch] text-[12.5px] leading-relaxed text-muted sm:block">{}</p></div>"#,
        esc(title),
        if tag.is_empty() { String::new() } else { format!(r#"<span class="tnum inline-flex shrink-0 items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:var(--color-muted);background:color-mix(in srgb, var(--color-muted) 14%, transparent)">{}</span>"#, esc(tag)) },
        esc(q)
    )
}

pub(super) fn panel(title: &str, hint: &str, inner: &str) -> String {
    format!(
        r#"<section class="overflow-hidden rounded-xl bg-panel"><header class="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 pb-2 pt-4 sm:gap-y-2 sm:px-5 sm:pb-3 sm:pt-5"><h2 class="text-[16px] font-semibold tracking-[-0.02em] text-ink">{}</h2>{}</header>{inner}</section>"#,
        esc(title),
        if hint.is_empty() { String::new() } else { format!(r#"<span class="tnum text-[12px] text-muted2">{}</span>"#, esc(hint)) }
    )
}

fn caveat(t: &str) -> String {
    format!(r#"<p class="flex items-start gap-2.5 rounded-2xl bg-warn/[0.07] px-4 py-3 text-[12.5px] leading-relaxed text-ink2"><span class="mt-[6px] h-[7px] w-[7px] shrink-0 rounded-full bg-warn"></span><span>{t}</span></p>"#)
}

fn shares(n: Option<f64>) -> String {
    match n {
        None => String::new(),
        Some(v) if v >= 1e9 => format!("{:.2} billion", v / 1e9),
        Some(v) if v >= 1e6 => format!("{:.1} million", v / 1e6),
        Some(v) => grouped(v, 0),
    }
}

fn as_pct(v: Option<f64>) -> Option<f64> {
    v.map(|x| if x.abs() <= 1.0 { x * 100.0 } else { x })
}

fn bars_of(r: &Value) -> Vec<f64> {
    let raw = if r.at("prices").is_array() { r.at("prices") } else if r.at("data").is_array() { r.at("data") } else if r.at("data").at("data").is_array() { r.at("data").at("data") } else { r.at("data").at("prices") };
    let mut v: Vec<(String, f64)> = raw.rows().iter().filter_map(|x| Some((x.at("date").as_str().or(x.at("trade_date").as_str())?.to_string(), x.at("close").f()?))).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.into_iter().map(|x| x.1).collect()
}

/// `/stocks/{symbol}`.
pub async fn page(Path(raw): Path<String>, Query(q): Query<HashMap<String, String>>) -> Response {
    let symbol = raw.to_uppercase();
    if !symbol.chars().all(|c| c.is_ascii_alphanumeric()) || symbol.is_empty() || symbol.len() > 16 {
        return not_found().await;
    }
    let range = q.get("range").map(String::as_str).filter(|r| ["1M", "3M", "6M", "YTD", "1Y", "5Y"].contains(r)).unwrap_or("1Y").to_string();
    let sp = format!("/v1/stocks/{symbol}");
    let pp = format!("/v1/prices/{symbol}?range={range}&limit=2000");
    let tp = format!("/v1/stocks/{symbol}/technicals");
    let lp = format!("/v1/prices/{symbol}?range=5Y&limit=2000");
    let (sr, pr, tr, lr) = tokio::join!(fetch(&sp, 60), fetch(&pp, 60), fetch(&tp, 300), fetch(&lp, 300));
    let empty = Value::Null;
    let r: &Value = sr.as_ref().map(|s| body(s)).unwrap_or(&empty);
    let d = r.at("derived");
    let co = r.at("company");
    let qt = r.at("quote");
    let div = r.at("dividends");
    let ratios = r.at("ratios");
    let rel = r.at("sector_relative");
    let price_v = qt.at("price").f().or(qt.at("ldcp").f());
    let bars = pr.as_ref().map(|p| bars_of(p)).unwrap_or_default();
    let history: &[Value] = if div.at("history").is_array() { div.at("history").rows() } else { div.at("data").rows() };
    if price_v.is_none() && bars.is_empty() && history.is_empty() {
        let hit = fetch(&format!("/v1/search?q={}&limit=1", enc(&symbol)), 60).await;
        if let Some(h) = hit.as_ref().and_then(|h| h.at("data").rows().first().cloned()) {
            if h.at("symbol").st() != symbol && h.at("known_as").rows().iter().any(|k| k.st() == symbol) {
                return Redirect::permanent(&format!("/stocks/{}", h.at("symbol").st())).into_response();
            }
        }
        let b = format!(
            r#"<div class="mx-auto max-w-[720px] px-5 py-10"><section class="overflow-hidden rounded-xl bg-panel"><div class="flex flex-col items-start gap-3 px-5 py-8"><span class="tnum inline-flex items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:var(--color-down);background:color-mix(in srgb, var(--color-down) 14%, transparent)">404 &middot; unknown symbol</span><span class="text-[15px] font-semibold text-ink">Nothing listed as &ldquo;{}&rdquo;</span><span class="max-w-[46ch] text-[12.5px] leading-relaxed text-muted">PSX tickers are short and exact. Search by ticker or company name instead, or find the company from the screener.</span><div class="flex flex-wrap gap-2 pt-1"><a href="/screener" class="rounded-full bg-accent px-4 py-2.5 text-[12.5px] font-semibold text-onaccent transition-colors hover:bg-accentdeep">Find stocks</a></div></div><div class="px-5 pb-6">{}</div></section></div>"#,
            esc(&symbol),
            search_box()
        );
        let mut p = Page::new(&titled(&format!("{symbol} Share Price Today \u{2014} Pakistan Stock Exchange")), &format!("{symbol} on the Pakistan Stock Exchange (PSX)."), &format!("/stocks/{symbol}"), "/screener", b);
        p.noindex = true;
        p.status = StatusCode::NOT_FOUND;
        return serve(p).await;
    }
    let name = if co.at("name").st().is_empty() { symbol.clone() } else { co.at("name").st().to_string() };
    let sector_name = if co.at("sector_name").st().is_empty() { co.at("sector").at("name").st() } else { co.at("sector_name").st() };
    let sector_id = co.at("sector").at("id").st();
    let profile = co.at("profile");
    let change_pct = qt.at("change_pct").f();
    let known_as: Vec<&str> = co.at("known_as").rows().iter().map(|k| k.st()).collect();
    let mut b = String::from(r#"<div class="lx-wrap" style="display:flex;flex-direction:column;gap:24px;padding-top:24px">"#);

    // top: name, price, chart, four facts, answers, actions
    b.push_str(r#"<section class="lx-card" style="display:flex;flex-direction:column;gap:20px">"#);
    let mut chips = String::new();
    if !sector_name.is_empty() {
        let href = if sector_id.is_empty() { "/sectors".to_string() } else { format!("/sectors/{}", enc(sector_id)) };
        chips.push_str(&format!(r#"<a href="{}" class="lx-pill">{}</a>"#, esc(&href), esc(&super::titled_case(sector_name))));
    }
    if co.at("kse100").as_bool() == Some(true) || co.at("inside_kse100").as_bool() == Some(true) {
        chips.push_str(r#"<a href="/indices/KSE100" class="lx-pill">KSE-100</a>"#);
    }
    if co.at("index_memberships").rows().iter().any(|m| m.st() == "KMIALLSHR") {
        chips.push_str(r#"<a href="/indices/KMI30" class="lx-pill on">Shariah</a>"#);
    }
    b.push_str(&format!(
        r#"<div style="display:flex;gap:14px;align-items:center">{m}<div style="min-width:0"><h1 style="margin:0;font-size:20px;font-weight:700;line-height:1.3;color:var(--s-ink)">{s} <span style="color:var(--s-muted2);font-weight:600">{n}</span></h1><div style="display:flex;flex-wrap:wrap;gap:6px;margin-top:6px">{chips}</div></div></div>"#,
        m = mark(&symbol, 0, 48),
        s = esc(&symbol),
        n = esc(&name)
    ));
    let stamp = qt.at("timestamp_pkt").as_str().map(|t| format!("Delayed \u{b7} {} PKT", t.get(..16).unwrap_or(t).replace('T', " "))).unwrap_or_else(|| "From the last session".into());
    b.push_str(&format!(
        r#"<div><div class="lx-big lx-num" style="margin-top:0">{}</div><div class="lx-chg"><span class="lx-num {}">{} &nbsp;{}</span><small>{}</small></div></div>"#,
        price_v.map(|p| format!("Rs {}", price(Some(p)))).unwrap_or_default(),
        lx_tone(change_pct),
        qt.at("change").f().map(|v| format!("{}{}", if v > 0.0 { "+" } else if v < 0.0 { "-" } else { "" }, price(Some(v.abs())))).unwrap_or_default(),
        pct(change_pct),
        esc(&stamp)
    ));
    if !known_as.is_empty() {
        b.push_str(&format!(r#"<p class="lx-label" style="margin:-8px 0 0">Also known as {}.</p>"#, esc(&known_as.join(", "))));
    }
    if qt.at("corporate_action").at("ex_dividend").as_bool() == Some(true) {
        let cd = qt.at("corporate_action").at("cash_dividend").f();
        b.push_str(&format!(
            r#"<p class="rounded-card bg-warn/10 px-4 py-3 text-[13px] leading-relaxed text-ink2"><strong>Went ex-dividend.</strong> {}{}</p>"#,
            match cd { Some(c) => format!("New buyers no longer get the latest Rs {c} per share, which is why the price dropped by about that much. It is not bad news."), None => "New buyers no longer get the latest dividend.".into() },
            if qt.at("corporate_action").at("cash_dividend_source").st() == "implied_from_reference_price" { " The amount is worked out from the price drop until PSX publishes it." } else { "" }
        ));
    }
    // chart
    let wc = pr.as_ref().and_then(|p| p.at("window").at("change_pct").f());
    b.push_str(r#"<div><div class="lx-head"><div class="lx-seg" role="group" aria-label="Chart range">"#);
    for rg in ["1M", "3M", "6M", "YTD", "1Y", "5Y"] {
        let on = rg == range;
        b.push_str(&format!(
            r#"<a href="/stocks/{}?range={rg}"{} style="min-height:36px;padding:0 12px;border-radius:9px;display:flex;align-items:center;font-size:13px;font-weight:600;{}">{rg}</a>"#,
            esc(&symbol),
            if on { r#" aria-current="true""# } else { "" },
            if on { "background:var(--s-panel);color:var(--s-ink);box-shadow:0 1px 3px rgb(0 0 0/.08)" } else { "color:var(--s-muted2)" }
        ));
    }
    b.push_str(&format!(r#"</div>{}</div>{}</div>"#, wc.map(|c| format!(r#"<span class="lx-num {}" style="font-size:14px;font-weight:700">{} over {range}</span>"#, lx_tone(Some(c)), pct(Some(c)))).unwrap_or_default(), price_chart(pr.as_deref(), lr.as_deref())));
    b.push_str("</section>");

    // actions: a bar in thumb reach on phones, a row on computers
    b.push_str(&format!(
        r#"<div class="lx-actions"><span class="lx-wide">{share}</span><a href="/compare?symbols={s}" class="lx-btn2">Compare</a><button type="button" data-watch="{s}" class="lx-btn2" style="border:0;font:inherit;font-weight:600;cursor:pointer">&#9734; Watch</button><a href="/stocks/{s}/dividends" class="lx-btn2 lx-wide">Dividends</a><a href="/portfolio" class="lx-btn">Add to portfolio</a></div>"#,
        share = lists_share(&symbol, price_v, change_pct, d.at("answers").at("pays").at("answer").st()),
        s = esc(&symbol)
    ));
    // four facts
    let yield_pct = div.at("trailing_yield_pct").f().or(as_pct(ratios.at("dividend_yield").f()));
    let sector_short = if sector_name.is_empty() { "Sector".to_string() } else { super::titled_case(sector_name) };
    let mut f = String::from(r#"<section class="lx-facts" aria-label="Key figures">"#);
    f.push_str(&format!(r#"<div class="lx-fact"><span class="lx-label">P/E</span><b class="lx-num">{}</b><small>{}</small></div>"#, { let p = pe(ratios.at("pe").f()); if p.is_empty() { "No profit".to_string() } else { p } }, rel.at("sector_median_pe").f().map(|v| format!("{sector_short}: {}", pe(Some(v)))).unwrap_or_default()));
    f.push_str(&format!(r#"<div class="lx-fact"><span class="lx-label">Dividend yield</span><b class="lx-num">{}</b><small>{}</small></div>"#, yield_pct.map(|v| format!("{v:.1}%")).unwrap_or_else(|| "None".into()), rel.at("sector_median_dividend_yield").f().map(|v| format!("{sector_short}: {:.1}%", v * 100.0)).unwrap_or_default()));
    f.push_str(&format!(r#"<div class="lx-fact"><span class="lx-label">Market cap</span><b class="lx-num">{}</b><small>Whole company</small></div>"#, rs(d.at("market_cap").f())));
    let (lo, hi) = (d.at("week_52").at("low").f(), d.at("week_52").at("high").f());
    if lo.is_some() && hi.is_some() {
        let pos = d.at("week_52").at("position_pct").f().unwrap_or(0.0).clamp(0.0, 100.0);
        f.push_str(&format!(r#"<div class="lx-fact"><span class="lx-label">52-week range</span><span class="lx-range" role="img" aria-label="{pos:.0}% of the way from the 52-week low to the high"><s style="width:{pos:.0}%"></s><i style="left:{pos:.0}%"></i></span><small class="lx-num" style="display:flex;justify-content:space-between;margin-top:10px"><span>{}</span><span>{}</span></small></div>"#, price(lo), price(hi)));
    }
    f.push_str("</section>");
    b.push_str(&f);

    // verdict and the four questions
    let v = d.at("verdict");
    let answers: Vec<&Value> = d.at("answers").as_object().map(|a| a.values().filter(|x| !x.at("question").st().is_empty()).collect()).unwrap_or_default();
    if v.is_object() || !answers.is_empty() {
        b.push_str(r#"<section class="lx-card"><h2 class="lx-h2">In short</h2><div class="lx-rows">"#);
        if v.is_object() {
            b.push_str(&format!(r#"<div style="padding:12px 0;border-bottom:1px solid var(--s-linesoft)"><span class="lx-label" style="color:var(--s-accent);font-weight:600">{}</span><p style="margin:4px 0 0;font-size:15px;font-weight:700;line-height:1.5">{}</p>{}</div>"#, esc(v.at("label").st()), esc(v.at("headline").st()), if v.at("detail").st().is_empty() { String::new() } else { format!(r#"<p class="lx-label" style="margin:4px 0 0;line-height:1.5">{}</p>"#, esc(v.at("detail").st())) }));
        }
        b.push_str(r#"<div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:0 24px">"#);
        for x in &answers {
            b.push_str(&format!(r#"<div style="padding:14px 0;border-bottom:1px solid var(--s-linesoft)"><span class="lx-label">{}</span><p style="margin:4px 0 0;font-size:14.5px;font-weight:700;line-height:1.5">{}</p>{}</div>"#, esc(x.at("question").st()), esc(x.at("answer").st()), if x.at("note").st().is_empty() { String::new() } else { format!(r#"<p class="lx-label" style="margin:4px 0 0;line-height:1.5">{}</p>"#, esc(x.at("note").st())) }));
        }
        b.push_str("</div></div></section>");
    }
    if let Some(s) = d.at("summary").as_str() {
        b.push_str(&format!(r#"<p style="margin:0;font-size:14px;line-height:1.7;color:var(--s-ink3)">{}</p>"#, esc(s)));
    }
    if !r.at("overview").rows().is_empty() {
        b.push_str(&format!(r#"<section class="lx-card" style="font-size:14.5px;line-height:1.7;color:var(--s-ink2)"><h2 class="lx-h2">{} in plain words</h2>"#, esc(&symbol)));
        for l in r.at("overview").rows() {
            b.push_str(&format!(r#"<p style="margin:12px 0 0">{}</p>"#, esc(l.st())));
        }
        b.push_str(r#"<p class="lx-label" style="margin-top:12px">Written by PSX Lens from the latest figures. It describes the numbers; it is not investment advice.</p></section>"#);
    }
    if let Some(l) = &lr {
        b.push_str(&super::charts::stock_charts(&symbol, &super::charts::parse_bars(l)));
    }

    // key figures
    let mut g = String::new();
    g.push_str(&fact("Market cap", &rs(d.at("market_cap").f()), ""));
    g.push_str(&fact("P/E (trailing)", &pe(ratios.at("pe").f()), "Price over the last 12 months' earnings"));
    g.push_str(&fact("Dividend yield", &yld(yield_pct), "Last 12 months' cash dividends over the price"));
    g.push_str(&fact("Payout ratio", &yld(as_pct(ratios.at("payout_ratio").f())), "Share of profit paid out"));
    g.push_str(&fact("EPS growth", &d.at("eps_growth_pct").f().map(|v| pct(Some(v))).unwrap_or_default(), "Latest fiscal year"));
    g.push_str(&fact("Price CAGR, 5y", &d.at("price_cagr_5y_pct").f().map(|v| pct(Some(v))).unwrap_or_default(), "Not adjusted for bonus or rights"));
    g.push_str(&fact("Dividend growth, 5y", &yld(as_pct(div.at("five_year_dividend_growth").f().or(ratios.at("dividend_growth_5y").f()))), ""));
    g.push_str(&fact("Sector median P/E", &pe(rel.at("sector_median_pe").f()), ""));
    b.push_str(&format!(r#"<section class="flex flex-col gap-4">{}{}</section>"#, section_head("Key figures", "Valuation", "What the share costs against what the company earns and pays."), fact_grid(4, &g)));

    // about
    let people: Vec<(String, String)> = profile.at("people").rows().iter().filter_map(|p| {
        let (n, t) = if p.is_array() { (p.idx(0).st().to_string(), p.idx(1).st().to_string()) } else { (p.at("name").st().to_string(), p.at("title").st().to_string()) };
        if n.is_empty() { None } else { Some((n, t)) }
    }).collect();
    let chief = people.iter().find(|p| { let l = p.1.to_lowercase(); l.contains("chief executive") || l.contains("ceo") || l.contains("managing director") }).or(people.first());
    b.push_str(&format!(r#"<section class="flex flex-col gap-4">{}"#, section_head(&format!("About {name}"), "Company", "What the business does, who runs it, and the share facts that sit behind the price.")));
    if let Some(desc) = profile.at("description").as_str() {
        b.push_str(&format!(r#"<section class="rounded-hero bg-panel px-6 py-6 sm:px-7"><p class="max-w-[95ch] text-[14px] leading-relaxed text-ink3">{}</p></section>"#, esc(desc)));
    }
    let mut g = String::new();
    g.push_str(&fact("Chief executive", chief.map(|c| c.0.as_str()).unwrap_or("Not published"), chief.map(|c| c.1.as_str()).unwrap_or("Not published by PSX for this company")));
    let site = profile.at("website").st();
    g.push_str(&if site.is_empty() { fact("Website", "", "") } else { format!(r#"<div class="flex min-w-0 flex-col gap-1 bg-panel px-3.5 py-3 sm:gap-1.5 sm:px-4 sm:py-3.5"><span class="eyebrow">Website</span><a href="{}" target="_blank" rel="noreferrer noopener" style="overflow-wrap:anywhere" class="text-[13px] text-accent hover:underline sm:text-[14px]">{}</a></div>"#, esc(&if site.starts_with("http") { site.to_string() } else { format!("https://{site}") }), esc(site)) });
    g.push_str(&fact("Face value (par)", &co.at("par_value").f().map(|v| format!("Rs {v:.2}")).unwrap_or_default(), "Per share, set at listing"));
    g.push_str(&fact("Fiscal year end", profile.at("fiscal_year_end").st(), ""));
    let sh = d.at("shares_outstanding").f();
    g.push_str(&fact("Outstanding shares", &shares(sh), &sh.map(|s| format!("{} shares total", grouped(s, 0))).unwrap_or_default()));
    g.push_str(&fact("Free float", &shares(co.at("free_float").at("value").f().or(co.at("free_float").f())), "Shares actually available to trade"));
    g.push_str(&fact("Audited by", profile.at("auditor").st(), ""));
    g.push_str(&fact("Registrar", profile.at("registrar").st().split(',').next().unwrap_or(""), ""));
    b.push_str(&fact_grid(4, &g));
    let beta = d.at("beta");
    if beta.is_object() {
        let lab = beta.at("label").st();
        let lab = lab.get(..1).map(|f| format!("{}{}", f.to_uppercase(), &lab[1..])).unwrap_or_default();
        let rel_l = match beta.at("reliability").st() { "good" => "Good", "fair" => "Fair", _ => "Weak" };
        let mut g = fact("Beta (1 year)", &num(beta.at("value").f(), 2), &format!("{lab}: 1 moves with the KSE-100, above 1 swings harder, below 1 is steadier."));
        g.push_str(&fact("How reliable", rel_l, &format!("The KSE-100 explains {:.0}% of this share's daily moves, over {} trading days.", beta.at("r2").f().unwrap_or(0.0) * 100.0, n0(beta.at("observations")))));
        b.push_str(&fact_grid(2, &g));
    }
    b.push_str("</section>");

    // peers
    let peers = r.at("peers").rows();
    if !peers.is_empty() {
        let mut t = String::from(r#"<div class="overflow-x-auto"><table class="w-full border-collapse"><thead><tr class="eyebrow border-b border-linesoft"><th class="px-4 py-2.5 text-left">Stock</th><th class="hidden px-4 py-2.5 text-left sm:table-cell">Company</th><th class="px-4 py-2.5 text-right">Price</th><th class="px-4 py-2.5 text-right">P/E</th></tr></thead><tbody>"#);
        t.push_str(&format!(r#"<tr class="border-b border-linesoft bg-panel2"><td class="px-4 py-2.5"><span class="tnum text-[12.5px] font-semibold text-ink">{}</span><span class="ml-2 text-[11px] text-muted3">this stock</span></td><td class="hidden max-w-[220px] truncate px-4 py-2.5 text-[12px] text-muted sm:table-cell">{}</td><td class="tnum px-4 py-2.5 text-right text-[12.5px] text-ink">{}</td><td class="tnum px-4 py-2.5 text-right text-[12.5px] text-ink">{}</td></tr>"#, esc(&symbol), esc(&name), price(price_v), pe(ratios.at("pe").f())));
        for p in peers.iter().take(6) {
            t.push_str(&format!(r#"<tr class="border-b border-linesoft/60 last:border-0"><td class="px-4 py-2.5"><a href="/stocks/{s}" class="tnum text-[12.5px] text-accent hover:underline">{s}</a></td><td class="hidden max-w-[220px] truncate px-4 py-2.5 text-[12px] text-muted sm:table-cell">{n}</td><td class="tnum px-4 py-2.5 text-right text-[12.5px] text-ink">{p}</td><td class="tnum px-4 py-2.5 text-right text-[12.5px] text-ink">{pe}</td></tr>"#, s = esc(p.at("symbol").st()), n = esc(p.at("name").st()), p = price(p.at("price").f()), pe = pe(p.at("pe_ttm").f())));
        }
        t.push_str("</tbody></table></div>");
        if rel.at("sector_median_pe").f().is_some() {
            t.push_str(&format!(r#"<p class="tnum border-t border-linesoft px-4 py-2.5 text-[12px] text-muted3">Sector median P/E {:.2}&times; across {} companies</p>"#, rel.at("sector_median_pe").f().unwrap_or(0.0), n0(rel.at("peers_in_median"))));
        }
        b.push_str(&panel("Peer comparison", &if sector_name.is_empty() { String::new() } else { format!("sector \u{2014} {sector_name}") }, &t));
    }

    // technicals
    if let Some(t) = &tr {
        b.push_str(&super::technicals::panel(body(t)));
    }

    // financials
    let annuals = d.at("annuals").rows();
    if !annuals.is_empty() {
        let mut t = String::from(r#"<div class="overflow-x-auto"><table class="w-full min-w-[480px] border-collapse"><thead><tr class="eyebrow border-b border-linesoft"><th class="px-4 py-2.5 text-left">Year</th><th class="px-4 py-2.5 text-right">Revenue</th><th class="px-4 py-2.5 text-right">Profit after tax</th><th class="px-4 py-2.5 text-right">EPS</th><th class="px-4 py-2.5 text-right">Margin</th></tr></thead><tbody>"#);
        for a in annuals {
            let rv = a.at("revenue").f();
            let np = a.at("net_profit").f();
            t.push_str(&format!(r#"<tr class="border-b border-linesoft/60 last:border-0"><td class="tnum px-4 py-2 text-[12px] text-ink3">{}</td><td class="tnum px-4 py-2 text-right text-[12px] text-ink">{}</td><td class="tnum px-4 py-2 text-right text-[12px] text-ink">{}</td><td class="tnum px-4 py-2 text-right text-[12px] text-ink">{}</td><td class="tnum px-4 py-2 text-right text-[12px] text-muted">{}</td></tr>"#, esc(&a.at("period").as_str().map(String::from).unwrap_or_else(|| n0(a.at("period")))), rv.map(|v| rs(Some(v * 1e6))).unwrap_or_default(), np.map(|v| rs(Some(v * 1e6))).unwrap_or_default(), num(a.at("eps").f(), 2), yld(a.at("net_margin").f())));
        }
        t.push_str("</tbody></table></div>");
        b.push_str(&panel("Annual financials", "income statement, PSX company page", &t));
    }

    // dividends
    let mut t = String::new();
    if history.is_empty() {
        t.push_str(r#"<p class="px-4 py-3.5 text-[12.5px] text-muted3">No payouts on record.</p>"#);
    } else {
        t.push_str(r#"<div class="overflow-x-auto"><table class="w-full min-w-[560px] border-collapse"><thead><tr class="eyebrow border-b border-linesoft"><th class="px-4 py-2.5 text-left">Announced</th><th class="px-4 py-2.5 text-left">Dividend</th><th class="px-4 py-2.5 text-right">DPS</th><th class="px-4 py-2.5 text-right">Book closure</th></tr></thead><tbody>"#);
        for h in history.iter().take(10) {
            let kind = match h.at("percent").f() { Some(p) => format!("{p}% of face value"), None => if h.at("type").st().is_empty() { "cash".into() } else { h.at("type").st().to_string() } };
            let bc = if h.at("book_closure_from").is_present() && h.at("book_closure_to").is_present() { format!("{} to {}", h.at("book_closure_from").st(), h.at("book_closure_to").st()) } else { h.at("ex_date").st().to_string() };
            t.push_str(&format!(r#"<tr class="border-b border-linesoft/60 last:border-0"><td class="tnum px-4 py-2 text-[12px] text-ink3">{}</td><td class="px-4 py-2 text-[12px] text-muted">{}{}{}</td><td class="tnum px-4 py-2 text-right text-[12px] text-ink">{}</td><td class="tnum px-4 py-2 text-right text-[12px] text-muted">{}</td></tr>"#, esc(h.at("announced_date").st()), esc(&kind), if h.at("period").st().is_empty() { String::new() } else { format!(" &middot; {}", esc(h.at("period").st())) }, if h.at("is_special").as_bool() == Some(true) { r#"<span class="ml-1.5 text-warn">special</span>"# } else { "" }, h.at("dps").f().map(|v| format!("Rs {v}")).unwrap_or_default(), esc(&bc)));
        }
        t.push_str(&format!(r#"</tbody></table></div><p class="px-4 py-3 text-[12.5px]"><a href="/stocks/{}/dividends" class="font-semibold text-accent">Full dividend record</a></p>"#, esc(&symbol)));
    }
    b.push_str(&panel("Every dividend we have on record", "", &t));

    // filings
    let filings_v = r.at("announcements");
    let filings = if filings_v.is_array() { filings_v.rows() } else { filings_v.at("data").rows() };
    if !filings.is_empty() {
        let mut t = String::new();
        for f in filings.iter().take(8) {
            let date = f.at("date").as_str().or(f.at("announcement_date").as_str()).or(f.at("published_at").as_str()).unwrap_or("");
            let url = f.at("document_url").as_str().or(f.at("doc_url").as_str());
            let title_html = match url { Some(u) => format!(r#"<a href="{}" target="_blank" rel="noopener noreferrer" class="lx-tapl order-last basis-full text-[12.5px] leading-snug text-accent hover:underline sm:order-none sm:flex-1 sm:basis-0">{} <span class="text-muted3">PDF &#8599;</span></a>"#, esc(u), esc(f.at("title").st())), None => format!(r#"<span class="lx-tapl order-last basis-full text-[12.5px] leading-snug text-ink3 sm:order-none sm:flex-1 sm:basis-0">{}</span>"#, esc(f.at("title").st())) };
            t.push_str(&format!(r#"<div class="flex flex-wrap items-baseline gap-x-3 gap-y-1 border-b border-linesoft px-4 py-2.5 last:border-0"><span class="tnum shrink-0 text-[11px] text-muted3 sm:w-[92px]">{}</span>{title_html}</div>"#, esc(date.get(..10).unwrap_or(date))));
        }
        b.push_str(&panel("Recent filings", "as published to PSX", &t));
    }
    b.push_str(r#"<div class="flex flex-col gap-2">"#);
    b.push_str(&caveat("The price line is <strong>close-only and unadjusted</strong>. PSX's end-of-day feed carries no intraday high or low, and a bonus issue or split leaves a step in the series that is not a fall."));
    b.push_str(&caveat("A blank figure means <strong>not known</strong>, never zero. Ratios are computed by PSX Lens from the exchange's published statements, not published by the exchange itself."));
    b.push_str(&format!(r#"<div class="flex flex-col gap-2 rounded-xl bg-panel p-5"><span class="eyebrow" style="color:var(--color-warn)">Source trail</span><span class="text-[12px] leading-relaxed text-muted">Quote from the PSX market summary &middot; company profile, income statement and payout record from the PSX company page and announcements &middot; sector medians computed across {} listed peers.</span></div></div></div>"#, rel.at("peers_in_median").f().map(|v| format!("{v:.0}")).unwrap_or_else(|| "all".into())));

    // metadata
    let move_s = price_v.map(|p| format!("Rs {}{}", price(Some(p)), change_pct.map(|c| format!(" ({}{:.2}%)", if c > 0.0 { "+" } else { "" }, c)).unwrap_or_default()));
    let tag = if known_as.is_empty() { symbol.clone() } else { format!("{symbol} ({})", known_as[0]) };
    let title = match (&move_s, co.at("name").st()) {
        (Some(m), n) => format!("{tag} Share Price Today {m} \u{2014} {}", if n.is_empty() { "PSX" } else { n }),
        (None, n) if !n.is_empty() => format!("{tag} Share Price Today \u{2014} {n}"),
        _ => format!("{tag} Share Price Today \u{2014} Pakistan Stock Exchange"),
    };
    let desc = [
        Some(match &move_s { Some(m) => format!("{symbol} share price today on the Pakistan Stock Exchange (PSX): {m}."), None => format!("{symbol} on the Pakistan Stock Exchange (PSX).") }),
        if co.at("name").st().is_empty() { None } else { Some(format!("{}{}.", co.at("name").st(), if sector_name.is_empty() { String::new() } else { format!(", {sector_name}") })) },
        if known_as.is_empty() { None } else { Some(format!("Also known as {}.", known_as.join(", "))) },
        Some("Daily PSX closing price, dividend history and eligibility dates, P/E and valuation, annual financials, peer comparison and technicals. Free, no sign-up.".to_string()),
    ].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let mut ld_graph = vec![serde_json::json!({"@type": "Corporation", "name": name, "tickerSymbol": symbol, "industry": sector_name})];
    if let Some(p) = price_v {
        ld_graph.push(serde_json::json!({"@type": "Dataset", "name": format!("{symbol} share price and financials"), "description": format!("Delayed Pakistan Stock Exchange quote and fundamentals for {name}."), "creator": {"@type": "Organization", "name": "PSX Lens", "url": SITE}, "license": format!("{SITE}/license"), "isAccessibleForFree": true, "variableMeasured": [{"@type": "PropertyValue", "name": "Share price", "value": p, "unitCode": "PKR"}]}));
    }
    let qa: Vec<Value> = d.at("answers").as_object().map(|o| o.values().filter(|x| !x.at("question").st().is_empty() && !x.at("answer").st().is_empty()).map(|x| serde_json::json!({"@type": "Question", "name": format!("{symbol}: {}", x.at("question").st()), "acceptedAnswer": {"@type": "Answer", "text": format!("{} {}", x.at("answer").st(), x.at("note").st()).trim()}})).collect()).unwrap_or_default();
    if !qa.is_empty() {
        ld_graph.push(serde_json::json!({"@type": "FAQPage", "mainEntity": qa}));
    }
    ld_graph.push(serde_json::json!({"@type": "BreadcrumbList", "itemListElement": [{"@type": "ListItem", "position": 1, "name": "Market", "item": format!("{SITE}/")}, {"@type": "ListItem", "position": 2, "name": symbol, "item": format!("{SITE}/stocks/{symbol}")}]}));
    let mut p = Page::new(&titled(&title), &desc, &format!("/stocks/{symbol}"), "/screener", b);
    p.og_title = Some(format!("{title} | PSX Lens"));
    p.og_image = Some(format!("/stocks/{symbol}/opengraph-image.png"));
    p.head = json_ld(&serde_json::json!({"@context": "https://schema.org", "@graph": ld_graph}));
    p.noindex = price_v.is_none();
    p.ttl = 120;
    serve(p).await
}

/// The price line for the chosen range, with its 50-day average (worked out over the long history so it is warm at the left edge).
fn price_chart(window: Option<&Value>, long: Option<&Value>) -> String {
    use super::charts::{Area, Unit, area_plot, parse_bars, sma};
    let wb = window.map(parse_bars).unwrap_or_default();
    if wb.len() < 2 {
        return r#"<div class="flex h-[200px] items-center justify-center rounded-hero bg-panel2 text-[13px] text-muted2 sm:h-[280px]">No price history in this window</div>"#.to_string();
    }
    let lb = long.map(parse_bars).unwrap_or_default();
    let ma: HashMap<&str, f64> = {
        let closes: Vec<f64> = lb.iter().map(|b| b.close).collect();
        sma(&closes, 50).into_iter().enumerate().filter_map(|(i, v)| Some((lb[i].date.as_str(), v?))).collect()
    };
    let reference: Vec<Option<f64>> = wb.iter().map(|b| ma.get(b.date.as_str()).copied()).collect();
    let has_ma = reference.iter().any(|v| v.is_some());
    area_plot(&Area {
        dates: wb.iter().map(|b| b.date.as_str()).collect(),
        vals: wb.iter().map(|b| b.close).collect(),
        reference: has_ma.then_some(reference),
        ref_name: "50-day average",
        name: "Close",
        unit: Unit::Rs,
        baseline: None,
        color: "var(--color-accent)",
        height: 280,
        fill_to_baseline: false,
    })
}

fn n0(v: &Value) -> String {
    v.f().map(|n| format!("{n:.0}")).unwrap_or_default()
}

fn lists_share(symbol: &str, price_v: Option<f64>, chg: Option<f64>, pays: &str) -> String {
    let text = format!("{symbol}{}{}{}", price_v.map(|p| format!(" Rs {}", price(Some(p)))).unwrap_or_default(), chg.map(|c| format!(" ({})", pct(Some(c)))).unwrap_or_default(), if pays.is_empty() { String::new() } else { format!(". {pays}") });
    super::lists::share_button(&format!("/stocks/{symbol}"), &text)
}

/// `/stocks/{symbol}/dividends`.
pub async fn dividends(Path(raw): Path<String>) -> Response {
    let symbol = raw.to_uppercase();
    if !symbol.chars().all(|c| c.is_ascii_alphanumeric()) || symbol.is_empty() {
        return not_found().await;
    }
    let dp = format!("/v1/dividends/{symbol}");
    let sp = format!("/v1/stocks/{symbol}");
    let (dr, sr) = tokio::join!(fetch(&dp, 60), fetch(&sp, 60));
    let empty = Value::Null;
    let div: &Value = dr.as_ref().map(|d| if d.at("history").is_present() { &**d } else { d.at("data") }).unwrap_or(&empty);
    let stock: &Value = sr.as_deref().unwrap_or(&empty);
    let name = if stock.at("company").at("name").st().is_empty() { symbol.as_str() } else { stock.at("company").at("name").st() };
    let history = div.at("history").rows();
    let pays = stock.at("derived").at("answers").at("pays");
    let years = div.at("five_year_history").rows();
    let has = !history.is_empty();
    let mut b = format!(
        r#"<div class="mx-auto flex max-w-[900px] flex-col gap-5 px-4 py-6 sm:px-6 sm:py-8"><div class="flex flex-col gap-2"><a href="/stocks/{s}" class="text-[13px] font-semibold text-accent">{s}</a><h1 class="display text-[24px] text-ink sm:text-[32px]">{s} dividends</h1><p class="text-[14px] text-ink3">{n}</p>{ans}<div class="flex flex-wrap gap-1.5 pt-1">{share}<a href="/dividends" class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold text-ink3 hover:text-ink">All upcoming dividends</a></div></div><div class="grid grid-cols-2 gap-2 sm:grid-cols-4">"#,
        s = esc(&symbol),
        n = esc(name),
        ans = if pays.at("answer").st().is_empty() { String::new() } else { format!(r#"<p class="text-[16px] font-semibold text-ink">{}</p>"#, esc(pays.at("answer").st())) },
        share = super::lists::share_button(&format!("/stocks/{symbol}/dividends"), &format!("{symbol} dividends: {}", if pays.at("answer").st().is_empty() { "payout history and ex-dates" } else { pays.at("answer").st() }))
    );
    let fy = div.at("five_year");
    for (k, v) in [
        ("Paid, last 12 months", div.at("trailing_12m_dps").f().map(|v| format!("Rs {v}")).unwrap_or_default()),
        ("Yield", yld(div.at("trailing_yield_pct").f())),
        ("5-year average", div.at("five_year_average_dps").f().map(|v| format!("Rs {v}")).unwrap_or_default()),
        ("Years paid", if fy.is_object() { format!("{} of {}", n0(fy.at("years_paid")), n0(fy.at("years_covered"))) } else { String::new() }),
    ] {
        b.push_str(&format!(r#"<div class="rounded-card bg-panel p-4"><div class="text-[12.5px] text-muted2">{k}</div><div class="tnum text-[20px] font-extrabold text-ink">{}</div></div>"#, esc(&v)));
    }
    b.push_str("</div>");
    let at = div.at("after_tax");
    if at.is_object() && (at.at("filer").at("dps_12m").is_present() || at.at("filer").at("yield_pct").is_present()) {
        b.push_str(r#"<section class="rounded-card bg-panel p-4 sm:p-5"><h2 class="mb-1 text-[15px] font-bold text-ink">After tax</h2><p class="mb-3 text-[12.5px] text-muted2">What reaches your account after withholding tax.</p><div class="grid grid-cols-2 gap-2">"#);
        for (l, t) in [("Filer", at.at("filer")), ("Non-filer", at.at("non_filer"))] {
            b.push_str(&format!(r#"<div class="rounded-control bg-panel2 p-3"><div class="text-[12.5px] text-muted2">{l} &middot; {}% tax</div><div class="tnum text-[17px] font-extrabold text-ink">{}</div><div class="tnum text-[12.5px] text-ink3">{}</div></div>"#, n0(t.at("rate_pct")), t.at("dps_12m").f().map(|v| format!("Rs {v}")).unwrap_or_default(), t.at("yield_pct").f().map(|v| format!("{} a year", yld(Some(v)))).unwrap_or_default()));
        }
        b.push_str(&format!(r#"</div><p class="mt-2 text-[12px] text-muted2">{}</p></section>"#, esc(at.at("note").st())));
    }
    if !years.is_empty() {
        b.push_str(r#"<section class="rounded-card bg-panel p-4 sm:p-5"><h2 class="mb-3 text-[15px] font-bold text-ink">By year</h2><div class="flex flex-col gap-2">"#);
        for y in years {
            let sp = y.at("special_dps").f().filter(|v| *v != 0.0).map(|v| format!(" (incl. Rs {v} special)")).unwrap_or_default();
            b.push_str(&format!(r#"<div class="tnum flex justify-between text-[13px]"><span class="text-muted">FY {}</span><span class="font-semibold text-ink">Rs {}{}</span></div>"#, n0(y.at("fiscal_year")), y.at("total_dps").f().map(|v| format!("{v}")).unwrap_or_default(), esc(&sp)));
        }
        b.push_str("</div></section>");
    }
    b.push_str(r#"<section class="overflow-hidden rounded-card bg-panel"><h2 class="px-4 pb-2 pt-4 text-[15px] font-bold text-ink sm:px-5">Every payout</h2>"#);
    if history.is_empty() {
        b.push_str(&format!(r#"<p class="px-5 pb-5 text-[13px] text-muted">No cash dividend in our records for {}.</p>"#, esc(&symbol)));
    } else {
        b.push_str("<ul>");
        for h in history {
            let per = h.at("period").st();
            let per = per.get(..1).map(|f| format!("{}{} ", f.to_uppercase(), &per[1..])).unwrap_or_default();
            b.push_str(&format!(
                r#"<li class="flex items-center justify-between gap-3 border-t border-linesoft px-4 py-3 sm:px-5"><span class="min-w-0"><span class="block text-[13px] font-semibold text-ink">{per}{}dividend{}</span><span class="block text-[12.5px] text-muted2">Ex-date {}{}</span></span><span class="tnum shrink-0 text-right"><span class="block text-[15px] font-extrabold text-ink">{}</span>{}</span></li>"#,
                if h.at("is_special").as_bool() == Some(true) { "special " } else { "" },
                h.at("fiscal_year").as_str().map(|f| format!(", FY {f}")).unwrap_or_else(|| h.at("fiscal_year").f().map(|f| format!(", FY {f:.0}")).unwrap_or_default()),
                esc(&long_date(h.at("ex_date").st())),
                h.at("announced_date").as_str().map(|a| format!(" &middot; announced {}", esc(&long_date(a)))).unwrap_or_default(),
                h.at("dps").f().map(|v| format!("Rs {v}")).unwrap_or_default(),
                h.at("percent").f().map(|p| format!(r#"<span class="block text-[12px] text-muted2">{p}% of par</span>"#)).unwrap_or_default()
            ));
        }
        b.push_str("</ul>");
    }
    b.push_str("</section>");
    if !pays.at("note").st().is_empty() {
        b.push_str(&format!(r#"<p class="text-[12.5px] leading-relaxed text-muted2">{}</p>"#, esc(pays.at("note").st())));
    }
    b.push_str(r#"<p class="text-[12.5px] text-muted2">Before tax. Companies can raise, cut or skip dividends. Not investment advice.</p></div>"#);
    let year = chrono::Datelike::year(&chrono::Local::now());
    let desc = if has { format!("{name} ({symbol}) dividends: Rs {} per share over the last 12 months, a {}% yield. Every payout with its ex-date and book closure.", div.at("trailing_12m_dps").f().map(|v| v.to_string()).unwrap_or_default(), div.at("trailing_yield_pct").f().map(|v| v.to_string()).unwrap_or_default()) } else { format!("{name} ({symbol}) dividend record on the Pakistan Stock Exchange.") };
    let mut p = Page::new(&titled(&format!("{symbol} Dividend {year} \u{2014} History, Yield and Ex-Dates")), &desc, &format!("/stocks/{symbol}/dividends"), "/dividends", b);
    p.noindex = !has;
    p.ttl = 3600;
    serve(p).await
}

/// `/embed/stocks/{symbol}`: a small price card for iframes.
pub async fn embed(Path(raw): Path<String>) -> Response {
    let symbol = raw.to_uppercase();
    if !symbol.chars().all(|c| c.is_ascii_alphanumeric()) || symbol.is_empty() {
        return not_found().await;
    }
    let sp = format!("/v1/stocks/{symbol}");
    let s = fetch(&sp, 60).await;
    let empty = Value::Null;
    let v: &Value = s.as_ref().map(|s| body(s)).unwrap_or(&empty);
    let price_v = v.at("quote").at("price").f().or(v.at("quote").at("ldcp").f());
    let chg = v.at("quote").at("change_pct").f();
    let pays = v.at("derived").at("answers").at("pays");
    let b = format!(
        r#"<a href="{SITE}/stocks/{s}?utm_source=embed" target="_blank" rel="noopener" class="fixed inset-0 z-[100] flex flex-col justify-between bg-panel p-4 text-ink no-underline"><span class="flex items-baseline justify-between gap-2"><strong class="text-[17px]">{s}</strong><span class="truncate text-[12px] text-muted">{n}</span></span><span class="flex items-baseline gap-3"><span class="tnum text-[26px] font-extrabold">{p}</span>{c}</span><span class="flex items-center justify-between text-[12px] text-muted"><span>{y}</span><span class="font-semibold text-accent">via PSX Lens</span></span></a>"#,
        s = esc(&symbol),
        n = esc(v.at("company").at("name").st()),
        p = price_v.map(|p| format!("Rs {}", price(Some(p)))).unwrap_or_default(),
        c = chg.map(|c| format!(r#"<span class="tnum text-[14px] font-bold {}">{} {}</span>"#, if c >= 0.0 { "text-up" } else { "text-down" }, arrow(Some(c)), pct(Some(c)))).unwrap_or_default(),
        y = pays.at("yield_pct").f().map(|y| format!("Yield {}", yld(Some(y)))).unwrap_or_else(|| "Delayed price".into())
    );
    let mut p = Page::new(&titled(&format!("{symbol} price card")), "PSX Lens price card.", "", "", b);
    p.noindex = true;
    p.bare = true;
    p.ttl = 900;
    serve(p).await
}
