//! The "Technical indicators" panel of a stock page, from /v1/stocks/{symbol}/technicals.
//!
//! The API publishes state labels (where a reading sits, never what to do), so this shows values next to their
//! zones and never a rating. The four headline states and the two tallies come first; the full rows sit in a
//! disclosure for anyone who wants to check the summary against them.

use super::*;

const UP: &str = "var(--color-up)";
const DOWN: &str = "var(--color-down)";
const WARN: &str = "var(--color-warn)";
const NEUTRAL: &str = "var(--color-muted2)";

fn zone_tone(z: &str) -> &'static str {
    match z {
        "bullish" | "oversold" | "rising" | "above" => "text-up",
        "bearish" | "overbought" | "falling" | "below" => "text-down",
        "neutral" | "mixed" | "weak" | "low" => "text-muted",
        _ => "text-muted3",
    }
}

fn zone_dot(z: &str) -> &'static str {
    match z {
        "bullish" | "oversold" | "rising" | "above" => "bg-up",
        "bearish" | "overbought" | "falling" | "below" => "bg-down",
        "neutral" | "mixed" | "weak" | "low" => "bg-muted2",
        _ => "bg-line",
    }
}

/// A plain-English reading of one of the four summary labels.
fn summary_copy(kind: &str, z: &str) -> &'static str {
    match (kind, z) {
        ("trend", "bullish") => "The price is sitting above most of its moving averages.",
        ("trend", "bearish") => "The price is sitting below most of its moving averages.",
        ("trend", "mixed") => "The price is above some averages and below others \u{2014} no clear direction.",
        ("trend", "neutral") => "The price is close to its averages, with no clear direction.",
        ("momentum", "bullish") => "Most oscillators are in their bullish zone.",
        ("momentum", "bearish") => "Most oscillators are in their bearish zone.",
        ("momentum", "mixed") => "Oscillators disagree \u{2014} some bullish, some bearish, most neutral.",
        ("momentum", "neutral") => "Oscillators are sitting in their neutral zones.",
        ("volatility", "high") => "Daily moves have been larger than this stock's own recent norm.",
        ("volatility", "elevated") => "Daily moves have been a little larger than this stock's own recent norm.",
        ("volatility", "moderate") | ("volatility", "normal") => "Daily moves are in line with this stock's own recent norm.",
        ("volatility", "low") => "Daily moves have been smaller than this stock's own recent norm.",
        ("volume_confirmation", "strong") => "Trading volume is backing the move \u{2014} the price is moving on real activity.",
        ("volume_confirmation", "weak") => "Volume is thin, so the price move rests on very little trading.",
        ("volume_confirmation", "neutral") => "Volume is close to its recent average.",
        _ => "Not enough history to call this one.",
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn verdict(label: &str, state: &Value, kind: &str) -> String {
    let z = if state.st().is_empty() { "unknown" } else { state.st() };
    format!(
        r#"<div class="flex min-w-0 flex-col gap-1 bg-panel px-3 py-2.5 sm:gap-1.5 sm:px-4 sm:py-3.5"><span class="eyebrow">{}</span><span class="flex items-center gap-1.5 text-[14px] font-semibold {}"><span class="h-[7px] w-[7px] shrink-0 rounded-full {}"></span>{}</span><span class="hidden text-[11px] leading-snug text-muted3 sm:block">{}</span></div>"#,
        esc(label),
        zone_tone(z),
        zone_dot(z),
        esc(&capital(z)),
        summary_copy(kind, z)
    )
}

/// A coloured pill like the site's other tags.
fn tag(text: &str, colour: &str) -> String {
    format!(r#"<span class="tnum inline-flex shrink-0 items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:{colour};background:color-mix(in srgb, {colour} 14%, transparent)">{}</span>"#, esc(text))
}

fn tally_bar(segments: &[(f64, &str, &str)]) -> String {
    let total: f64 = segments.iter().map(|s| s.0).sum();
    if total <= 0.0 {
        return r#"<span class="text-[12px] text-muted3">Nothing computed yet</span>"#.to_string();
    }
    let mut s = String::from(r#"<div class="flex h-[9px] overflow-hidden rounded-full">"#);
    for (count, colour, label) in segments {
        s.push_str(&format!(r#"<span title="{}: {}" style="width:{:.4}%;background:{}"></span>"#, esc(label), count, count / total * 100.0, colour));
    }
    s.push_str("</div>");
    s
}

fn zone_meter(value: Option<f64>, min: f64, max: f64, bands: &[(f64, &str)], ticks: &[f64]) -> String {
    let Some(v) = value.filter(|v| v.is_finite()) else {
        return r#"<span class="text-[12px] text-muted3">Not enough history</span>"#.to_string();
    };
    let pos = ((v - min) / (max - min) * 100.0).clamp(0.0, 100.0);
    let mut cursor = min;
    let mut s = String::from(r#"<div class="flex flex-col gap-1.5"><div class="relative h-[8px] overflow-hidden rounded-full"><div class="flex h-full w-full">"#);
    for (to, colour) in bands {
        s.push_str(&format!(r#"<span style="width:{:.4}%;background:{};opacity:0.55"></span>"#, (to - cursor) / (max - min) * 100.0, colour));
        cursor = *to;
    }
    s.push_str(&format!(r#"</div><span class="absolute top-[-3px] h-[14px] w-[3px] -translate-x-1/2 rounded-full bg-ink" style="left:{pos:.2}%"></span></div>"#));
    if !ticks.is_empty() {
        s.push_str(r#"<div class="tnum flex justify-between text-[11px]" style="color:var(--color-muted3)">"#);
        for t in ticks {
            s.push_str(&format!("<span>{t}</span>"));
        }
        s.push_str("</div>");
    }
    s.push_str("</div>");
    s
}

fn reading(label: &str, value: &str, state: &str, meter: &str, meaning: &str) -> String {
    let tg = match state {
        "" => String::new(),
        "bullish" | "oversold" => tag(state, UP),
        "bearish" | "overbought" => tag(state, DOWN),
        _ => tag(state, NEUTRAL),
    };
    format!(
        r#"<div class="flex min-w-0 flex-col gap-1.5 rounded-xl bg-panel p-3 sm:gap-2 sm:p-4"><div class="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-1"><span class="text-[12px] text-muted2">{}</span>{tg}</div><span class="tnum text-[17px] leading-none text-ink sm:text-[19px]">{}</span>{meter}<span class="hidden text-[11px] leading-snug text-muted3 sm:block">{}</span></div>"#,
        esc(label),
        esc(value),
        esc(meaning)
    )
}

fn ma_row(item: &Value) -> String {
    let label = format!("{} {}", item.at("type").st().to_uppercase(), item.at("period").f().map(|p| format!("{p:.0}")).unwrap_or_default());
    let pos = item.at("position").st();
    let dist = item.at("distance_pct").f();
    let dist_cls = match dist {
        None => "text-muted3",
        Some(d) if d > 0.0 => "text-up",
        Some(d) if d < 0.0 => "text-down",
        _ => "text-muted",
    };
    format!(
        r#"<tr class="border-b border-linesoft/60 transition-colors last:border-0 hover:bg-panel2/70"><td class="px-4 py-1.5 text-[12px] text-muted2">{}</td><td class="tnum px-4 py-1.5 text-right text-[12.5px] text-ink3">{}</td><td class="tnum px-4 py-1.5 text-right text-[12px] {dist_cls}">{}</td><td class="px-4 py-1.5 text-right text-[12px] capitalize {}">{}</td></tr>"#,
        esc(&label),
        price(item.at("value").f()),
        dist.map(|d| format!("{}{d:.2}%", if d > 0.0 { "+" } else { "" })).unwrap_or_default(),
        zone_tone(pos),
        esc(pos)
    )
}

/// One indicator row: name (period), value, and its zone when the API publishes one.
fn row(name: &str, period: Option<f64>, value: Option<f64>, zone: &str, unit: &str) -> String {
    // Only a missing value is "insufficient"; a reading published without a zone simply has none.
    let z = if !zone.is_empty() { zone } else if value.is_none() { "insufficient" } else { "" };
    let zone_html = if z.is_empty() {
        r#"<span class="w-[86px]"></span>"#.to_string()
    } else {
        format!(r#"<span class="flex w-[86px] items-center justify-end gap-1.5 text-[11px] capitalize {}"><span class="h-[5px] w-[5px] shrink-0 rounded-full {}"></span>{}</span>"#, zone_tone(z), zone_dot(z), esc(z))
    };
    format!(
        r#"<div class="flex items-center justify-between gap-3 px-4 py-2"><span class="text-[12px] text-muted2">{}{}</span><span class="flex items-baseline gap-2.5"><span class="tnum text-[12.5px] {}">{}</span>{zone_html}</span></div>"#,
        esc(&name.replace('_', " ")),
        period.map(|p| format!(" ({p:.0})")).unwrap_or_default(),
        if value.is_none() { "text-muted3" } else { "text-ink3" },
        value.map(|v| format!("{v:.2}{unit}")).unwrap_or_default()
    )
}

fn level(label: &str, value: Option<f64>, note: &str) -> String {
    format!(
        r#"<div class="flex items-baseline justify-between gap-2 px-3 py-1.5 sm:gap-3 sm:px-4"><span class="min-w-0 truncate text-[12px] text-muted2">{}{}</span><span class="tnum text-[12.5px] text-ink3">{}</span></div>"#,
        esc(label),
        if note.is_empty() { String::new() } else { format!(r#"<span class="ml-1.5 hidden text-[11px] text-muted3 sm:inline">{}</span>"#, esc(note)) },
        price(value)
    )
}

fn plain_row(label: &str, value: &str, cls: &str) -> String {
    format!(r#"<div class="flex items-baseline justify-between gap-3 px-4 py-2"><span class="text-[12px] text-muted2">{}</span><span class="tnum text-[12.5px] {cls}">{}</span></div>"#, esc(label), esc(value))
}

/// The panel, or nothing when the API had no pack for this symbol.
pub fn panel(pack: &Value) -> String {
    if !pack.is_object() {
        return String::new();
    }
    let s = pack.at("summary");
    let mas = pack.at("moving_averages");
    let osc = pack.at("oscillators");
    let vol = pack.at("volume");
    let vlt = pack.at("volatility");
    let levels = pack.at("price_levels");
    let fresh = pack.at("freshness");
    let bars_used = pack.at("bars_used").f().unwrap_or(0.0);

    let ma_rows: Vec<&Value> = ["sma", "ema", "vwma"].iter().flat_map(|k| mas.at(k).rows().iter()).collect();
    let rsi_rows = osc.at("rsi").rows();
    let roc_rows = osc.at("roc").rows();
    let atr_rows = vlt.at("atr").rows();
    let pivots = levels.at("pivots");
    let bb = vlt.at("bollinger");
    let hv = vlt.at("historical_volatility");
    let adx = osc.at("adx");
    let stoch = osc.at("stochastic");
    let macd = osc.at("macd");
    let w52 = levels.at("week_52");
    let ma_tally = s.at("moving_averages");
    let osc_tally = s.at("oscillators");
    let rsi14 = rsi_rows.iter().find(|r| r.at("period").f() == Some(14.0)).or(rsi_rows.first());
    let rel_vol = vol.at("relative_volume_20d").f();
    let c = |v: &Value, k: &str| v.at(k).f().unwrap_or(0.0);

    let hint = if fresh.at("price_session").st().is_empty() { format!("{bars_used:.0} daily sessions") } else { format!("{bars_used:.0} daily sessions, to {}", fresh.at("price_session").st()) };
    let mut t = String::new();
    if pack.at("insufficient_history").as_bool() == Some(true) {
        t.push_str(&format!(r#"<p class="px-4 pb-2 text-[11px] text-warn">{}</p>"#, if s.at("warning").is_present() { "out of date" } else { "thin history" }));
    }
    if let Some(w) = s.at("warning").as_str() {
        t.push_str(&format!(r#"<p class="border-b border-warn/30 bg-warn/5 px-4 py-2.5 text-[12px] leading-relaxed text-warn">{}. PSX stopped publishing daily prices for a while, so these readings are out of date.</p>"#, esc(w)));
    }
    t.push_str(r#"<p class="hidden border-b border-linesoft px-4 py-2.5 text-[12px] leading-relaxed text-muted sm:block">What the price has been doing lately, read off its own history. These describe where a reading sits &mdash; never what to do about it.</p>"#);
    t.push_str(&format!(
        r#"<div class="grid grid-cols-2 gap-px bg-line lg:grid-cols-4">{}{}{}{}</div>"#,
        verdict("Trend", s.at("trend"), "trend"),
        verdict("Momentum", s.at("momentum"), "momentum"),
        verdict("Volatility", s.at("volatility"), "volatility"),
        verdict("Volume", s.at("volume_confirmation"), "volume_confirmation")
    ));

    // The tallies the pack already computes, which is what the labels above mean.
    let ma_line = match ma_tally.at("known").f() {
        Some(k) if k > 0.0 => format!("Price is above {:.0} of {:.0} moving averages", c(ma_tally, "price_above"), k),
        _ => "Moving averages not computed".to_string(),
    };
    let osc_line = match osc_tally.at("known").f() {
        Some(k) if k > 0.0 => format!("{:.0} bullish \u{b7} {:.0} neutral \u{b7} {:.0} bearish, of {:.0} oscillators", c(osc_tally, "bullish_zone"), c(osc_tally, "neutral_zone"), c(osc_tally, "bearish_zone"), k),
        _ => "Oscillators not computed".to_string(),
    };
    t.push_str(&format!(
        r#"<div class="grid gap-2 border-t border-line p-2.5 sm:gap-4 sm:p-4 lg:grid-cols-2"><div class="flex flex-col gap-2 rounded-xl bg-panel p-3 sm:gap-2.5 sm:p-4"><span class="text-[12.5px] text-ink2">{}</span>{}<span class="hidden text-[11px] leading-snug text-muted3 sm:block">An average is just the mean close over its window. Sitting above most of them is what &ldquo;uptrend&rdquo; usually means; sitting below most of them is the reverse.</span></div><div class="flex flex-col gap-2 rounded-xl bg-panel p-3 sm:gap-2.5 sm:p-4"><span class="text-[12.5px] text-ink2">{}</span>{}<span class="hidden text-[11px] leading-snug text-muted3 sm:block">Oscillators measure how stretched a recent move is. They agree far less often than a single headline reading suggests, which is why the split is shown rather than a verdict.</span></div></div>"#,
        esc(&ma_line),
        tally_bar(&[(c(ma_tally, "price_above"), UP, "above"), (c(ma_tally, "at"), NEUTRAL, "at"), (c(ma_tally, "price_below"), DOWN, "below")]),
        esc(&osc_line),
        tally_bar(&[(c(osc_tally, "bullish_zone"), UP, "bullish"), (c(osc_tally, "neutral_zone"), NEUTRAL, "neutral"), (c(osc_tally, "bearish_zone"), DOWN, "bearish")]),
    ));

    // The four readings worth seeing without opening the full table.
    let rsi_v = rsi14.and_then(|r| r.at("value").f());
    let rsi_label = format!("RSI ({})", rsi14.and_then(|r| r.at("period").f()).unwrap_or(14.0));
    let rv_state = match rel_vol { None => "", Some(v) if v >= 1.5 => "bullish", Some(v) if v < 0.5 => "bearish", _ => "neutral" };
    t.push_str(&format!(
        r#"<div class="grid grid-cols-2 gap-2 border-t border-line p-2.5 sm:gap-4 sm:p-4 lg:grid-cols-4">{}{}{}{}</div>"#,
        reading(&rsi_label, &rsi_v.map(|v| format!("{v:.1}")).unwrap_or_default(), rsi14.map(|r| r.at("zone").st()).unwrap_or(""), &zone_meter(rsi_v, 0.0, 100.0, &[(30.0, UP), (70.0, NEUTRAL), (100.0, DOWN)], &[0.0, 30.0, 70.0, 100.0]), "Below 30 the stock has been sold hard lately; above 70 it has been bought hard. The middle is unremarkable."),
        reading("Trend strength (ADX)", &adx.at("adx").f().map(|v| format!("{v:.1}")).unwrap_or_default(), adx.at("trend_strength").st(), &zone_meter(adx.at("adx").f(), 0.0, 60.0, &[(25.0, NEUTRAL), (60.0, WARN)], &[0.0, 25.0, 60.0]), "How decisive the move is, in either direction. Under 25 there is no real trend to speak of."),
        reading("MACD histogram", &macd.at("histogram").f().map(|v| format!("{v:.3}")).unwrap_or_default(), macd.at("histogram_state").st(), "", "The gap between a fast and a slow average. Positive and widening means the recent move is accelerating."),
        reading("Volume vs 20-day", &rel_vol.map(|v| format!("{v}\u{d7}")).unwrap_or_default(), rv_state, "", "Today's volume against its 20-day average. Below 1\u{d7} means today's price move happened on unusually little trading."),
    ));

    // Levels people actually watch.
    let dist = w52.at("distance_from_high_pct").f().map(|d| format!("{d:.1}% away")).unwrap_or_default();
    let pivots_html = if pivots.at("pivot").f().is_none() {
        r#"<p class="px-4 py-1.5 text-[12px] text-muted3">Not computed for this symbol.</p>"#.to_string()
    } else {
        [("Resistance 2", "r2"), ("Resistance 1", "r1"), ("Pivot", "pivot"), ("Support 1", "s1"), ("Support 2", "s2")].iter().map(|(l, k)| level(l, pivots.at(k).f(), "")).collect()
    };
    t.push_str(&format!(
        r#"<div class="grid grid-cols-2 gap-px border-t border-line bg-line"><div class="bg-panel py-3"><p class="eyebrow px-3 pb-1.5 sm:px-4">Levels</p>{}{}{}{}</div><div class="bg-panel py-3"><p class="eyebrow px-3 pb-1.5 sm:px-4">Pivots{}</p>{pivots_html}</div></div>"#,
        level("52-week high", w52.at("high").f(), &dist),
        level("52-week low", w52.at("low").f(), ""),
        level("20-day high", levels.at("day_20").at("high").f(), ""),
        level("20-day low", levels.at("day_20").at("low").f(), ""),
        if pivots.at("pivot").f().is_some() { r#" <span class="hidden normal-case tracking-normal sm:inline">&middot; from the last session</span>"# } else { "" },
    ));

    // Everything else, one click away.
    let total = s.at("rating_counts").at("total_indicators").f().unwrap_or((ma_rows.len() + rsi_rows.len()) as f64);
    let ma_table: String = ma_rows.iter().map(|m| ma_row(m)).collect();
    let ich = mas.at("ichimoku");
    let st = mas.at("supertrend");
    let st_zone = match st.at("band").st() { "below_price" => "bullish", "above_price" => "bearish", _ => "insufficient" };
    let ma_extra = [
        row("ichimoku tenkan", Some(9.0), ich.at("tenkan_9").f(), ich.at("tenkan_position").st(), ""),
        row("ichimoku kijun", Some(26.0), ich.at("kijun_26").f(), ich.at("kijun_position").st(), ""),
        row("parabolic sar", None, mas.at("psar").at("value").f(), mas.at("psar").at("position").st(), ""),
        row("supertrend", Some(10.0), st.at("value").f(), st_zone, ""),
    ].concat();
    let stoch_zone = if stoch.at("zone").st().is_empty() { "insufficient" } else { stoch.at("zone").st() };
    let osc_rows: String = [
        rsi_rows.iter().map(|r| row("RSI", r.at("period").f(), r.at("value").f(), r.at("zone").st(), "")).collect::<String>(),
        format!(
            r#"<div class="flex items-center justify-between gap-3 px-4 py-2"><span class="text-[12px] text-muted2">Stochastic (14, 3)</span><span class="flex items-baseline gap-2.5"><span class="tnum text-[12.5px] text-ink3">{}</span><span class="w-[86px] text-right text-[11px] capitalize {}">{}</span></span></div>"#,
            stoch.at("k").f().map(|k| format!("%K {k:.1} \u{b7} %D {}", stoch.at("d").f().map(|d| format!("{d:.1}")).unwrap_or_default())).unwrap_or_default(),
            zone_tone(stoch_zone),
            esc(stoch_zone)
        ),
        row("stochastic RSI", Some(14.0), osc.at("stochastic_rsi").at("value").f(), osc.at("stochastic_rsi").at("zone").st(), ""),
        row("williams %R", Some(14.0), osc.at("williams_r").at("value").f(), osc.at("williams_r").at("zone").st(), ""),
        row("MFI", Some(14.0), osc.at("mfi").at("value").f(), osc.at("mfi").at("zone").st(), ""),
        row("CCI", Some(20.0), osc.at("cci").at("value").f(), osc.at("cci").at("zone").st(), ""),
        row("ultimate oscillator", None, osc.at("ultimate_oscillator").at("value").f(), osc.at("ultimate_oscillator").at("zone").st(), ""),
        row("awesome oscillator", None, osc.at("awesome_oscillator").at("value").f(), osc.at("awesome_oscillator").at("zone").st(), ""),
        roc_rows.iter().map(|r| row("ROC", r.at("period").f(), r.at("value").f(), r.at("zone").st(), "%")).collect::<String>(),
        row("ADX +DI", Some(14.0), adx.at("plus_di").f(), "", ""),
        row("ADX \u{2212}DI", Some(14.0), adx.at("minus_di").f(), "", ""),
    ].concat();
    let bb_range = if bb.at("upper").f().is_some() { format!("{} \u{2013} {}", price(bb.at("lower").f()), price(bb.at("upper").f())) } else { String::new() };
    let atr: String = atr_rows.iter().map(|a| plain_row(&format!("ATR ({:.0})", a.at("period").f().unwrap_or(0.0)), &price(a.at("value").f()), "text-ink3")).collect();
    let vt = vol.at("trend_10_50").at("label").st();
    let vol_rows = format!(
        r#"<div class="flex items-center justify-between gap-3 px-4 py-2"><span class="text-[12px] text-muted2">Bollinger (20, 2&sigma;)</span><span class="flex items-baseline gap-2.5"><span class="tnum text-[12px] text-muted3">{}</span><span class="text-[11px] capitalize text-muted2">{}</span></span></div>{atr}{}{}<div class="flex items-baseline justify-between gap-3 px-4 py-2"><span class="text-[12px] text-muted2">Volume trend (10 vs 50)</span><span class="text-[12px] capitalize {}">{}</span></div>{}"#,
        esc(&bb_range),
        esc(if bb.at("position").st().is_empty() { "insufficient" } else { bb.at("position").st() }),
        plain_row("Annualised volatility (20d)", &hv.at("day_20").f().map(|v| format!("{v:.1}%")).unwrap_or_default(), "text-ink3"),
        plain_row("Volume vs 50-day", &vol.at("relative_volume_50d").f().map(|v| format!("{v}\u{d7}")).unwrap_or_default(), "text-ink3"),
        zone_tone(if vt.is_empty() { "unknown" } else { vt }),
        esc(vt),
        plain_row("On-balance volume", &compact(vol.at("obv").f()), "text-ink3"),
    );
    t.push_str(&format!(
        r#"<details class="group border-t border-line"><summary class="flex cursor-pointer items-center gap-2 px-4 py-3 text-[12.5px] text-accent hover:text-ink"><span class="transition-transform group-open:rotate-90">&rsaquo;</span>All {total:.0} indicators</summary><div class="grid gap-0 border-t border-linesoft lg:grid-cols-3 lg:divide-x lg:divide-linesoft"><div><p class="eyebrow px-4 pt-3">Moving averages</p><div class="overflow-x-auto"><table class="w-full border-collapse"><thead><tr class="border-b border-linesoft text-[11px] uppercase tracking-[0.08em] text-muted3"><th class="px-4 py-1.5 text-left">MA</th><th class="px-4 py-1.5 text-right">Value</th><th class="px-4 py-1.5 text-right">Price vs</th><th class="px-4 py-1.5 text-right">Side</th></tr></thead><tbody>{ma_table}</tbody></table></div><div class="border-t border-linesoft">{ma_extra}</div></div><div><p class="eyebrow px-4 pt-3">Oscillators</p><div class="divide-y divide-linesoft/60">{osc_rows}</div></div><div><p class="eyebrow px-4 pt-3">Volatility &amp; volume</p><div class="divide-y divide-linesoft/60">{vol_rows}</div></div></div></details>"#
    ));
    let proxied = pack.at("high_low_proxied_bars").f().unwrap_or(0.0);
    t.push_str(&format!(
        r#"<p class="border-t border-linesoft px-4 py-2.5 text-[12px] leading-relaxed text-muted3">Computed from delayed daily bars, never live.{}</p>"#,
        if proxied > 0.0 { format!(" {proxied:.0} of {bars_used:.0} sessions have their high and low stood in for by the open and close, because the PSX end-of-day feed omits them \u{2014} anything built on a true daily range is approximate here.") } else { String::new() }
    ));
    super::stock::panel("Technical indicators", &hint, &t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_pack_and_skips_missing() {
        assert_eq!(panel(&Value::Null), "");
        let pack = json!({
            "bars_used": 250, "freshness": {"price_session": "2026-12-04"},
            "summary": {"trend": "bullish", "momentum": "mixed", "volatility": "low", "volume_confirmation": "weak",
                "moving_averages": {"known": 10, "price_above": 7, "at": 1, "price_below": 2},
                "oscillators": {"known": 8, "bullish_zone": 2, "neutral_zone": 5, "bearish_zone": 1}},
            "moving_averages": {"sma": [{"type": "sma", "period": 20, "value": 100.5, "distance_pct": 2.5, "position": "above"}]},
            "oscillators": {"rsi": [{"period": 14, "value": 55.2, "zone": "neutral"}], "adx": {"adx": 30.1, "trend_strength": "weak"}},
            "volume": {"relative_volume_20d": 0.8},
            "price_levels": {"week_52": {"high": 120.0, "low": 80.0, "distance_from_high_pct": -5.0}, "pivots": {"pivot": 101.0, "r1": 103.0, "r2": 105.0, "s1": 99.0, "s2": 97.0}}
        });
        let h = panel(&pack);
        for want in ["Technical indicators", "250 daily sessions, to 2026-12-04", "Price is above 7 of 10 moving averages", "2 bullish", "RSI (14)", "55.2", "SMA 20", "+2.50%", "52-week high", "from the last session"] {
            assert!(h.contains(want), "missing {want}");
        }
        // A pack with nothing in it still renders without panicking.
        assert!(panel(&json!({})).contains("Moving averages not computed"));
    }
}
