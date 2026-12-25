//! The Scan page (`/scan`): full live token analytics & safety scanner in Rust.
//! Type a token name or paste an address, pick a chain, and get:
//! - Hero overview (price, age, socials, stance, headline, grade A–F & score/100, refresh)
//! - Key KPI tiles (market cap/FDV, liquidity/pools, 24h volume & buy/sell ratio, holders, top 10 share, LP range)
//! - What changed since previous scan (grade, holders, liquidity, top 10 share, new & cleared signals)
//! - Against N scanned tokens (fleet percentile ranks)
//! - Grade pillars vs fleet median & middle half
//! - 60-day Price & Volume SVG chart with LP range overlay
//! - Today by hour / Recent DEX netflow SVG chart (hourly buys/sells + running netflow + organic trader ratio)
//! - Supply concentration (Top 10, 11–50, 51–100, pools & lockers, everyone else)
//! - Holder cohorts (Whale $100k+, Dolphin $10k–$100k, Lobster $1k–$10k, Shrimp $5–$1k + USD tiers)
//! - Biggest trades & Top 10 wallets (with explorer links)
//! - Signals (worst first) & Full contract check (GoPlus / Jupiter)
//! - Top pools & 30-day LP vs Hold backtest
//! - Scan history timeline

use super::*;

const CHAINS: [(&str, &str); 9] = [
    ("ethereum", "Ethereum"),
    ("base", "Base"),
    ("bnb", "BNB Chain"),
    ("arbitrum", "Arbitrum"),
    ("optimism", "Optimism"),
    ("polygon", "Polygon"),
    ("robinhood", "Robinhood"),
    ("unichain", "Unichain"),
    ("solana", "Solana"),
];

const STYLE: &str = r#"<style>
.schits{background:var(--card);border:1px solid var(--line);border-radius:14px;overflow:hidden;margin:0 0 12px}.schits:empty{display:none}.schits a{display:grid;grid-template-columns:32px minmax(0,1fr) auto;gap:12px;align-items:center;padding:10px 16px;border-bottom:1px solid var(--line);color:var(--text)}.schits a:last-child{border-bottom:0}@media (hover:hover){.schits a:hover{background:var(--card2)}}
.schits .lg{position:relative;width:32px;height:32px;border-radius:50%;background:var(--card2);display:grid;place-items:center;font-size:var(--t-foot);color:var(--mute);overflow:hidden}.schits .lg img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover}
.schits b{display:block;font-weight:600;font-size:var(--t-sub)}.schits span{display:block;color:var(--mute);font-size:var(--t-foot);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.schits .r{text-align:right}.schits .r b{font-weight:400;font-variant-numeric:tabular-nums}
.scform{margin:8px 0}.scform .tb-q{flex-basis:420px}
.schero{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;flex-wrap:wrap;background:var(--card);border:1px solid var(--line);border-radius:16px;padding:18px 20px;margin:12px 0}
.scgrade{display:flex;align-items:center;gap:14px;background:var(--card2);border:1px solid var(--line2);border-radius:14px;padding:12px 16px;flex-shrink:0}
.scletter{width:54px;height:54px;border-radius:14px;background:var(--text);color:var(--bg);display:grid;place-items:center;font-size:var(--t-title);font-weight:600;letter-spacing:var(--tight)}
.scchips{display:flex;gap:6px;flex-wrap:wrap;margin-top:10px}
.scchip{display:inline-flex;align-items:center;gap:5px;padding:4px 10px;border-radius:999px;font-size:var(--t-foot);font-weight:600;background:var(--card2);border:1px solid var(--line);color:var(--soft);text-decoration:none}
.scchip.ok{color:var(--green);border-color:color-mix(in srgb,var(--green) 35%,transparent)}
.scchip.warn{color:var(--amber);border-color:color-mix(in srgb,var(--amber) 35%,transparent)}
.scchip.bad{color:var(--red);border-color:color-mix(in srgb,var(--red) 35%,transparent)}
.sckpis{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:10px;margin:12px 0}
@media(max-width:760px){.sckpis{grid-template-columns:repeat(2,minmax(0,1fr))}}
.sctile{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:12px 14px;min-width:0}
.sctile .k{color:var(--mute);font-size:var(--t-cap);text-transform:none;letter-spacing:0}
.sctile .v{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title3);font-weight:600;margin-top:3px;overflow-wrap:anywhere}
.sctile .sub{color:var(--mute);font-size:var(--t-foot);margin-top:4px}
.sctile.ok .v{color:var(--green)}.sctile.bad .v{color:var(--red)}.sctile.warn .v{color:var(--amber)}
.scgrid2{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin:12px 0}
@media(max-width:820px){.scgrid2{grid-template-columns:1fr}}
.scpanel{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px;min-width:0}
.scpanel h2{margin:0 0 4px;font-size:var(--t-head);font-weight:600}
.scsub{color:var(--mute);font-size:var(--t-foot);margin-bottom:12px}
.scbar{position:relative;height:8px;border-radius:4px;background:var(--card2);margin-top:6px;overflow:hidden}
.scbar>i{position:absolute;left:0;top:0;bottom:0;border-radius:4px;display:block}
.scstack{display:flex;height:14px;border-radius:6px;overflow:hidden;gap:2px;margin:10px 0}
.scrow{display:flex;justify-content:space-between;align-items:center;gap:10px;padding:8px 0;border-top:1px solid var(--line);font-size:var(--t-sub)}
.scrow:first-of-type{border-top:0}.scrow{flex-wrap:wrap}.scrow a.scmono{white-space:nowrap}
@media(max-width:640px){.sckpis[style*="repeat(4"]{grid-template-columns:repeat(2,minmax(0,1fr))!important}.sctile>div:has(>.v){flex-wrap:wrap}}.sctile>div>.v{overflow-wrap:normal;white-space:nowrap}
.scsig{display:flex;align-items:center;gap:10px;padding:9px 11px;border-radius:10px;margin-bottom:6px;font-size:var(--t-sub);background:var(--card2)}
.scdot{width:8px;height:8px;border-radius:4px;flex-shrink:0}
.scdot.ok{background:var(--green)}.scdot.warn{background:var(--amber)}.scdot.bad{background:var(--red)}
.scmono{font-family:var(--mono)}
.scsvg{width:100%;height:auto;display:block;overflow:visible}
</style>"#;

fn chain_of(qm: &HashMap<String, String>) -> &'static str {
    let raw = q(qm, "chain").to_lowercase();
    if raw == "bsc" {
        return "bnb";
    }
    CHAINS.iter().map(|c| c.0).find(|c| *c == raw).unwrap_or("base")
}

fn short_addr(a: &str) -> String {
    if a.len() > 14 && a.is_ascii() {
        format!("{}…{}", &a[..6], &a[a.len() - 4..])
    } else {
        a.to_string()
    }
}

fn fmt_price(p: f64) -> String {
    if p >= 1000.0 {
        usd(p)
    } else if p >= 1.0 {
        format!("${p:.2}")
    } else if p >= 0.01 {
        format!("${p:.4}")
    } else {
        format!("${p:.6}")
    }
}

