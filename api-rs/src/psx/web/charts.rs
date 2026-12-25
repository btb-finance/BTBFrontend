//! Charts for the stock page, drawn on the server as SVG and HTML (ported from stock-plots.tsx and stock-charts.tsx).
//!
//! Lines and areas are one stretched SVG with non-scaling strokes; ticks, dots and the crosshair are HTML so they never
//! distort. The hover layer is `app.js`: it reads each plot's `data-plot` (labels and values already formatted here) and
//! moves a crosshair and tooltip. Bars and waffle cells carry their own text in `data-tip`. Nothing is computed in the
//! browser; every figure comes from the daily bars.

use super::*;

#[derive(Clone, Copy)]
pub enum Unit {
    Rs,
    Ratio,
    Pct,
    PctSigned,
    Compact,
}

#[derive(Clone)]
pub struct Bar {
    pub date: String,
    pub close: f64,
    pub volume: Option<f64>,
}

/// Daily bars of a /v1/prices answer, oldest first.
pub fn parse_bars(r: &Value) -> Vec<Bar> {
    let raw = if r.at("prices").is_array() { r.at("prices") } else if r.at("data").is_array() { r.at("data") } else if r.at("data").at("data").is_array() { r.at("data").at("data") } else { r.at("data").at("prices") };
    let mut v: Vec<Bar> = raw
        .rows()
        .iter()
        .filter_map(|x| Some(Bar { date: x.at("date").as_str().or(x.at("trade_date").as_str())?.get(..10)?.to_string(), close: x.at("close").f()?, volume: x.at("volume").f() }))
        .collect();
    v.sort_by(|a, b| a.date.cmp(&b.date));
    v
}

/// Simple moving average of `n` closes ending at each index (None before n).
pub fn sma(closes: &[f64], n: usize) -> Vec<Option<f64>> {
    let mut sum = 0.0;
    closes
        .iter()
        .enumerate()
        .map(|(i, c)| {
            sum += c;
            if i >= n {
                sum -= closes[i - n];
            }
            (i + 1 >= n).then(|| sum / n as f64)
        })
        .collect()
}

fn format(unit: Unit, v: f64) -> String {
    match unit {
        Unit::Rs => format!("Rs {}", grouped(v, 2)),
        Unit::Ratio => format!("{v:.2}\u{d7}"),
        Unit::Pct => format!("{v:.0}%"),
        Unit::PctSigned => format!("{}{:.*}%", if v > 0.0 { "+" } else { "" }, if v != 0.0 && v.abs() < 10.0 { 1 } else { 0 }, v),
        Unit::Compact => {
            let a = v.abs();
            if a >= 1e9 { format!("{:.1}bn", v / 1e9) } else if a >= 1e6 { format!("{:.1}mn", v / 1e6) } else if a >= 1e3 { format!("{:.0}k", v / 1e3) } else { format!("{}", v.round()) }
        }
    }
}

/// Axis ticks are round numbers: the zero decimals drop ("Rs 350", "0%", "1.1\u{d7}").
fn tick(unit: Unit, v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let s = format(unit, v);
    let (head, tail) = match s.find(|c: char| matches!(c, '%' | '\u{d7}' | 'B' | 'M' | 'K' | 'b' | 'm' | 'k')) {
        Some(i) => (s[..i].to_string(), s[i..].to_string()),
        None => (s, String::new()),
    };
    let head = if head.contains('.') { head.trim_end_matches('0').trim_end_matches('.').to_string() } else { head };
    format!("{head}{tail}")
}

fn day(iso: &str, with_year: bool) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let p: Vec<&str> = iso.get(..10).unwrap_or(iso).split('-').collect();
    match (p.first().and_then(|y| y.parse::<u32>().ok()), p.get(1).and_then(|m| m.parse::<usize>().ok()), p.get(2).and_then(|d| d.parse::<u32>().ok())) {
        (Some(y), Some(m), Some(d)) if (1..=12).contains(&m) => format!("{d} {}{}", M[m - 1], if with_year { format!(" {:02}", y % 100) } else { String::new() }),
        _ => iso.to_string(),
    }
}

/// Round tick values for an axis spanning [min, max].
fn nice_ticks(mut min: f64, mut max: f64, count: f64) -> Vec<f64> {
    if !min.is_finite() || !max.is_finite() {
        return Vec::new();
    }
    if min == max {
        let pad = if min.abs() * 0.05 > 0.0 { min.abs() * 0.05 } else { 1.0 };
        min -= pad;
        max += pad;
    }
    let raw = (max - min) / count;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(raw);
    let mut out = Vec::new();
    let mut t = (min / step).floor() * step;
    while t <= max + step * 1e-9 {
        out.push((t * 1e10).round() / 1e10);
        t += step;
    }
    if out.first().is_some_and(|f| *f > min) {
        out.insert(0, out[0] - step);
    }
    if out.last().is_some_and(|l| *l < max) {
        out.push(out[out.len() - 1] + step);
    }
    out
}

fn x_ticks(dates: &[&str]) -> String {
    if dates.len() < 2 {
        return String::new();
    }
    let span = |a: &str, b: &str| -> i64 {
        let p = |s: &str| chrono::NaiveDate::parse_from_str(s.get(..10).unwrap_or(s), "%Y-%m-%d").ok();
        match (p(a), p(b)) { (Some(a), Some(b)) => (b - a).num_days(), _ => 0 }
    };
    let long = span(dates[0], dates[dates.len() - 1]) > 300;
    let n = 4;
    let mut s = String::from(r#"<div class="relative h-4 text-[11px] text-muted2 sm:ml-[68px]" aria-hidden="true">"#);
    for i in 0..n {
        let idx = ((i as f64 / (n - 1) as f64) * (dates.len() - 1) as f64).round() as usize;
        let pct = idx as f64 / (dates.len() - 1) as f64 * 100.0;
        let style = if i == 0 { "left:0".to_string() } else if i == n - 1 { "right:0".to_string() } else { format!("left:{pct:.2}%;transform:translateX(-50%)") };
        s.push_str(&format!(r#"<span class="tnum absolute whitespace-nowrap" style="{style}">{}</span>"#, esc(&day(dates[idx], long))));
    }
    s.push_str("</div>");
    s
}

fn axis(ticks: &[f64], unit: Unit, y: impl Fn(f64) -> f64, height: u32) -> String {
    let mut s = format!(r#"<div class="pointer-events-none absolute inset-y-0 left-0 z-10 sm:relative sm:inset-auto sm:w-[60px] sm:shrink-0" style="height:{height}px" aria-hidden="true">"#);
    for t in ticks {
        let lab = tick(unit, *t);
        let lab_html = match lab.strip_prefix("Rs ") { Some(r) => format!(r#"<span class="hidden sm:inline">Rs </span>{}"#, esc(r)), None => esc(&lab) };
        s.push_str(&format!(r#"<span class="tnum absolute left-0.5 -translate-y-full whitespace-nowrap rounded-[4px] bg-panel/80 px-0.5 text-[11px] text-muted2 sm:left-auto sm:bg-transparent sm:px-0 sm:right-0 sm:-translate-y-1/2 sm:pb-0 sm:text-[11px]" style="top:{:.3}%">{lab_html}</span>"#, y(*t)));
    }
    s.push_str("</div>");
    s
}

fn empty(msg: &str, height: u32) -> String {
    format!(r#"<div class="flex items-center justify-center rounded-card bg-panel2 text-[12.5px] text-muted2" style="height:{height}px">{}</div>"#, esc(msg))
}

/// A line over a washed area, with an optional dashed second series and a labelled baseline.
pub struct Area<'a> {
    pub dates: Vec<&'a str>,
    pub vals: Vec<f64>,
    pub reference: Option<Vec<Option<f64>>>,
    pub ref_name: &'a str,
    pub name: &'a str,
    pub unit: Unit,
    pub baseline: Option<(f64, &'a str)>,
    pub color: &'a str,
    pub height: u32,
    pub fill_to_baseline: bool,
}

pub fn area_plot(a: &Area) -> String {
    let n = a.vals.len();
    if n < 2 {
        return empty("Not enough sessions to draw this yet", a.height);
    }
    let ref_vals: Vec<f64> = a.reference.iter().flatten().flatten().copied().collect();
    let all: Vec<f64> = a.vals.iter().chain(ref_vals.iter()).copied().chain(a.baseline.map(|b| b.0)).collect();
    let ticks = nice_ticks(all.iter().cloned().fold(f64::INFINITY, f64::min), all.iter().cloned().fold(f64::NEG_INFINITY, f64::max), 4.0);
    let (lo, hi) = (ticks[0], ticks[ticks.len() - 1]);
    let (w, h) = (1000.0, 1000.0);
    let last = (n - 1) as f64;
    let xs = |i: usize| i as f64 / last * w;
    let ys = |v: f64| h - (v - lo) / if hi - lo == 0.0 { 1.0 } else { hi - lo } * h;
    let path = |vs: &[Option<f64>]| {
        let (mut d, mut pen) = (String::new(), false);
        for (i, v) in vs.iter().enumerate() {
            match v {
                None => pen = false,
                Some(v) => {
                    d.push_str(&format!("{}{:.1},{:.1}", if pen { "L" } else { "M" }, xs(i), ys(*v)));
                    pen = true;
                }
            }
        }
        d
    };
    let line = path(&a.vals.iter().map(|v| Some(*v)).collect::<Vec<_>>());
    let floor = match (a.fill_to_baseline, a.baseline) { (true, Some((b, _))) => ys(b), _ => h };
    let area = format!("{line} L{w},{floor:.1} L0,{floor:.1} Z");
    let pct_y = |v: f64| ys(v) / h * 100.0;
    let fmt = |v: f64| format(a.unit, v);

    let mut legend = String::new();
    if a.reference.is_some() || a.baseline.is_some_and(|b| !b.1.is_empty()) {
        legend.push_str(&format!(r#"<div class="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-muted"><span class="flex items-center gap-1.5"><span class="h-0 w-4 border-t-2" style="border-color:{}"></span>{}</span>"#, a.color, esc(a.name)));
        if a.reference.is_some() && !a.ref_name.is_empty() {
            legend.push_str(&format!(r#"<span class="flex items-center gap-1.5"><span class="h-0 w-4 border-t-2 border-dashed border-ink"></span>{}</span>"#, esc(a.ref_name)));
        }
        if let Some((_, nm)) = a.baseline.filter(|b| !b.1.is_empty()) {
            legend.push_str(&format!(r#"<span class="flex items-center gap-1.5"><span class="h-0 w-4 border-t border-muted"></span>{}</span>"#, esc(nm)));
        }
        legend.push_str("</div>");
    }

    // Hover data: [label, value, reference, x%, y%] per session, formatted here so the browser computes nothing.
    let pts: Vec<Value> = (0..n)
        .map(|i| {
            serde_json::json!([day(a.dates[i], true), fmt(a.vals[i]), a.reference.as_ref().and_then(|r| r[i]).map(fmt).unwrap_or_default(), (xs(i) / w * 1000.0).round() / 10.0, (pct_y(a.vals[i]) * 10.0).round() / 10.0])
        })
        .collect();
    let data = serde_json::json!({"n": a.name, "rn": a.ref_name, "c": a.color, "p": pts});

    let mut s = format!(r#"<div class="flex flex-col gap-2">{legend}<div class="relative mt-2.5 flex sm:mt-0 sm:gap-2">{}"#, axis(&ticks, a.unit, pct_y, a.height));
    s.push_str(&format!(
        r#"<div class="relative min-w-0 flex-1 touch-none" style="height:{}px" data-plot="{}" role="img" aria-label="{}">"#,
        a.height,
        esc(&data.to_string()),
        esc(&format!("{}: {} on {} to {} on {}", a.name, fmt(a.vals[0]), day(a.dates[0], true), fmt(a.vals[n - 1]), day(a.dates[n - 1], true)))
    ));
    for t in &ticks {
        s.push_str(&format!(r#"<span class="absolute inset-x-0 h-px bg-linesoft" style="top:{:.3}%"></span>"#, pct_y(*t)));
    }
    s.push_str(&format!(r#"<svg viewBox="0 0 {w} {h}" preserveAspectRatio="none" class="absolute inset-0 h-full w-full overflow-visible"><path d="{area}" fill="{}" opacity="0.12"/>"#, a.color));
    if let Some((b, _)) = a.baseline {
        s.push_str(&format!(r#"<line x1="0" x2="{w}" y1="{0:.1}" y2="{0:.1}" stroke="var(--color-muted)" stroke-width="1" vector-effect="non-scaling-stroke"/>"#, ys(b)));
    }
    if let Some(r) = &a.reference {
        s.push_str(&format!(r#"<path d="{}" fill="none" stroke="var(--color-ink)" stroke-opacity="0.75" stroke-width="1.5" stroke-dasharray="5 5" vector-effect="non-scaling-stroke"/>"#, path(r)));
    }
    s.push_str(&format!(r#"<path d="{line}" fill="none" stroke="{}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" vector-effect="non-scaling-stroke"/></svg>"#, a.color));
    s.push_str(&format!(r#"<span class="absolute h-[10px] w-[10px] -translate-x-1/2 -translate-y-1/2 rounded-full ring-2 ring-panel" style="left:100%;top:{:.3}%;background:{}"></span></div></div>{}</div>"#, pct_y(a.vals[n - 1]), a.color, x_ticks(&a.dates)));
    s
}

/// Columns per session from a zero line; `diverging` colours up bars up-green and down bars down-red.
pub fn bars_plot(dates: &[&str], vals: &[f64], name: &str, unit: Unit, diverging: bool, height: u32) -> String {
    if vals.is_empty() {
        return empty("No sessions in this window", height);
    }
    let ticks = nice_ticks(vals.iter().cloned().fold(0.0, f64::min), vals.iter().cloned().fold(0.0, f64::max), if diverging { 4.0 } else { 3.0 });
    let (lo, hi) = (ticks[0], ticks[ticks.len() - 1]);
    let range = if hi - lo == 0.0 { 1.0 } else { hi - lo };
    let zero = hi / range * 100.0;
    let pct_y = |v: f64| (hi - v) / range * 100.0;
    let mut s = format!(r#"<div class="flex flex-col gap-2"><div class="relative mt-2.5 flex sm:mt-0 sm:gap-2">{}"#, axis(&ticks, unit, pct_y, height));
    s.push_str(&format!(r#"<div class="relative min-w-0 flex-1" style="height:{height}px" role="img" aria-label="{}, {} sessions">"#, esc(name), vals.len()));
    for t in &ticks {
        s.push_str(&format!(r#"<span class="absolute inset-x-0 h-px {}" style="top:{:.3}%"></span>"#, if *t == 0.0 { "bg-muted3" } else { "bg-linesoft" }, pct_y(*t)));
    }
    s.push_str(r#"<div class="absolute inset-0 flex gap-[2px]">"#);
    for (i, v) in vals.iter().enumerate() {
        let up = *v >= 0.0;
        let size = (v.abs() / range * 100.0).max(if *v == 0.0 { 0.0 } else { 0.8 });
        let col = if diverging { if up { "var(--color-up)" } else { "var(--color-down)" } } else { "var(--color-accent)" };
        let pos = if up { format!("bottom:{:.3}%", 100.0 - zero) } else { format!("top:{zero:.3}%") };
        s.push_str(&format!(
            r#"<div class="relative flex h-full min-w-0 flex-1 justify-center" data-tip="{}" tabindex="0"><span class="absolute w-full max-w-[24px] {} transition-opacity" style="background:{col};height:{size:.3}%;{pos}"></span></div>"#,
            esc(&format!("{} \u{b7} {}", day(dates[i], true), format(unit, *v))),
            if up { "rounded-t-[4px]" } else { "rounded-b-[4px]" }
        ));
    }
    s.push_str(&format!("</div></div></div>{}</div>", x_ticks(dates)));
    s
}

/// One square per session, oldest top left; filled squares closed above the session before.
pub fn up_day_waffle(dates: &[&str], moves: &[f64]) -> String {
    let ups = moves.iter().filter(|m| **m > 0.0).count();
    let mut s = format!(r#"<div class="flex flex-col gap-3"><div class="grid w-full max-w-[320px] grid-cols-10 gap-1 sm:w-fit sm:gap-[3px]" role="img" aria-label="{ups} of the last {} sessions closed up">"#, moves.len());
    for (i, m) in moves.iter().enumerate() {
        let cls = if *m > 0.0 { "bg-up" } else if *m < 0.0 { "bg-panel2" } else { "bg-linesoft" };
        s.push_str(&format!(r#"<span tabindex="0" data-tip="{}" class="aspect-square rounded-[3px] sm:h-[16px] sm:w-[16px] {cls}"></span>"#, esc(&format!("{}{:.2}% on {}", if *m > 0.0 { "+" } else { "" }, m, day(dates[i], true)))));
    }
    s.push_str(r#"</div><div class="flex items-center gap-3 text-[12px] text-muted"><span class="flex items-center gap-1.5"><span class="h-[10px] w-[10px] rounded-[2px] bg-up"></span>Closed up</span><span class="flex items-center gap-1.5"><span class="h-[10px] w-[10px] rounded-[2px] bg-panel2 ring-1 ring-line"></span>Down or flat</span></div></div>"#);
    s
}

fn card(inner: &str) -> String {
    format!(r#"<div class="flex flex-col gap-3 rounded-hero bg-panel p-4 sm:gap-5 sm:rounded-hero sm:p-7">{inner}</div>"#)
}

fn card_head(title: &str, info: &str, desc: &str) -> String {
    format!(
        r#"<div class="flex flex-wrap items-start gap-2 sm:gap-3"><div class="min-w-0 flex-1 basis-[240px]"><div class="flex items-center gap-2"><h3 class="text-[14px] font-semibold tracking-[-0.015em] text-ink" title="{}">{}</h3></div><p class="mt-1 hidden text-[13px] leading-snug text-muted sm:block">{}</p></div></div>"#,
        esc(info),
        esc(title),
        esc(desc)
    )
}

fn hero(value: &str, inner: &str) -> String {
    format!(r#"<div class="flex flex-wrap items-baseline gap-x-3 gap-y-1"><span class="text-[22px] font-semibold leading-none tracking-[-0.04em] text-ink sm:text-[30px]">{}</span><span class="flex flex-wrap items-center gap-2 text-[12.5px] text-muted">{inner}</span></div>"#, esc(value))
}

/// A coloured pill with an arrow, like the delta chips of the original cards.
pub fn delta(v: f64, suffix: &str) -> String {
    let hex = if v >= 0.0 { "var(--color-up)" } else { "var(--color-down)" };
    format!(r#"<span class="tnum inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[12.5px] font-semibold text-ink" style="background:color-mix(in srgb, {hex} 18%, transparent)"><span class="text-[11px]" style="color:{hex}">{}</span>{}</span>"#, if v >= 0.0 { "\u{25b2}" } else { "\u{25bc}" }, esc(suffix))
}

fn pct_s(v: f64, digits: usize) -> String {
    format!("{}{v:.digits$}%", if v > 0.0 { "+" } else { "" })
}

/// "The price in charts": daily moves, up days, volume, against the 200-day average, and below its high.
pub fn stock_charts(symbol: &str, long: &[Bar]) -> String {
    if long.len() < 30 {
        return String::new();
    }
    let closes: Vec<f64> = long.iter().map(|b| b.close).collect();
    let moves: Vec<(&str, f64)> = long.iter().skip(1).enumerate().map(|(i, b)| (b.date.as_str(), (b.close / long[i].close - 1.0) * 100.0)).collect();
    let m60: Vec<(&str, f64)> = moves[moves.len().saturating_sub(60)..].to_vec();
    let ups = m60.iter().filter(|m| m.1 > 0.0).count();
    let downs = m60.iter().filter(|m| m.1 < 0.0).count();
    let net60 = (long.len() > 60).then(|| closes[closes.len() - 1] / closes[closes.len() - 61] * 100.0 - 100.0);
    let best = m60.iter().cloned().fold(m60[0], |a, b| if b.1 > a.1 { b } else { a });
    let worst = m60.iter().cloned().fold(m60[0], |a, b| if b.1 < a.1 { b } else { a });

    let vol60: Vec<(&str, f64)> = long[long.len().saturating_sub(60)..].iter().filter_map(|b| Some((b.date.as_str(), b.volume?))).collect();
    let avg_vol = (!vol60.is_empty()).then(|| vol60.iter().map(|v| v.1).sum::<f64>() / vol60.len() as f64);
    let last_vol = vol60.last().map(|v| v.1);

    let m100: Vec<(&str, f64)> = moves[moves.len().saturating_sub(100)..].to_vec();
    let up_share = (!m100.is_empty()).then(|| m100.iter().filter(|m| m.1 > 0.0).count() as f64 / m100.len() as f64 * 100.0);

    let ma200 = sma(&closes, 200);
    let ratio_all: Vec<(&str, f64)> = long.iter().enumerate().filter_map(|(i, b)| Some((b.date.as_str(), b.close / ma200[i]?))).collect();
    let ratio: Vec<(&str, f64)> = ratio_all[ratio_all.len().saturating_sub(250)..].to_vec();
    let ratio_now = ratio.last().map(|r| r.1);

    let yr = &long[long.len().saturating_sub(250)..];
    let mut peak = 0.0f64;
    let dd: Vec<(&str, f64)> = yr.iter().map(|b| { peak = peak.max(b.close); (b.date.as_str(), (b.close / peak - 1.0) * 100.0) }).collect();
    let dd_now = dd.last().map(|d| d.1).unwrap_or(0.0);
    let dd_worst = dd.iter().fold(dd[0].1, |a, b| a.min(b.1));

    let (m60d, m60v): (Vec<&str>, Vec<f64>) = m60.iter().cloned().unzip();
    let (m100d, m100v): (Vec<&str>, Vec<f64>) = m100.iter().cloned().unzip();
    let (vold, volv): (Vec<&str>, Vec<f64>) = vol60.iter().cloned().unzip();
    let (rd, rv): (Vec<&str>, Vec<f64>) = ratio.iter().cloned().unzip();
    let (dd_d, dd_v): (Vec<&str>, Vec<f64>) = dd.iter().cloned().unzip();

    let mut s = format!(r#"<section class="flex flex-col gap-4" aria-label="{} price charts"><div class="grid grid-cols-[minmax(0,1fr)] gap-4 lg:grid-cols-[minmax(0,1.35fr)_minmax(0,1fr)]">"#, esc(symbol));
    s.push_str(&card(&format!(
        "{}{}{}{}",
        card_head("Daily moves", "Each session's close against the one before it. Not adjusted for bonus or rights issues, so a corporate action shows as one large fall.", &format!("Last {} sessions", m60.len())),
        hero(&net60.map(|v| pct_s(v, 1)).unwrap_or_default(), &format!("<span>over {} sessions</span><span>\u{b7} {ups} up, {downs} down</span>", m60.len())),
        bars_plot(&m60d, &m60v, "change on the day", Unit::PctSigned, true, 200),
        format!(r#"<p class="text-[12.5px] text-muted2">Best day <span class="tnum text-ink2">{}</span>, worst <span class="tnum text-ink2">{}</span>.</p>"#, pct_s(best.1, 2), pct_s(worst.1, 2))
    )));
    s.push_str(&card(&format!(
        "{}{}{}",
        card_head("Up days", "Each square is one session, oldest top left. Filled squares closed above the session before.", &format!("Last {} sessions, one square each", m100.len())),
        hero(&up_share.map(|v| format!("{}%", v.round())).unwrap_or_default(), "<span>of sessions closed up</span>"),
        up_day_waffle(&m100d, &m100v)
    )));
    s.push_str(r#"</div><div class="grid grid-cols-[minmax(0,1fr)] gap-4 lg:grid-cols-2">"#);
    let vol_delta = match (last_vol, avg_vol) { (Some(l), Some(a)) if a > 0.0 => delta(l - a, &format!("{:.1}\u{d7} average last session", l / a)), _ => String::new() };
    s.push_str(&card(&format!(
        "{}{}{}",
        card_head("Volume", "Shares traded each session.", &format!("Last {} sessions", vol60.len())),
        hero(&avg_vol.map(|v| format(Unit::Compact, v)).unwrap_or_default(), &format!("<span>shares a day on average</span>{vol_delta}")),
        bars_plot(&vold, &volv, "shares traded", Unit::Compact, false, 200)
    )));
    let ratio_delta = ratio_now.map(|r| delta(r - 1.0, &format!("{:.1}% {} the average", ((r - 1.0) * 100.0).abs(), if r >= 1.0 { "above" } else { "below" }))).unwrap_or_default();
    s.push_str(&card(&format!(
        "{}{}{}",
        card_head("Against its 200-day average", "The close divided by the average of the last 200 closes. Above 1.00\u{d7} the price is running ahead of its long-run trend; below, behind it.", &if ratio.is_empty() { "Needs 200 sessions of history".to_string() } else { format!("Last {} sessions", ratio.len()) }),
        hero(&ratio_now.map(|r| format!("{r:.2}\u{d7}")).unwrap_or_default(), &ratio_delta),
        area_plot(&Area { dates: rd, vals: rv, reference: None, ref_name: "", name: "Close \u{f7} 200-day average", unit: Unit::Ratio, baseline: Some((1.0, "Level with the average")), color: "var(--color-accent)", height: 200, fill_to_baseline: false })
    )));
    s.push_str("</div>");
    s.push_str(&card(&format!(
        "{}{}{}",
        card_head("Below its high", "How far the close sits under the highest close so far in the window. 0% is a new high.", &format!("Last {} sessions", dd.len())),
        hero(&format!("{dd_now:.1}%"), &format!("<span>{}</span><span>\u{b7} deepest {dd_worst:.1}%</span>", if dd_now > -0.05 { "at its high" } else { "below its 1-year high" })),
        area_plot(&Area { dates: dd_d, vals: dd_v, reference: None, ref_name: "", name: "Below the running high", unit: Unit::Pct, baseline: Some((0.0, "")), color: "var(--color-down)", height: 180, fill_to_baseline: true })
    )));
    s.push_str("</section>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(n: usize) -> Vec<Bar> {
        (0..n).map(|i| Bar { date: format!("2026-{:02}-{:02}", 1 + (i / 28) % 12, 1 + i % 28), close: 100.0 + (i as f64 * 0.7).sin() * 5.0 + i as f64 * 0.1, volume: Some(1000.0 + i as f64) }).collect()
    }

    #[test]
    fn ticks_are_round_and_formatted() {
        assert_eq!(nice_ticks(0.0, 100.0, 4.0), vec![0.0, 25.0, 50.0, 75.0, 100.0]);
        assert_eq!(tick(Unit::Rs, 350.0), "Rs 350");
        assert_eq!(tick(Unit::Ratio, 1.1), "1.1\u{d7}");
        assert_eq!(tick(Unit::Pct, 0.0), "0");
        assert_eq!(format(Unit::Compact, 2_500_000.0), "2.5mn");
        assert_eq!(day("2026-12-04", true), "4 Dec 26");
    }

    #[test]
    fn plots_render_and_guard_short_input() {
        assert!(area_plot(&Area { dates: vec!["2026-01-01"], vals: vec![1.0], reference: None, ref_name: "", name: "x", unit: Unit::Rs, baseline: None, color: "red", height: 100, fill_to_baseline: false }).contains("Not enough sessions"));
        assert_eq!(stock_charts("TST", &bars(10)), "");
        let b = bars(300);
        let h = stock_charts("TST", &b);
        for want in ["Daily moves", "Up days", "Volume", "Against its 200-day average", "Below its high", "data-plot=", "data-tip="] {
            assert!(h.contains(want), "missing {want}");
        }
        let closes: Vec<f64> = b.iter().map(|x| x.close).collect();
        let m = sma(&closes, 50);
        assert!(m[48].is_none() && m[49].is_some());
    }
}