fn fmt_delta(v: f64, suffix: &str, invert: bool) -> String {
    if !v.is_finite() || v.abs() < 0.05 {
        return String::new();
    }
    let up = v > 0.0;
    let good = if invert { !up } else { up };
    let cls = if good { "ok" } else { "bad" };
    let sign = if up { "+" } else { "" };
    format!(r#"<span class="scchip {cls}" style="padding:1px 7px;font-size:var(--t-cap)">{sign}{v:.1}{suffix}</span>"#)
}

fn ordinal(n: f64) -> String {
    let r = n.round() as i64;
    let t = r % 100;
    let suf = if (11..=13).contains(&t) {
        "th"
    } else {
        match r % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{r}{suf}")
}

fn age_label(created_ms: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let days = ((now - created_ms).max(0)) / 86_400_000;
    if days < 1 {
        "Launched today".into()
    } else if days < 60 {
        format!("{days}d old")
    } else {
        let m = days / 30;
        if m < 24 { format!("{m}mo old") } else { format!("{}y old", m / 12) }
    }
}

fn tone_cls(t: &str) -> &'static str {
    match t {
        "good" => "ok",
        "warn" => "warn",
        "bad" => "bad",
        _ => "",
    }
}

fn stance_label(st: &str) -> (&'static str, &'static str) {
    match st {
        "good" => ("Good for LP", "ok"),
        "avoid" => ("Avoid LP for now", "bad"),
        _ => ("LP with care", "warn"),
    }
}

fn render_price_svg(history: &[Value], volumes: &[Value], price_usd: f64, lo_pct: f64, hi_pct: f64) -> String {
    let pts: Vec<(i64, f64)> = history
        .iter()
        .filter_map(|p| Some((p.get(0)?.as_i64()?, p.get(1)?.as_f64()?)))
        .collect();
    if pts.len() < 3 || !(price_usd > 0.0) {
        return r#"<div class="muted" style="padding:24px 0;text-align:center">No multi-day price history available for this pool yet.</div>"#.into();
    }
    let vol_map: HashMap<i64, f64> = volumes
        .iter()
        .filter_map(|v| Some((v.get(0)?.as_i64()?, v.get(1)?.as_f64()?)))
        .collect();
    let vols: Vec<f64> = pts.iter().map(|(t, _)| vol_map.get(t).copied().unwrap_or(0.0)).collect();
    let v_max = vols.iter().copied().fold(1.0_f64, f64::max);

    let band_lo = price_usd * (1.0 + lo_pct / 100.0);
    let band_hi = price_usd * (1.0 + hi_pct / 100.0);
    let mut lo = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min).min(band_lo);
    let mut hi = pts.iter().map(|p| p.1).fold(0.0_f64, f64::max).max(band_hi);
    let pad = ((hi - lo) * 0.08).max(hi * 0.02);
    lo = (lo - pad).max(0.0);
    hi += pad;
    let span = (hi - lo).max(1e-12);

    let (w, h, vh, gap) = (640.0_f64, 170.0_f64, 42.0_f64, 10.0_f64);
    let total_h = h + gap + vh + 18.0;
    let x_at = |i: usize| if pts.len() < 2 { w / 2.0 } else { (i as f64 / (pts.len() - 1) as f64) * w };
    let y_at = |v: f64| 8.0 + (1.0 - (v - lo) / span) * (h - 14.0);

    let mut line = String::new();
    for (i, &(_, p)) in pts.iter().enumerate() {
        let cmd = if i == 0 { "M" } else { "L" };
        line.push_str(&format!("{cmd}{:.1} {:.1} ", x_at(i), y_at(p)));
    }
    let y_hi = y_at(band_hi);
    let y_lo = y_at(band_lo);
    let bw = (w / pts.len() as f64 * 0.62).clamp(2.0, 12.0);
    let mut bars = String::new();
    for (i, &v) in vols.iter().enumerate() {
        let up = i == 0 || pts[i].1 >= pts[i - 1].1;
        let bh = (v / v_max * vh).max(if v > 0.0 { 2.0 } else { 0.0 });
        let fill = if up { "var(--green)" } else { "var(--red)" };
        bars.push_str(&format!(
            r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="1.5" fill="{fill}" fill-opacity="0.6"/>"#,
            x_at(i) - bw / 2.0,
            h + gap + vh - bh,
            bw,
            bh
        ));
    }
    let in_range = pts.iter().filter(|&&(_, p)| p >= band_lo && p <= band_hi).count();
    let in_pct = (in_range as f64 / pts.len() as f64 * 100.0).round() as i64;
    let d_first = chrono::DateTime::from_timestamp(pts[0].0, 0).map(|d| d.format("%d %b").to_string()).unwrap_or_default();
    let d_last = chrono::DateTime::from_timestamp(pts.last().unwrap().0, 0).map(|d| d.format("%d %b").to_string()).unwrap_or_default();

    format!(
        r#"<div class="scsub">{days} days daily closes · suggested LP range ({lo_pct:.0}% to +{hi_pct:.0}%) held on <b>{in_range}/{days} days ({in_pct}%)</b></div>
<svg class="scsvg" viewBox="0 0 {w} {total_h}">
  <rect x="0" y="{y_hi:.1}" width="{w}" height="{rh:.1}" fill="var(--green)" fill-opacity="0.12"/>
  <line x1="0" x2="{w}" y1="{y_hi:.1}" y2="{y_hi:.1}" stroke="var(--green)" stroke-width="1.2" stroke-dasharray="5 4"/>
  <line x1="0" x2="{w}" y1="{y_lo:.1}" y2="{y_lo:.1}" stroke="var(--green)" stroke-width="1.2" stroke-dasharray="5 4"/>
  <path d="{line}" fill="none" stroke="var(--text)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>
  {bars}
  <text x="0" y="{lbl_y:.1}" fill="var(--mute)" font-size="11">{d_first}</text>
  <text x="{w}" y="{lbl_y:.1}" text-anchor="end" fill="var(--mute)" font-size="11">{d_last}</text>
  <text x="{w}" y="12" text-anchor="end" fill="var(--mute)" font-size="11">{hi_s}</text>
  <text x="{w}" y="{h_s:.1}" text-anchor="end" fill="var(--mute)" font-size="11">{lo_s}</text>
</svg>"#,
        days = pts.len(),
        rh = (y_lo - y_hi).max(1.0),
        lbl_y = total_h - 2.0,
        hi_s = esc(&fmt_price(hi)),
        lo_s = esc(&fmt_price(lo)),
        h_s = h - 4.0,
    )
}

fn render_daily_netflow_svg(days: &[Value]) -> String {
    if days.is_empty() {
        return String::new();
    }
    let max_abs = days.iter().map(|d| d["netUsd"].as_f64().unwrap_or(0.0).abs()).fold(1.0_f64, f64::max);
    let r_max = days.iter().map(|d| d["runningUsd"].as_f64().unwrap_or(0.0).abs()).fold(1.0_f64, f64::max);
    let (w, h) = (640.0_f64, 110.0_f64);
    let mid = h / 2.0;
    let step = w / days.len() as f64;
    let bw = (step * 0.68).clamp(2.0, 14.0);
    let mut bars = String::new();
    let mut line = String::new();
    for (i, d) in days.iter().enumerate() {
        let cx = step * i as f64 + step / 2.0;
        let net = d["netUsd"].as_f64().unwrap_or(0.0);
        let bh = (net.abs() / max_abs * (mid - 6.0)).max(1.5);
        let (y, fill) = if net >= 0.0 { (mid - bh, "var(--green)") } else { (mid, "var(--red)") };
        bars.push_str(&format!(r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="1.5" fill="{fill}" fill-opacity="0.75"/>"#, cx - bw / 2.0, y, bw, bh));
        let ry = mid - (d["runningUsd"].as_f64().unwrap_or(0.0) / r_max) * (mid - 8.0);
        line.push_str(&format!("{}{cx:.1} {ry:.1} ", if i == 0 { "M" } else { "L" }));
    }
    format!(
        r#"<svg class="scsvg" viewBox="0 0 {w} {h}"><line x1="0" x2="{w}" y1="{mid:.1}" y2="{mid:.1}" stroke="var(--line2)" stroke-width="1"/>{bars}<path d="{line}" fill="none" stroke="var(--text)" stroke-width="1.6" stroke-dasharray="4 3" stroke-opacity="0.8"/></svg>"#
    )
}

fn render_flow_svg(flow: &Value) -> String {
    let hours = flow["hours"].as_array().map(|v| v.as_slice()).unwrap_or(&[]);
    if hours.is_empty() {
        return r#"<div class="muted" style="padding:20px 0;text-align:center">No recent swaps recorded on the main pool.</div>"#.into();
    }
    let max_v = hours
        .iter()
        .map(|h| h["buyUsd"].as_f64().unwrap_or(0.0).max(h["sellUsd"].as_f64().unwrap_or(0.0)))
        .fold(1.0_f64, f64::max);
    let (w, h) = (560.0_f64, 130.0_f64);
    let mid = h / 2.0;
    let step = w / hours.len() as f64;
    let bw = (step * 0.62).clamp(3.0, 22.0);
    let mut bars = String::new();
    let mut run_line = String::new();
    let r_max = hours.iter().map(|x| x["runningUsd"].as_f64().unwrap_or(0.0).abs()).fold(1.0_f64, f64::max);
    for (i, hr) in hours.iter().enumerate() {
        let cx = step * i as f64 + step / 2.0;
        let b = hr["buyUsd"].as_f64().unwrap_or(0.0);
        let s = hr["sellUsd"].as_f64().unwrap_or(0.0);
        let bh = (b / max_v) * (mid - 8.0);
        let sh = (s / max_v) * (mid - 8.0);
        if bh >= 1.0 {
            bars.push_str(&format!(r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="2" fill="var(--green)" fill-opacity="0.8"/>"#, cx - bw / 2.0, mid - 1.0 - bh, bw, bh));
        }
        if sh >= 1.0 {
            bars.push_str(&format!(r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="2" fill="var(--red)" fill-opacity="0.8"/>"#, cx - bw / 2.0, mid + 1.0, bw, sh));
        }
        let ry = mid - (hr["runningUsd"].as_f64().unwrap_or(0.0) / r_max) * (mid - 10.0);
        let cmd = if i == 0 { "M" } else { "L" };
        run_line.push_str(&format!("{cmd}{cx:.1} {ry:.1} "));
    }
    let first_t = hours.first().and_then(|x| x["at"].as_i64()).and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%H:%M UTC").to_string()).unwrap_or_default();
    let last_t = hours.last().and_then(|x| x["at"].as_i64()).and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%H:%M UTC").to_string()).unwrap_or_default();
    format!(
        r#"<svg class="scsvg" viewBox="0 0 {w} {vh}">
  <line x1="0" x2="{w}" y1="{mid:.1}" y2="{mid:.1}" stroke="var(--line2)" stroke-width="1"/>
  {bars}
  <path d="{run_line}" fill="none" stroke="var(--text)" stroke-width="1.8" stroke-dasharray="4 3" stroke-opacity="0.85"/>
  <text x="0" y="{ly:.1}" fill="var(--mute)" font-size="11">{first_t}</text>
  <text x="{w}" y="{ly:.1}" text-anchor="end" fill="var(--mute)" font-size="11">{last_t}</text>
</svg>"#,
        vh = h + 16.0,
        ly = h + 13.0
    )
}

/// Pure renderer for the full `token_scan` JSON result (unit-tested).
pub fn render_scan(d: &Value, refresh_href: &str) -> String {
    let mut h = String::from(STYLE);
    let sym = s(d, "symbol");
    let name = s(d, "name");
    let chain = s(d, "chain");
    let token = s(d, "token");
    let explorer = s(d, "explorer");
    let score = d["grade"]["score"].as_f64().unwrap_or(0.0);
    let letter = d["grade"]["letter"].as_str().unwrap_or("?");
    let capped = d["grade"]["capped"].as_str();
    let (stance_txt, stance_cls) = stance_label(d["lp"]["stance"].as_str().unwrap_or("careful"));
    let headline = d["headline"]["text"].as_str().unwrap_or("");
    let sig_count = d["signals"].as_array().map(|a| a.len()).unwrap_or(0);

    // ── Hero ──
    let mut chips = format!(r#"<span class="scchip">{}</span><span class="scchip scmono">{}</span>"#, esc(chain), esc(&short_addr(token)));
    if let Some(p) = d["priceUsd"].as_f64() {
        chips.push_str(&format!(r#"<span class="scchip scmono">{}</span>"#, esc(&fmt_price(p))));
    }
    if let Some(c) = d["meta"]["createdAt"].as_i64() {
        chips.push_str(&format!(r#"<span class="scchip">{}</span>"#, esc(&age_label(c))));
    }
    if let Some(w) = d["meta"]["websites"].as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
        chips.push_str(&format!(r#"<a class="scchip" href="{}" target="_blank" rel="noreferrer noopener">Website ↗</a>"#, esc(w)));
    }
    for soc in d["meta"]["socials"].as_array().into_iter().flatten().take(3) {
        if let (Some(t), Some(u)) = (soc["type"].as_str(), soc["url"].as_str()) {
            let lbl = if t == "twitter" { "X" } else { t };
            chips.push_str(&format!(r#"<a class="scchip" href="{}" target="_blank" rel="noreferrer noopener">{} ↗</a>"#, esc(u), esc(lbl)));
        }
    }
    let cap_html = capped.map(|c| format!(r#"<div style="color:var(--amber);font-size:var(--t-cap);margin-top:2px">Capped: {}</div>"#, esc(c))).unwrap_or_default();

    h.push_str(&format!(
        r#"<div class="schero">
  <div style="min-width:0;flex:1 1 300px">
    <div style="display:flex;align-items:baseline;gap:10px;flex-wrap:wrap">
      <span style="font-size:var(--t-title);font-weight:600;letter-spacing:var(--tight)">{sym}</span>
      <span class="muted" style="font-size:var(--t-sub)">{name}</span>
    </div>
    <div class="scchips">{chips}</div>
    <div style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin-top:12px">
      <span class="scchip {stance_cls}">{stance_txt}</span>
      <span style="font-size:var(--t-sub);font-weight:600">{headline}</span>
    </div>
    <div class="muted" style="font-size:var(--t-foot);margin-top:8px;display:flex;align-items:center;gap:12px;flex-wrap:wrap">
      <span>{sig_count} signal{s_pl}</span>
      <a href="{refresh_href}" style="color:var(--green);font-weight:600;text-decoration:none">↻ Refresh live data</a>
    </div>
  </div>
  <div class="scgrade">
    <div class="scletter">{letter}</div>
    <div>
      <div class="muted" style="font-size:var(--t-cap);text-transform:none">BTB Grade</div>
      <div class="scmono" style="font-size:var(--t-title2);font-weight:600">{score:.0}<span class="muted" style="font-size:var(--t-sub)"> / 100</span></div>
      {cap_html}
    </div>
  </div>
</div>"#,
        sym = esc(sym),
        name = esc(name),
        headline = esc(headline),
        s_pl = if sig_count == 1 { "" } else { "s" },
        refresh_href = esc(refresh_href),
        letter = esc(letter),
    ));

    // ── Top KPIs ──
    let price_s = d["priceUsd"].as_f64().map(fmt_price).unwrap_or_else(|| "n/a".into());
    let ch24 = d["change"]["h24"].as_f64().map(|c| fmt_delta(c, "%", false)).unwrap_or_default();
    let mcap_s = d["marketCapUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
    let fdv_s = d["fdvUsd"].as_f64().map(|f| format!("FDV {}", usd(f))).unwrap_or_else(|| "Live".into());
    let liq_s = usd(d["liquidityUsd"].as_f64().unwrap_or(0.0));
    let pool_n = d["poolCount"].as_u64().unwrap_or(0);
    let vol_s = usd(d["volume24hUsd"].as_f64().unwrap_or(0.0));
    let b24 = d["txns24h"]["buys"].as_u64().unwrap_or(0);
    let s24 = d["txns24h"]["sells"].as_u64().unwrap_or(0);
    let holders_s = d["holders"].as_u64().map(thousands).unwrap_or_else(|| "n/a".into());
    let top10_s = d["top10Share"].as_f64().map(|x| format!("{:.1}%", x * 100.0)).unwrap_or_else(|| "n/a".into());
    let lo_pct = d["lp"]["lowerPct"].as_f64().unwrap_or(-15.0);
    let hi_pct = d["lp"]["upperPct"].as_f64().unwrap_or(15.0);

    h.push_str(&format!(
        r#"<div class="sckpis">
  <div class="sctile"><div class="k">Price</div><div class="v">{price_s}</div><div class="sub">{ch24} 24h</div></div>
  <div class="sctile"><div class="k">Market cap</div><div class="v">{mcap_s}</div><div class="sub">{fdv_s}</div></div>
  <div class="sctile"><div class="k">Liquidity</div><div class="v">{liq_s}</div><div class="sub">{pool_n} pool{p_pl}</div></div>
  <div class="sctile"><div class="k">Volume, 24h</div><div class="v">{vol_s}</div><div class="sub">{b24} buys · {s24} sells</div></div>
  <div class="sctile"><div class="k">Holders</div><div class="v">{holders_s}</div><div class="sub">Top 10: {top10_s}</div></div>
  <div class="sctile ok"><div class="k">Suggested LP range</div><div class="v">{lo_pct:.0}% to +{hi_pct:.0}%</div><div class="sub">{stance_txt}</div></div>
</div>"#,
        p_pl = if pool_n == 1 { "" } else { "s" },
    ));

    // ── What changed (since previous scan) ──
    if let Some(wc) = d["whatChanged"].as_object() {
        let mut items = String::new();
        if let Some(gd) = wc.get("gradeDelta").and_then(|v| v.as_f64()) {
            items.push_str(&format!(r#"<span class="scchip">Grade {}</span>"#, fmt_delta(gd, " pts", false)));
        }
        if let Some(hd) = wc.get("holdersDelta").and_then(|v| v.as_i64()).filter(|&x| x != 0) {
            items.push_str(&format!(r#"<span class="scchip">Holders {}{hd}</span>"#, if hd > 0 { "+" } else { "" }));
        }
        if let Some(ld) = wc.get("liquidityDeltaPct").and_then(|v| v.as_f64()) {
            items.push_str(&format!(r#"<span class="scchip">Liquidity {}</span>"#, fmt_delta(ld, "%", false)));
        }
        if let Some(td) = wc.get("top10DeltaPts").and_then(|v| v.as_f64()) {
            items.push_str(&format!(r#"<span class="scchip">Top 10 {}</span>"#, fmt_delta(td, " pts", true)));
        }
        let mut sigs = String::new();
        for a in wc.get("addedSignals").and_then(|v| v.as_array()).into_iter().flatten() {
            let t = tone_cls(a["tone"].as_str().unwrap_or(""));
            sigs.push_str(&format!(r#"<div class="scsig"><span class="scchip {t}">New</span><span>{}</span></div>"#, esc(a["text"].as_str().unwrap_or(""))));
        }
        for c in wc.get("clearedSignals").and_then(|v| v.as_array()).into_iter().flatten() {
            sigs.push_str(&format!(r#"<div class="scsig"><span class="scchip">Cleared</span><span class="muted" style="text-decoration:line-through">{}</span></div>"#, esc(c.as_str().unwrap_or(""))));
        }
        h.push_str(&format!(r#"<section class="scpanel" style="margin:12px 0"><h2>What changed</h2><div class="scsub">Since the previous scan</div><div class="scchips" style="margin-top:0;margin-bottom:8px">{items}</div>{sigs}</section>"#));
    }

    // ── Against N tokens (Fleet Percentile Ranks) ──
    if let Some(rk) = d["ranks"].as_object() {
        let fn_n = rk.get("fleetN").and_then(|v| v.as_u64()).unwrap_or(0);
        let rank_rows: [(&str, Option<f64>, String, bool); 6] = [
            ("Grade score", rk.get("grade").and_then(|v| v.as_f64()), format!("{score:.0}"), false),
            ("Market cap", rk.get("marketCap").and_then(|v| v.as_f64()), mcap_s.clone(), false),
            ("Liquidity", rk.get("liquidity").and_then(|v| v.as_f64()), liq_s.clone(), false),
            ("Volume 24h", rk.get("volume24h").and_then(|v| v.as_f64()), vol_s.clone(), false),
            ("Holders", rk.get("holders").and_then(|v| v.as_f64()), holders_s.clone(), false),
            ("Top 10 share", rk.get("top10Share").and_then(|v| v.as_f64()), top10_s.clone(), true),
        ];
        let mut cards = String::new();
        for (lbl, pct, val, invert) in rank_rows {
            let (ord_s, w_pct, color, sub) = match pct {
                Some(p) => {
                    let good = if invert { 100.0 - p } else { p };
                    let col = if good >= 60.0 { "var(--green)" } else if good >= 30.0 { "var(--amber)" } else { "var(--red)" };
                    let dir = if p >= 50.0 { format!("Above {:.0}% of tokens", p) } else { format!("Below {:.0}% of tokens", 100.0 - p) };
                    (ordinal(p), p.clamp(3.0, 100.0), col, dir)
                }
                None => ("n/a".into(), 0.0, "var(--mute)", "No data".into()),
            };
            cards.push_str(&format!(
                r#"<div class="sctile"><div class="k">{lbl}</div><div style="display:flex;align-items:baseline;gap:8px;margin-top:3px"><span class="v">{ord_s}</span><span class="muted scmono" style="font-size:var(--t-foot)">{val}</span></div><div class="scbar"><i style="width:{w_pct:.0}%;background:{color}"></i></div><div class="sub">{sub}</div></div>"#
            ));
        }
        h.push_str(&format!(r#"<section class="scpanel" style="margin:12px 0"><h2>Against {fn_n} scanned tokens</h2><div class="scsub">Percentile ranks across BTB's scanned fleet</div><div class="sckpis" style="margin:0">{cards}</div></section>"#));
    }

    // ── Price Chart (60d) + Grade Pillars ──
    let price_svg = render_price_svg(
        d["history"].as_array().map(|v| v.as_slice()).unwrap_or(&[]),
        d["volumeHistory"].as_array().map(|v| v.as_slice()).unwrap_or(&[]),
        d["priceUsd"].as_f64().unwrap_or(0.0),
        lo_pct,
        hi_pct,
    );
    let mut pillars_html = String::new();
    let fleet_pillars = d["ranks"]["pillars"].as_object();
    for p in d["pillars"].as_array().into_iter().flatten() {
        let key = p["key"].as_str().unwrap_or("");
        let lbl = p["label"].as_str().unwrap_or("");
        let w = (p["weight"].as_f64().unwrap_or(0.0) * 100.0).round() as i64;
        let sc = p["score"].as_f64();
        let note_s = p["note"].as_str().unwrap_or("");
        let (sc_s, bar_w, col) = match sc {
            Some(v) => (format!("{v:.0}"), v.clamp(0.0, 100.0), if v >= 70.0 { "var(--green)" } else if v >= 40.0 { "var(--amber)" } else { "var(--red)" }),
            None => ("n/a".into(), 0.0, "var(--mute)"),
        };
        let med_mark = fleet_pillars
            .and_then(|fp| fp.get(key))
            .and_then(|b| b["median"].as_f64())
            .map(|m| format!(r#"<span title="Fleet median {m:.0}" style="position:absolute;left:{m:.0}%;top:0;bottom:0;width:2px;background:var(--text);opacity:0.6"></span>"#))
            .unwrap_or_default();
        pillars_html.push_str(&format!(
            r#"<div style="margin-bottom:12px"><div style="display:flex;justify-content:space-between;font-size:var(--t-sub)"><b>{} <span class="muted" style="font-weight:400">{w}%</span></b><span class="scmono" style="font-weight:600">{sc_s}</span></div><div class="scbar"><i style="width:{bar_w:.0}%;background:{col}"></i>{med_mark}</div><div class="muted" style="font-size:var(--t-cap);margin-top:3px">{}</div></div>"#,
            esc(lbl), esc(note_s)
        ));
    }
    h.push_str(&format!(
        r#"<div class="scgrid2"><section class="scpanel"><h2>Price &amp; LP range (up to 60D)</h2>{price_svg}</section><section class="scpanel"><h2>BTB Grade breakdown</h2><div class="scsub">5 weighted pillars (white tick = fleet median)</div>{pillars_html}</section></div>"#
    ));

    // ── Today by Hour / DEX Netflow + Supply Concentration ──
    let flow_panel = if d["flow"].is_object() {
        let f = &d["flow"];
        let net = f["netUsd"].as_f64().unwrap_or(0.0);
        let net_cls = if net >= 0.0 { "ok" } else { "bad" };
        let net_sign = if net >= 0.0 { "+" } else { "−" };
        let bu = usd(f["buyUsd"].as_f64().unwrap_or(0.0));
        let su = usd(f["sellUsd"].as_f64().unwrap_or(0.0));
        let bc = f["buys"].as_u64().unwrap_or(0);
        let sc = f["sells"].as_u64().unwrap_or(0);
        let wal = f["wallets"].as_u64().unwrap_or(0);
        let org = f["organicTraderPct"].as_f64().unwrap_or(0.0);
        let svg = render_flow_svg(f);
        format!(
            r#"<section class="scpanel"><h2>DEX netflow by UTC hour</h2><div class="scsub">Last {} swaps on deepest pool · {wal} unique wallets ({org:.0}% unique traders)</div><div style="display:flex;align-items:baseline;gap:12px;flex-wrap:wrap;margin-bottom:8px"><span class="scmono" style="font-size:var(--t-title2);font-weight:600;color:var(--{c})">{net_sign}{}</span><span style="color:var(--green);font-size:var(--t-foot)">Bought {bu} ({bc})</span><span style="color:var(--red);font-size:var(--t-foot)">Sold {su} ({sc})</span></div>{svg}</section>"#,
            f["trades"].as_u64().unwrap_or(0),
            usd(net.abs()),
            c = if net_cls == "ok" { "green" } else { "red" }
        )
    } else {
        r#"<section class="scpanel"><h2>DEX netflow by UTC hour</h2><div class="scsub">Recent swaps on deepest pool</div><div class="muted" style="padding:20px 0">No recent swap feed available for this pool.</div></section>"#.into()
    };

    let conc_panel = if let Some(c) = d["concentration"].as_object() {
        let parts: [(&str, f64, &str); 5] = [
            ("Top 10", c.get("top10").and_then(|v| v.as_f64()).unwrap_or(0.0), "var(--text)"),
            ("Ranks 11 to 50", c.get("r11to50").and_then(|v| v.as_f64()).unwrap_or(0.0), "color-mix(in srgb,var(--text) 62%,transparent)"),
            ("Ranks 51 to 100", c.get("r51to100").and_then(|v| v.as_f64()).unwrap_or(0.0), "color-mix(in srgb,var(--text) 38%,transparent)"),
            ("Pools & lockers", c.get("pools").and_then(|v| v.as_f64()).unwrap_or(0.0), "var(--green)"),
            ("Everyone else", c.get("rest").and_then(|v| v.as_f64()).unwrap_or(0.0), "color-mix(in srgb,var(--text) 16%,transparent)"),
        ];
        let segs: String = parts
            .iter()
            .filter(|p| p.1 > 0.002)
            .map(|(l, v, col)| format!(r#"<div title="{l}: {:.1}%" style="flex:{v};background:{col}"></div>"#, v * 100.0))
            .collect();
        let rows: String = parts
            .iter()
            .map(|(l, v, col)| format!(r#"<div class="scrow"><span style="display:inline-flex;align-items:center;gap:8px"><i style="width:10px;height:10px;border-radius:3px;background:{col};display:inline-block"></i>{l}</span><b class="scmono">{:.1}%</b></div>"#, v * 100.0))
            .collect();
        format!(
            r#"<section class="scpanel"><h2>Supply concentration</h2><div class="scsub">Burn addresses excluded ({})</div><div class="scmono" style="font-size:var(--t-title2);font-weight:600">{:.1}% <span class="muted" style="font-size:var(--t-foot);font-weight:400">held by top 10</span></div><div class="scstack">{segs}</div>{rows}</section>"#,
            esc(d["holderSource"].as_str().unwrap_or("Explorer")),
            parts[0].1 * 100.0
        )
    } else {
        format!(r#"<section class="scpanel"><h2>Supply concentration</h2><div class="scsub">Burn addresses excluded</div><div class="muted" style="padding:20px 0">Top 10 share: {top10_s}. Full rank breakdown is available on Blockscout-indexed chains.</div></section>"#)
    };
    h.push_str(&format!(r#"<div class="scgrid2">{flow_panel}{conc_panel}</div>"#));

    // ── Holder Cohorts (Shrimp / Lobster / Dolphin / Whale) + USD Tiers ──
    if let Some(coh) = d["cohorts"].as_object() {
        let exact = coh.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
        let sampled = coh.get("sampledTop").and_then(|v| v.as_u64()).unwrap_or(0);
        let sub = if exact {
            "All active holders grouped by USD balance".to_string()
        } else {
            format!("Computed from top {sampled} holders (Whale & Dolphin tiers are typically exact)")
        };
        let mut tiles = String::new();
        for c in coh.get("cohorts").and_then(|v| v.as_array()).into_iter().flatten() {
            tiles.push_str(&format!(
                r#"<div class="sctile"><div class="k">{} ({})</div><div class="v">{}</div><div class="sub">{} held</div></div>"#,
                esc(c["name"].as_str().unwrap_or("")),
                esc(c["range"].as_str().unwrap_or("")),
                thousands(c["wallets"].as_u64().unwrap_or(0)),
                usd(c["usd"].as_f64().unwrap_or(0.0)),
            ));
        }
        let tiers = &coh["tiers"];
        let tier_line = format!(
            r#"<div class="scchips" style="margin-top:10px"><span class="scchip">$5+: {}</span><span class="scchip">$100+: {}</span><span class="scchip">$1k+: {}</span><span class="scchip">$10k+: {}</span><span class="scchip">$100k+: {}</span></div>"#,
            thousands(tiers["gte5"].as_u64().unwrap_or(0)),
            thousands(tiers["gte100"].as_u64().unwrap_or(0)),
            thousands(tiers["gte1k"].as_u64().unwrap_or(0)),
            thousands(tiers["gte10k"].as_u64().unwrap_or(0)),
            thousands(tiers["gte100k"].as_u64().unwrap_or(0)),
        );
        h.push_str(&format!(r#"<section class="scpanel" style="margin:12px 0"><h2>Holder cohorts &amp; tiers</h2><div class="scsub">{sub}</div><div class="sckpis" style="grid-template-columns:repeat(4,minmax(0,1fr));margin:0">{tiles}</div>{tier_line}</section>"#));
    }

    // ── 60D Daily DEX Netflow (estimated from OHLCV) ──
    if let Some(dn) = d["dailyNetflow"].as_object() {
        let days_arr = dn.get("days").and_then(|v| v.as_array()).map(|v| v.as_slice()).unwrap_or(&[]);
        let n_days = dn.get("daysCount").and_then(|v| v.as_u64()).unwrap_or(days_arr.len() as u64);
        let net_buy_days = dn.get("netBuyDays").and_then(|v| v.as_u64()).unwrap_or(0);
        let buy_u = dn.get("buyUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let sell_u = dn.get("sellUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let net_u = dn.get("netUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let buy_pct = dn.get("buySharePct").and_then(|v| v.as_f64()).unwrap_or(50.0);
        let net_col = if net_u >= 0.0 { "var(--green)" } else { "var(--red)" };
        let net_sign = if net_u >= 0.0 { "+" } else { "−" };
        let svg = render_daily_netflow_svg(days_arr);
        h.push_str(&format!(
            r#"<section class="scpanel" style="margin:12px 0"><div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap"><h2 style="margin:0">DEX netflow ({n_days}D)</h2><span class="scchip warn">Estimated from daily OHLCV</span></div><div class="scsub">{net_buy_days} of {n_days} net buying days · {buy_pct:.0}% buy share</div><div style="display:flex;align-items:baseline;gap:14px;flex-wrap:wrap;margin-bottom:8px"><span class="scmono" style="font-size:var(--t-title2);font-weight:600;color:{net_col}">{net_sign}{}</span><span style="color:var(--green);font-size:var(--t-foot)">Buy est. {}</span><span style="color:var(--red);font-size:var(--t-foot)">Sell est. {}</span></div>{svg}</section>"#,
            usd(net_u.abs()), usd(buy_u), usd(sell_u)
        ));
    }

    // ── Supply in Profit, MVRV, Cost Basis & Realized PnL (sampled top wallets, free) ──
    if let Some(pf) = d["profitability"].as_object() {
        let sampled = pf.get("sampledWallets").and_then(|v| v.as_u64()).unwrap_or(0);
        let mvrv = pf.get("mvrv").and_then(|v| v.as_f64()).unwrap_or(1.0);
        let avg_pct = pf.get("avgProfitPct").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let sip = pf.get("supplyInProfitPct").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let wp = pf.get("walletsInProfit").and_then(|v| v.as_u64()).unwrap_or(0);
        let wl = pf.get("walletsInLoss").and_then(|v| v.as_u64()).unwrap_or(0);
        let hval = pf.get("holderValueUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let cbas = pf.get("costBasisUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let diff = pf.get("valueVsCostUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let rpnl = pf.get("sellersRealizedPnlUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let mvrv_cls = if mvrv >= 1.0 { "ok" } else { "bad" };
        let diff_sign = if diff >= 0.0 { "+" } else { "−" };
        let rpnl_sign = if rpnl >= 0.0 { "+" } else { "−" };
        let rpnl_cls = if rpnl >= 0.0 { "ok" } else { "bad" };
        let mut pnl_rows = String::new();
        for row in pf.get("topPnlWallets").and_then(|v| v.as_array()).into_iter().flatten().take(5) {
            let wal = row["wallet"].as_str().unwrap_or("");
            let r_u = row["realizedPnlUsd"].as_f64().unwrap_or(0.0);
            let roi = row["roiPct"].as_f64().unwrap_or(0.0);
            let col = if r_u >= 0.0 { "var(--green)" } else { "var(--red)" };
            let r_s = if r_u >= 0.0 { "+" } else { "−" };
            let link = if !explorer.is_empty() && !wal.is_empty() {
                format!(r#"<a class="scmono" href="{explorer}/address/{wal}" target="_blank" rel="noreferrer">{}</a>"#, esc(&short_addr(wal)))
            } else {
                format!(r#"<span class="scmono">{}</span>"#, esc(&short_addr(wal)))
            };
            pnl_rows.push_str(&format!(
                r#"<div class="scrow"><span style="flex:1">{link}</span><span class="scmono" style="color:{col}"><b>{r_s}{}</b> <span class="muted" style="font-size:var(--t-cap)">({roi:+.0}% ROI)</span></span></div>"#,
                usd(r_u.abs())
            ));
        }
        h.push_str(&format!(
            r#"<section class="scpanel" style="margin:12px 0"><div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap"><h2 style="margin:0">Cost basis, MVRV &amp; realized PnL</h2><span class="scchip warn">Sampled top {sampled} wallets</span></div><div class="scsub">Computed from Blockscout wallet transfers × GeckoTerminal 60d daily OHLCV (free)</div>
<div class="sckpis" style="grid-template-columns:repeat(4,minmax(0,1fr));margin:0 0 10px">
  <div class="sctile {mvrv_cls}"><div class="k">Avg. profit (MVRV)</div><div class="v">{mvrv:.2}×</div><div class="sub">{avg_pct:+.0}% vs cost</div></div>
  <div class="sctile"><div class="k">Supply in profit</div><div class="v">{sip:.0}%</div><div class="sub">{wp} profit · {wl} loss</div></div>
  <div class="sctile"><div class="k">Value vs cost</div><div class="v">{}</div><div class="sub">{diff_sign}{} vs {} cost</div></div>
  <div class="sctile {rpnl_cls}"><div class="k">Sellers' realized PnL</div><div class="v">{rpnl_sign}{}</div><div class="sub">Sampled history</div></div>
</div>{pnl_rows}</section>"#,
            usd(hval), usd(diff.abs()), usd(cbas), usd(rpnl.abs())
        ));
    }

    // ── Whale Flow (1%+ wallets), Smart Money & Retention/Churn ──
    let mut extra_panels: Vec<String> = Vec::new();
    if let Some(wf) = d["whaleFlow"].as_object() {
        let wc = wf.get("whaleCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let ws = wf.get("totalSharePct").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let inf = wf.get("inflowUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let outf = wf.get("outflowUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let net = wf.get("netUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let col = if net >= 0.0 { "var(--green)" } else { "var(--red)" };
        let sign = if net >= 0.0 { "+" } else { "−" };
        let mut moves_html = String::new();
        for mv in wf.get("moves").and_then(|v| v.as_array()).into_iter().flatten().take(5) {
            let dir = mv["dir"].as_str().unwrap_or("in");
            let d_col = if dir == "in" || dir == "buy" { "var(--green)" } else { "var(--red)" };
            let wal = mv["wallet"].as_str().unwrap_or("");
            moves_html.push_str(&format!(
                r#"<div class="scrow"><span style="color:{d_col};font-weight:600;width:36px;text-transform:none">{dir}</span><span class="scmono" style="flex:1">{}</span><b class="scmono">{}</b></div>"#,
                esc(&short_addr(wal)), usd(mv["usd"].as_f64().unwrap_or(0.0))
            ));
        }
        extra_panels.push(format!(
            r#"<section class="scpanel"><h2>Whale flow (1%+ wallets)</h2><div class="scsub">{wc} whale{w_pl} holding {ws:.1}% of live supply</div><div style="display:flex;align-items:baseline;gap:12px;flex-wrap:wrap;margin-bottom:8px"><span class="scmono" style="font-size:var(--t-title3);font-weight:600;color:{col}">{sign}{}</span><span style="color:var(--green);font-size:var(--t-foot)">In {}</span><span style="color:var(--red);font-size:var(--t-foot)">Out {}</span></div>{moves_html}</section>"#,
            usd(net.abs()), usd(inf), usd(outf), w_pl = if wc == 1 { "" } else { "s" }
        ));
    }
    if let Some(sm) = d["smartMoney"].as_object() {
        let tracked = sm.get("trackedWallets").and_then(|v| v.as_u64()).unwrap_or(0);
        let active = sm.get("activeWallets").and_then(|v| v.as_u64()).unwrap_or(0);
        let net = sm.get("netUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let buy_u = sm.get("buyUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let sell_u = sm.get("sellUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let col = if net >= 0.0 { "var(--green)" } else { "var(--red)" };
        let sign = if net >= 0.0 { "+" } else { "−" };
        extra_panels.push(format!(
            r#"<section class="scpanel"><h2>Smart money netflow</h2><div class="scsub">Self-indexed profitable wallets ({tracked} tracked · {active} active in latest swaps)</div><div class="scmono" style="font-size:var(--t-title3);font-weight:600;color:{col}">{sign}{}</div><div class="scrow" style="margin-top:8px"><span class="muted">Bought / Sold</span><b class="scmono">{} / {}</b></div></section>"#,
            usd(net.abs()), usd(buy_u), usd(sell_u)
        ));
    }
    if let Some(ret) = d["retention"].as_object() {
        let since = ret.get("sinceDay").and_then(|v| v.as_str()).unwrap_or("");
        let retained = ret.get("retained").and_then(|v| v.as_u64()).unwrap_or(0);
        let arrived = ret.get("arrived").and_then(|v| v.as_u64()).unwrap_or(0);
        let left = ret.get("left").and_then(|v| v.as_u64()).unwrap_or(0);
        let churn = ret.get("churnPct").and_then(|v| v.as_f64()).unwrap_or(0.0);
        extra_panels.push(format!(
            r#"<section class="scpanel"><h2>Retention &amp; churn</h2><div class="scsub">Top-200 holder set vs {since}</div><div class="scmono" style="font-size:var(--t-title3);font-weight:600">{churn:.1}% <span class="muted" style="font-size:var(--t-foot);font-weight:400">churn</span></div><div class="scrow" style="margin-top:8px"><span class="muted">Retained / Arrived / Left</span><b class="scmono">{retained} / +{arrived} / −{left}</b></div></section>"#
        ));
    }
    if !extra_panels.is_empty() {
        let cols = if extra_panels.len() == 1 { "1fr" } else { "repeat(2,minmax(0,1fr))" };
        h.push_str(&format!(r#"<div class="scgrid2" style="grid-template-columns:{cols}">{}</div>"#, extra_panels.join("")));
    }

    // ── Biggest Trades + Top 10 Wallets ──
    let big_trades = d["flow"]["big"].as_array().map(|v| v.as_slice()).unwrap_or(&[]);
    let top_holders = d["topHolders"].as_array().map(|v| v.as_slice()).unwrap_or(&[]);
    if !big_trades.is_empty() || !top_holders.is_empty() {
        let mut left = String::new();
        if !big_trades.is_empty() {
            let mut rows = String::new();
            for tr in big_trades.iter().take(10) {
                let buy = tr["buy"].as_bool().unwrap_or(false);
                let col = if buy { "var(--green)" } else { "var(--red)" };
                let wal = tr["wallet"].as_str().unwrap_or("");
                let href = if !explorer.is_empty() && !wal.is_empty() {
                    format!(r#"<a class="scmono" href="{explorer}/address/{wal}" target="_blank" rel="noreferrer">{}</a>"#, esc(&short_addr(wal)))
                } else {
                    format!(r#"<span class="scmono">{}</span>"#, esc(&short_addr(wal)))
                };
                rows.push_str(&format!(
                    r#"<div class="scrow"><span style="color:{col};font-weight:600;width:36px">{}</span><span style="flex:1">{href}</span><b class="scmono">{}</b></div>"#,
                    if buy { "Buy" } else { "Sell" },
                    usd(tr["usd"].as_f64().unwrap_or(0.0))
                ));
            }
            left = format!(r#"<section class="scpanel"><h2>Biggest recent trades</h2><div class="scsub">Largest swaps among the last 300 on the main pool</div>{rows}</section>"#);
        }
        let mut right = String::new();
        if !top_holders.is_empty() {
            let mut rows = String::new();
            for (i, th) in top_holders.iter().take(10).enumerate() {
                let addr = th["address"].as_str().unwrap_or("");
                let sh = th["share"].as_f64().unwrap_or(0.0) * 100.0;
                let usd_part = th["usd"].as_f64().map(|u| format!(r#"<span class="muted" style="font-size:var(--t-cap)"> · {}</span>"#, usd(u))).unwrap_or_default();
                let tag = th["label"]
                    .as_str()
                    .or_else(|| (th["contract"].as_bool() == Some(true)).then_some("Contract"))
                    .map(|l| format!(r#" <span class="scchip" style="padding:1px 6px;font-size:var(--t-cap2)">{}</span>"#, esc(l)))
                    .unwrap_or_default();
                let link = if !explorer.is_empty() && !addr.is_empty() {
                    format!(r#"<a class="scmono" href="{explorer}/address/{addr}" target="_blank" rel="noreferrer">{}</a>"#, esc(&short_addr(addr)))
                } else {
                    format!(r#"<span class="scmono">{}</span>"#, esc(&short_addr(addr)))
                };
                rows.push_str(&format!(
                    r#"<div class="scrow"><span class="muted" style="width:20px">#{}</span><span style="flex:1;min-width:0">{link}{tag}</span><span class="scmono"><b>{sh:.2}%</b>{usd_part}</span></div>"#,
                    i + 1
                ));
            }
            right = format!(r#"<section class="scpanel"><h2>Top 10 wallets</h2><div class="scsub">Largest holders by share of live supply (pools excluded)</div>{rows}</section>"#);
        }
        h.push_str(&format!(r#"<div class="scgrid2">{left}{right}</div>"#));
    }

    // ── Signals + Contract Check ──
    let mut sig_html = String::new();
    for sg in d["signals"].as_array().into_iter().flatten() {
        let t = tone_cls(sg["tone"].as_str().unwrap_or(""));
        sig_html.push_str(&format!(r#"<div class="scsig"><span class="scdot {t}"></span><span>{}</span></div>"#, esc(sg["text"].as_str().unwrap_or(""))));
    }
    let saf = &d["safety"];
    let mut sec_html = String::new();
    if saf["checked"].as_bool() == Some(true) {
        let src = saf["source"].as_str().unwrap_or("Security check");
        let hp = saf["honeypot"].as_bool().unwrap_or(false);
        let bt = saf["buyTaxPct"].as_f64().map(|x| format!("{x:.1}%")).unwrap_or_else(|| "n/a".into());
        let st = saf["sellTaxPct"].as_f64().map(|x| format!("{x:.1}%")).unwrap_or_else(|| "n/a".into());
        sec_html.push_str(&format!(
            r#"<div class="scsub">From {src}</div><div class="sckpis" style="grid-template-columns:repeat(2,minmax(0,1fr));margin:0 0 10px">
  <div class="sctile {hp_cls}"><div class="k">Can be sold</div><div class="v">{hp_v}</div></div>
  <div class="sctile"><div class="k">Buy / Sell tax</div><div class="v">{bt} / {st}</div></div>
</div>"#,
            hp_cls = if hp { "bad" } else { "ok" },
            hp_v = if hp { "No (Honeypot)" } else { "Yes" },
        ));
        if let Some(det) = saf["details"].as_object() {
            let yn = |k: &str| det.get(k).and_then(|v| v.as_bool()).map(|b| if b { "Yes" } else { "No" }).unwrap_or("n/a");
            let pct_s = |k: &str| det.get(k).and_then(|v| v.as_f64()).map(|x| format!("{:.1}%", x * 100.0)).unwrap_or_else(|| "n/a".into());
            for (lbl, val) in [
                ("Source code verified", yn("openSource").to_string()),
                ("Ownership renounced", yn("ownerRenounced").to_string()),
                ("Upgradeable proxy", yn("proxy").to_string()),
                ("Creator holds", pct_s("creatorPct")),
                ("Owner holds", pct_s("ownerPct")),
                ("LP locked / burned", pct_s("lpLockedPct")),
                ("Creator honeypot history", yn("sameCreatorHoneypot").to_string()),
            ] {
                sec_html.push_str(&format!(r#"<div class="scrow"><span class="muted">{lbl}</span><b class="scmono">{val}</b></div>"#));
            }
        } else if let Some(org) = saf["organicScore"].as_str() {
            sec_html.push_str(&format!(r#"<div class="scrow"><span class="muted">Jupiter organic score</span><b class="scmono">{}</b></div>"#, esc(org)));
        }
    } else {
        sec_html.push_str(r#"<div class="muted">Contract security check not available on this chain.</div>"#);
    }
    h.push_str(&format!(r#"<div class="scgrid2"><section class="scpanel"><h2>Signals</h2><div class="scsub">Worst first</div>{sig_html}</section><section class="scpanel"><h2>Contract check</h2>{sec_html}</section></div>"#));

    // ── 30D LP Backtest + Scan History ──
    let mut bottom_cards = String::new();
    if let Some(bt) = d["lp"]["backtest"].as_object() {
        let total = usd(bt.get("total").and_then(|v| v.as_f64()).unwrap_or(0.0));
        let hold = usd(bt.get("hold").and_then(|v| v.as_f64()).unwrap_or(0.0));
        let vs = bt.get("vsHold").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let fees = usd(bt.get("fees").and_then(|v| v.as_f64()).unwrap_or(0.0));
        let days = bt.get("days").and_then(|v| v.as_u64()).unwrap_or(0);
        let days_in = bt.get("daysIn").and_then(|v| v.as_u64()).unwrap_or(0);
        let vs_cls = if vs >= 0.0 { "ok" } else { "bad" };
        let vs_sign = if vs >= 0.0 { "+" } else { "−" };
        bottom_cards.push_str(&format!(
            r#"<section class="scpanel"><h2>LP backtest ({days}d replay)</h2><div class="scsub">$1,000 in suggested range ({lo_pct:.0}% to +{hi_pct:.0}%) vs holding</div><div style="display:flex;align-items:baseline;gap:10px;flex-wrap:wrap"><span class="scmono" style="font-size:var(--t-title2);font-weight:600">{total}</span><span class="scchip {vs_cls}">{vs_sign}{} vs hold ({hold})</span></div><div class="scrow" style="margin-top:8px"><span class="muted">Fees earned</span><b class="scmono" style="color:var(--green)">+{fees}</b></div><div class="scrow"><span class="muted">Days in range</span><b class="scmono">{days_in} of {days}</b></div></section>"#,
            usd(vs.abs())
        ));
    }
    if let Some(sh) = d["scanHistory"].as_array().filter(|a| !a.is_empty()) {
        let mut rows = String::new();
        for pt in sh.iter().rev().take(6) {
            let dt = pt["at"].as_i64().and_then(chrono::DateTime::from_timestamp_millis).map(|t| t.format("%d %b %H:%M UTC").to_string()).unwrap_or_default();
            let sc = pt["score"].as_f64().unwrap_or(0.0);
            let h_txt = pt["holders"].as_u64().map(|n| format!("{} holders", thousands(n))).unwrap_or_default();
            rows.push_str(&format!(
                r#"<div class="scrow"><span class="muted">{dt}</span><span class="muted">{h_txt}</span><b class="scmono">{} {sc:.0}</b></div>"#,
                crate::scan::letter_for(sc)
            ));
        }
        bottom_cards.push_str(&format!(r#"<section class="scpanel"><h2>Scan history</h2><div class="scsub">Recent snapshots of {}</div>{rows}</section>"#, esc(sym)));
    }
    if !bottom_cards.is_empty() {
        h.push_str(&format!(r#"<div class="scgrid2">{bottom_cards}</div>"#));
    }

    // ── DexScreener Pools Table from Scan ──
    if let Some(pools) = d["lp"]["pools"].as_array().filter(|a| !a.is_empty()) {
        let mut rows = String::new();
        for p in pools.iter().take(8) {
            let quote = p["quote"].as_str().unwrap_or("?");
            let dex = p["dex"].as_str().unwrap_or("");
            let ver = p["version"].as_str().unwrap_or("");
            let fee = p["feePct"].as_f64().map(|f| format!("{f:.2}%")).unwrap_or_else(|| "n/a".into());
            let liq = usd(p["liquidityUsd"].as_f64().unwrap_or(0.0));
            let vol = usd(p["volume24hUsd"].as_f64().unwrap_or(0.0));
            let apr = p["feeApr"].as_f64().map(|a| format!("{:.0}%", a * 100.0)).unwrap_or_else(|| "n/a".into());
            let url = p["url"].as_str().unwrap_or("#");
            rows.push_str(&format!(
                r#"<tr><td><b>{sym} / {quote}</b><div class="muted" style="font-size:var(--t-cap)">{dex} {ver}</div></td><td class="n">{fee}</td><td class="n">{liq}</td><td class="n">{vol}</td><td class="n up">{apr}</td><td class="acts"><a class="btn" href="{url}" target="_blank" rel="noreferrer">View</a></td></tr>"#,
                sym = esc(sym),
                quote = esc(quote),
                dex = esc(dex),
                ver = esc(ver),
                url = esc(url),
            ));
        }
        h.push_str(&format!(
            r#"<section class="panel" style="margin-top:14px"><div class="ph"><h2>DEX pools for {sym}</h2></div><div class="scroll"><table><thead><tr><th>Pool</th><th class="n">Fee</th><th class="n">Liquidity</th><th class="n">24h Vol</th><th class="n">Fee APR</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#,
            sym = esc(sym)
        ));
    }

    h.push_str(r#"<div class="muted" style="font-size:var(--t-cap);margin-top:10px">Live data from DexScreener, GeckoTerminal, Blockscout/Ethplorer, GoPlus &amp; Jupiter. Not financial advice.</div>"#);
    h
}

/// Results while the person types; Enter or the button still scans what was typed.
const LIVE_JS: &str = r#"(function(){var i=document.querySelector('.scform input[name=token]'),o=document.getElementById('schits');if(!i||!o||i._l)return;i._l=1;var t=0,c=null,first=o.innerHTML;
function get(q,left){fetch('/scan/find?q='+encodeURIComponent(q),{signal:c.signal}).then(function(r){var m=r.headers.get('x-more');return r.text().then(function(h){if(i.value.trim()!==q)return;o.innerHTML=h;if(m&&left)t=setTimeout(function(){get(q,left-1)},700)})}).catch(function(){})}
i.addEventListener('input',function(){clearTimeout(t);var q=i.value.trim();if(c)c.abort();if(!q){o.innerHTML=first;return}t=setTimeout(function(){c=new AbortController();get(q,2)},100)});
if(!i.value&&matchMedia('(hover:hover)').matches)i.focus()})();"#;
static FILL_LIVE_JS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{}{LIVE_JS}", super::swap_page::FILL_JS));

/// One token to tap.
fn hit(chain: &str, address: &str, symbol: &str, sub: &str, logo: &str, right: &str) -> String {
    let img = if logo.is_empty() { String::new() } else { format!(r#"<img src="{}" alt="" loading="lazy" referrerpolicy="no-referrer" onerror="this.remove()">"#, esc(logo)) };
    let label = CHAINS.iter().find(|c| c.0 == chain).map_or(chain, |c| c.1);
    format!(
        r#"<a href="/scan?chain={}&amp;token={}"><i class="lg" style="font-style:normal">{}{img}</i><div><b>{}</b><span>{}</span></div><div class="r"><b>{}</b><span>{}</span></div></a>"#,
        esc(&urlenc(chain)), esc(&urlenc(address)), esc(&symbol.chars().take(1).collect::<String>()), esc(symbol), esc(sub), esc(right), esc(label)
    )
}

/// `/scan/find?q=`: tokens matching what is typed so far, as rows.
pub async fn find(State(app): State<App>, Query(qm): Q) -> Response {
    let typed = q(&qm, "q").trim().to_string();
    if typed.is_empty() || typed.len() > 80 {
        return super::swap_page::fragment(String::new());
    }
    let r = api_uncounted(&app, "find_token", args(&[("query", json!(typed)), ("quick", json!(true))])).await;
    let more = r.as_ref().is_ok_and(|v| v["more"] == true);
    let rows: String = r.ok().and_then(|v| v["tokens"].as_array().cloned()).unwrap_or_default().iter().map(|t| hit(s(t, "chain"), s(t, "address"), s(t, "symbol"), s(t, "name"), s(t, "logo"), &t["priceUsd"].as_f64().map(fmt_price).unwrap_or_default())).collect();
    let mut out = super::swap_page::fragment(if rows.is_empty() && more {
        r#"<div class="pad muted">Searching...</div>"#.into()
    } else if rows.is_empty() { r#"<div class="pad muted">No token starts with that. Paste its address and press Scan token.</div>"#.into() } else { rows });
    if more {
        out.headers_mut().insert("x-more", axum::http::HeaderValue::from_static("1"));
    }
    out
}

/// The tokens traded most today, from the pool snapshot: something to open before anything is typed. Only pools with real
/// money in them count: volume many times the pool's size is a token trading with itself.
async fn popular(app: &App) -> String {
    let Some(sn) = crate::snapshot_now(app).await else { return String::new() };
    let mut by: HashMap<(String, String), (String, f64)> = HashMap::new();
    for p in sn.pools.iter().filter(|p| p.stablecoin != Some(true)) {
        let vol = p.volume_24h_usd.unwrap_or(0.0);
        let real = vol > 0.0 && p.tvl_usd.is_some_and(|t| t >= 500_000.0 && vol <= t * 10.0);
        let Some((chain, _)) = CHAINS.iter().find(|(v, l)| p.chain.eq_ignore_ascii_case(v) || p.chain.eq_ignore_ascii_case(l) || (*v == "bnb" && p.chain == "BSC") || (*v == "robinhood" && p.chain == "Robinhood Chain")) else { continue };
        for (a, sym) in p.underlying_tokens.as_deref().unwrap_or(&[]).iter().zip(p.pair.split(['-', '/'])) {
            let sym = sym.trim();
            let u = sym.to_uppercase();
            if real && !u.contains("USD") && !u.contains("ETH") && !u.contains("BTC") && !u.contains("EUR") && !["SOL", "WSOL", "BNB", "WBNB", "DAI", "FRAX", "GHO", "POL", "WPOL"].contains(&u.as_str()) {
                by.entry((chain.to_string(), a.clone())).or_insert_with(|| (sym.to_string(), 0.0)).1 += vol;
            }
        }
    }
    let mut all: Vec<_> = by.into_iter().collect();
    all.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
    let mut seen: Vec<String> = Vec::new();
    let mut rows = String::new();
    for ((chain, a), (sym, vol)) in all {
        if seen.len() == 10 {
            break;
        }
        if !seen.contains(&sym) {
            let logo = crate::lite::token_chain_id(&chain).map(|id| crate::logos::token_logo_path(id, &a)).unwrap_or_default();
            rows.push_str(&hit(&chain, &a, &sym, "Traded most today", &logo, &usd(vol)));
            seen.push(sym);
        }
    }
    rows
}

/// `/scan`: instant snapshot pools & actions; full live scan fills in via `/scan/data`.
pub async fn scan(State(app): State<App>, Query(qm): Q) -> Response {
    let mut chain = chain_of(&qm);
    let token = q(&qm, "token");
    let refresh = q(&qm, "refresh") == "1";
    let mut pg = Page::new("Token Analytics & Safety Scanner", "scan", None);
    pg.tools.extend(["token_scan", "quick_token_check", "token_safety", "token_holders", "find_token"]);
    pg.extra_js = Some(if token.is_empty() { LIVE_JS } else { FILL_LIVE_JS.as_str() });

    let mut matched_sym = String::new();
    let mut matched_chain = String::new();
    let mut top_pools: Vec<(String, String, String, String, f64, f64, bool)> = Vec::new();
    if !token.is_empty() {
        let tl = token.to_lowercase();
        if let Some(sn) = crate::snapshot_now(&app).await {
            let mut hits: Vec<&crate::pools::Pool> = sn
                .pools
                .iter()
                .filter(|p| {
                    p.underlying_tokens
                        .as_deref()
                        .unwrap_or(&[])
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(&tl))
                        || p.id.eq_ignore_ascii_case(&tl)
                })
                .collect();
            hits.sort_by(|a, b| b.tvl_usd.unwrap_or(0.0).partial_cmp(&a.tvl_usd.unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
            if let Some(first) = hits.first() {
                matched_chain = first.chain.clone();
                if !qm.contains_key("chain") {
                    let cl = first.chain.to_lowercase();
                    if let Some((v, _)) = CHAINS.iter().find(|(v, l)| *v == cl || l.to_lowercase() == cl) {
                        chain = *v;
                    }
                }
                if let Some(idx) = first.underlying_tokens.as_deref().unwrap_or(&[]).iter().position(|a| a.eq_ignore_ascii_case(&tl)) {
                    if let Some(sym) = first.pair.split(['-', '/']).nth(idx) {
                        matched_sym = sym.trim().to_string();
                    }
                }
            }
            for p in hits.into_iter().take(6) {
                let dex = shown_dex(&format!("{} {}", p.dex.as_deref().unwrap_or(&p.project), p.version.as_deref().unwrap_or("")).trim());
                let href = format!("/pools/{}/{}", urlenc(&p.chain.to_lowercase()), urlenc(&p.id));
                top_pools.push((p.pair.clone(), p.chain.clone(), dex, href, p.apy.unwrap_or(0.0), p.tvl_usd.unwrap_or(0.0), crate::pools::addable(p)));
            }
        }
    }

    let short_tok = short_addr(token);
    let title_s: String;
    let desc_s: String;
    let canon_s: String;
    if !token.is_empty() {
        let best_apr = top_pools.iter().map(|p| p.4).fold(0.0_f64, f64::max);
        let best_tvl = top_pools.first().map(|p| usd(p.5)).unwrap_or_default();
        if !matched_sym.is_empty() {
            title_s = format!("{matched_sym} ({short_tok}) Token Scan, Holders, Flow & Pools on {matched_chain}");
            desc_s = format!(
                "Live {matched_sym} ({token}) token grade, 60d chart, hourly DEX netflow, holder cohorts, concentration, contract safety, and top pools on {matched_chain} (up to {}% APR, {best_tvl} TVL).",
                pct_plain(best_apr)
            );
            canon_s = format!("/scan?token={}&chain={}", urlenc(&token.to_lowercase()), urlenc(chain));
            pg.canonical = Some(&canon_s);
        } else {
            title_s = format!("{short_tok} Token Scan, Safety & On-Chain Analytics");
            desc_s = format!("Live token grade, contract safety, holder cohorts, supply concentration, hourly DEX netflow, and LP backtest for {token} on BTB.");
            pg.canonical = Some("/scan");
            pg.noindex = true;
        }
        pg.title = &title_s;
        pg.desc = Some(&desc_s);
    } else {
        desc_s = "Scan any EVM or Solana token: A-F grade, 5 pillars vs fleet, 60d price & LP range chart, hourly DEX netflow, holder cohorts, supply concentration, top wallets, and contract security.".to_string();
        pg.desc = Some(&desc_s);
    }

    let opts: Vec<(String, String)> = CHAINS.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
    let net = ui::Pick { name: "chain", title: "Network", cur: chain, none: "", opts: &opts, logos: &[] }.setting();
    let mut quick_actions = String::new();
    let mut pools_html = String::new();
    if !token.is_empty() {
        let label = if !matched_sym.is_empty() { matched_sym.clone() } else { short_tok.clone() };
        let ask_q = format!("Analyze token {token} on {chain}: grade, holders, flow, safety, and best pools");
        let wallet_btn = if is_wallet(token) {
            format!(r#"<a class="btn" href="/portfolio/{}">Open as wallet</a>"#, urlenc(token))
        } else {
            String::new()
        };
        quick_actions = format!(
            r#"<div class="ais left" style="margin:0 0 12px"><a class="btn go" href="/swap?chain={chain}&amp;to={}">Swap {}</a><a class="btn" href="/pools?q={}">All pools</a><a class="btn" href="/ask?q={}">Ask BTB</a>{wallet_btn}</div>"#,
            urlenc(token), esc(&label), urlenc(token), urlenc(&ask_q)
        );
        if !top_pools.is_empty() {
            let rows: String = top_pools
                .iter()
                .map(|(pair, ch, dex, href, apr, tvl, can_add)| {
                    let act = if *can_add { format!(r#"<a class="btn go" href="{href}/add">Add LP</a>"#) } else { format!(r#"<a class="btn" href="{href}">View</a>"#) };
                    format!(
                        r#"<tr><td><a href="{href}"><b>{}</b></a><div class="muted" style="font-size:var(--t-foot)">{} · {}</div></td><td class="n up">{}%</td><td class="n">{}</td><td class="acts">{act}</td></tr>"#,
                        esc(pair), esc(ch), esc(dex), pct_plain(*apr), usd(*tvl)
                    )
                })
                .collect();
            pools_html = format!(
                r#"<section class="panel" style="margin-top:16px"><div class="ph"><h2>BTB tracked pools for {}</h2><a class="btn" href="/pools?q={}">See all</a></div><div class="scroll"><table><thead><tr><th>Pool</th><th class="n">APR</th><th class="n">TVL</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#,
                esc(&label), urlenc(token)
            );
        }
    }

    let heading = if !matched_sym.is_empty() {
        format!("{matched_sym} ({short_tok}) on {matched_chain}")
    } else if !token.is_empty() {
        format!("Scan {short_tok}")
    } else {
        "Token analytics & safety scanner".to_string()
    };
    let data_url = format!("/scan/data?chain={chain}&token={}{}", urlenc(token), if refresh { "&refresh=1" } else { "" });
    let result = if token.is_empty() { String::new() } else { super::swap_page::pending(&data_url) };
    app.tokens.warm(&app.http);
    let first = if token.is_empty() { popular(&app).await } else { String::new() };
    let back = if token.is_empty() { "" } else { r#"<a class="muted" href="/scan">&larr; Token check</a>"# };
    let body = format!(
        r#"{STYLE}{back}<h1 style="margin:4px 0 12px;font-size:var(--t-title2)">{}</h1><form class="tb scform" method="get" action="/scan"><div class="tb-l">{}{net}</div><div class="tb-r"><button class="tbp go" type="submit">Scan token</button></div></form><div class="schits" id="schits">{first}</div>{quick_actions}{result}{pools_html}"#,
        esc(&heading), ui::search("token", "", token, "Token name, symbol or address")
    );
    ok(pg.render(&body), "public, max-age=30")
}

/// `/scan/data`: full live scan rendered as an HTML fragment.
pub async fn data(State(app): State<App>, Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let token = q(&qm, "token").trim().to_string();
    let refresh = q(&qm, "refresh") == "1";
    if token.is_empty() || token.len() > 80 {
        return super::swap_page::fragment(note("Type a token name, symbol or address.", true));
    }
    let refresh_href = format!("/scan?chain={chain}&token={}&refresh=1", urlenc(&token));
    match api(&app, "token_scan", args(&[("chain", json!(chain)), ("token", json!(token)), ("refresh", json!(refresh))])).await {
        Ok(v) => super::swap_page::fragment(render_scan(&v, &refresh_href)),
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_full_scan_dashboard() {
        let sample: Value = serde_json::from_str(r#"{
            "chain": "Base", "chainSlug": "base", "explorer": "https://base.blockscout.com",
            "token": "0xed664536023d8e4b1640c394777d34abaff1df8f", "symbol": "POD", "name": "Dolphin",
            "priceUsd": 0.2835, "marketCapUsd": 84200000.0, "fdvUsd": 141700000.0,
            "change": { "h24": -4.2 }, "liquidityUsd": 2500000.0, "poolCount": 4, "volume24hUsd": 1200000.0,
            "txns24h": { "buys": 61, "sells": 34 }, "holders": 1453, "holderSource": "Blockscout",
            "top10Share": 0.444,
            "concentration": { "top10": 0.444, "r11to50": 0.339, "r51to100": 0.107, "pools": 0.0, "rest": 0.11 },
            "cohorts": {
                "sampledTop": 200, "exact": false,
                "tiers": { "gte5": 200, "gte100": 180, "gte1k": 150, "gte10k": 87, "gte100k": 25 },
                "cohorts": [
                    { "name": "Whale", "range": "$100k+", "wallets": 25, "usd": 50000000.0 },
                    { "name": "Dolphin", "range": "$10k to $100k", "wallets": 87, "usd": 12000000.0 },
                    { "name": "Lobster", "range": "$1k to $10k", "wallets": 63, "usd": 2000000.0 },
                    { "name": "Shrimp", "range": "$5 to $1k", "wallets": 25, "usd": 10000.0 }
                ]
            },
            "topHolders": [{ "address": "0x1111111111111111111111111111111111111111", "share": 0.12, "usd": 10104000.0, "label": null, "contract": false }],
            "safety": { "checked": true, "source": "GoPlus", "honeypot": false, "buyTaxPct": 0.0, "sellTaxPct": 0.0, "flags": [], "details": { "openSource": true, "ownerRenounced": true, "proxy": false } },
            "grade": { "score": 68.0, "letter": "C", "capped": null },
            "pillars": [{ "key": "safety", "label": "Safety", "score": 100.0, "weight": 0.25, "note": "No risky contract powers found." }],
            "signals": [{ "tone": "warn", "text": "Top 10 wallets hold 44% of supply" }],
            "headline": { "tone": "warn", "text": "Top 10 wallets hold 44% of supply" },
            "ranks": { "fleetN": 287, "grade": 34.0, "marketCap": 90.0, "liquidity": 75.0, "volume24h": 80.0, "holders": 58.0, "top10Share": 70.0, "pillars": { "safety": { "median": 82.0 } } },
            "flow": { "trades": 95, "buys": 61, "sells": 34, "wallets": 48, "organicTraderPct": 50.5, "buyUsd": 9800.0, "sellUsd": 2800.0, "netUsd": 7000.0, "hours": [{ "at": 1766016000, "buyUsd": 9800.0, "sellUsd": 2800.0, "netUsd": 7000.0, "runningUsd": 7000.0 }], "big": [{ "at": 1766016000, "usd": 4200.0, "buy": true, "wallet": "0x2222222222222222222222222222222222222222" }] },
            "history": [[1765000000, 0.25], [1765086400, 0.27], [1765172800, 0.2835]],
            "volumeHistory": [[1765000000, 500000.0], [1765086400, 800000.0], [1765172800, 1200000.0]],
            "lp": { "stance": "careful", "lowerPct": -20.0, "upperPct": 20.0, "pools": [{ "quote": "WETH", "dex": "uniswap", "version": "v3", "feePct": 0.3, "liquidityUsd": 1500000.0, "volume24hUsd": 900000.0, "feeApr": 0.65, "url": "https://dexscreener.com/base/0x1" }], "backtest": { "days": 30, "daysIn": 24, "fees": 142.0, "total": 1120.0, "hold": 1050.0, "vsHold": 70.0 } },
            "scanHistory": [{ "at": 1766016000000, "score": 68.0, "holders": 1453 }],
            "meta": { "createdAt": 1760000000000, "websites": ["https://example.com"], "socials": [{ "type": "twitter", "url": "https://x.com/example" }] }
        }"#).unwrap();
        let h = render_scan(&sample, "/scan?chain=base&token=POD&refresh=1");
        for want in [
            "POD", "Dolphin", "BTB Grade", "68", "Against 287 scanned tokens", "34th",
            "DEX netflow by UTC hour", "Supply concentration", "44.4%", "Holder cohorts",
            "Whale ($100k+)", "Biggest recent trades", "Top 10 wallets", "Contract check",
            "LP backtest (30d replay)", "Scan history", "DEX pools for POD",
        ] {
            assert!(h.contains(want), "missing {want}");
        }
        assert_eq!(chain_of(&[("chain".to_string(), "bsc".to_string())].into_iter().collect()), "bnb");
    }
}
