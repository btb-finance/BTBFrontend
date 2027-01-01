//! The token check (`/scan`): one question, "Is this token safe to buy?".
//! The page starts with the answer and the warnings, worst first, then the main numbers once, the price with the
//! suggested range, the pools with the token, and one "Show more" for the rest. Everything comes from `token_scan`
//! (`answer`, `points`, `read`) and `top_pools`; a number nobody could read is said to be not known, never zero.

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
.scform{margin:8px 0 16px}.scform .tb-q{flex-basis:420px}
#schits h2{margin:20px 0 10px;font-size:var(--t-head)}
.schits a{display:grid;grid-template-columns:36px minmax(0,1fr) auto;gap:12px;align-items:center;min-height:60px;padding:8px 0;border-bottom:1px solid var(--line);color:var(--text)}.schits a:last-child{border:0}@media (hover:hover){.schits a:hover b{color:var(--blue)}}
.sclg{position:relative;flex:none;width:36px;height:36px;border-radius:50%;background:var(--card2);display:grid;place-items:center;font-style:normal;font-size:var(--t-foot);color:var(--mute);overflow:hidden}.sclg img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:var(--card2)}
.schits b{display:block;font-weight:600;font-size:var(--t-sub);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.schits span{display:block;color:var(--mute);font-size:var(--t-foot);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.schits .r{text-align:right}.schits .r b{font-weight:400;font-variant-numeric:tabular-nums}
main section.scp{padding:20px 24px;margin:12px 0}.scp h2,.scp h3{margin:0 0 12px;font-size:var(--t-head)}
.scwho{display:flex;align-items:center;gap:12px;min-width:0}.scwho h2{margin:0;font-size:var(--t-title3)}.scwho h2 span{font-weight:400;color:var(--mute);font-size:var(--t-sub);letter-spacing:0}
.scmeta{display:flex;align-items:baseline;flex-wrap:wrap;gap:2px 14px;margin-top:2px;color:var(--mute);font-size:var(--t-foot)}.scmeta a{color:var(--soft)}.scmeta button{line-height:inherit;font-weight:400;height:auto;min-height:0;padding:0;border:0;background:none;color:var(--soft);font-size:inherit}
.scans{display:flex;align-items:center;gap:18px;margin:14px 0 12px}.scans p{margin:0;font-size:var(--t-large);font-weight:600;letter-spacing:var(--tight);line-height:1.1;text-wrap:balance}.scans small{display:block;margin-top:8px;font-size:var(--t-sub);font-weight:400;letter-spacing:0;line-height:1.4;color:var(--soft)}
.scgr{flex:none;width:64px;height:64px;border-radius:var(--r);display:grid;place-items:center;font-size:var(--t-title);font-weight:600;background:var(--card2);color:var(--mute)}
.scgr.good{background:color-mix(in srgb,var(--green) 14%,var(--card));color:var(--green)}.scgr.careful{background:color-mix(in srgb,var(--amber) 14%,var(--card));color:var(--amber)}.scgr.bad{background:color-mix(in srgb,var(--red) 14%,var(--card));color:var(--red)}
.scpts{list-style:none;margin:0;padding:0;display:grid;grid-template-columns:repeat(auto-fit,minmax(min(290px,100%),1fr));gap:10px 28px}.scpts li{display:flex;align-items:baseline;gap:10px;font-size:var(--t-body);color:var(--soft)}.scpts li::before{content:"";flex:none;width:8px;height:8px;border-radius:50%;background:var(--green);transform:translateY(-1px)}
.scpts :not(.good)+.good{grid-column-start:1}.scpts .care{color:var(--text)}.scpts .care::before{background:var(--amber)}.scpts .serious{color:var(--text);font-weight:600}.scpts .serious::before{background:var(--red)}.scpts em{font-style:normal;font-weight:400;font-size:var(--t-foot);color:var(--mute)}
.scact{display:flex;gap:8px;margin-top:22px}
.scnum{display:grid;grid-template-columns:repeat(6,minmax(0,1fr));gap:18px 20px;margin:0}.scnum dt{color:var(--mute);font-size:var(--t-foot)}.scnum dd{margin:4px 0 0;font-size:var(--t-title3);font-weight:600;font-variant-numeric:tabular-nums;overflow-wrap:anywhere}.scnum small{display:block;margin-top:2px;font-size:var(--t-foot);font-weight:400;color:var(--mute)}.scnum .no{font-size:var(--t-sub);font-weight:400;color:var(--mute)}
@media (max-width:1240px){.scnum{grid-template-columns:repeat(3,minmax(0,1fr))}}@media (max-width:640px){.scnum{grid-template-columns:repeat(2,minmax(0,1fr))}main section.scp{padding:20px 18px}.scgr{width:56px;height:56px;border-radius:var(--r)}.scans{gap:14px;margin:22px 0 18px}.scans p{font-size:var(--t-title)}.scact .btn{flex:1;height:44px}}
.sch{position:relative;height:200px;margin-right:92px}.sch svg{position:absolute;inset:0;width:100%;height:100%;overflow:visible}.sch path{vector-effect:non-scaling-stroke}.sch span{position:absolute;left:100%;padding-left:8px;transform:translateY(-50%);font-size:var(--t-cap);color:var(--mute);font-variant-numeric:tabular-nums;white-space:nowrap}.sch .rg{color:var(--blue)}
.scx{display:flex;justify-content:space-between;margin:8px 92px 0 0;font-size:var(--t-cap);color:var(--mute)}.scrg{margin:14px 0 0;color:var(--soft);font-size:var(--t-sub)}main p.scrg.alone{margin:18px 0 0}
.scmore{margin:16px 0}.scmore>summary{list-style:none;display:flex;justify-content:center;width:100%;height:var(--ctl)}.scmore>summary::-webkit-details-marker{display:none}.scmore[open]>summary{font-size:0}.scmore[open]>summary::after{content:"Show less";font-size:var(--t-sub)}
.scg{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin-top:12px}main .scg section.scp{margin-top:0;margin-bottom:0}.scg>:last-child:nth-child(odd){grid-column:1/-1}@media (max-width:900px){.scg{grid-template-columns:minmax(0,1fr)}}
.scr{display:flex;align-items:center;gap:12px;min-height:36px;font-size:var(--t-sub)}.scr>:first-child{flex:1;min-width:0}.scr b{font-variant-numeric:tabular-nums}.scr .muted{font-size:var(--t-foot)}.scr i{display:inline-block;width:10px;height:10px;border-radius:3px;margin-right:8px}
.scst{display:flex;height:12px;border-radius:var(--r-xs);overflow:hidden;gap:2px;margin:4px 0 10px}
.scft{margin:14px 0 0;color:var(--mute);font-size:var(--t-foot)}
</style>"#;

/// The network asked for, or empty: then `token_scan` finds where the token lives.
fn chain_of(qm: &HashMap<String, String>) -> &'static str {
    let raw = q(qm, "chain").to_lowercase();
    if raw == "bsc" {
        return "bnb";
    }
    CHAINS.iter().map(|c| c.0).find(|c| *c == raw).unwrap_or("")
}

fn short_addr(a: &str) -> String {
    if a.len() > 14 && a.is_ascii() {
        format!("{}…{}", &a[..6], &a[a.len() - 4..])
    } else {
        a.to_string()
    }
}

/// Four digits that count, however small the price.
pub(super) fn fmt_price(p: f64) -> String {
    if p >= 1000.0 {
        usd(p)
    } else if p >= 1.0 {
        format!("${p:.2}")
    } else if p > 0.0 {
        let digits = (3 - p.log10().floor() as i32).clamp(4, 14) as usize;
        let t = format!("{p:.digits$}");
        format!("${}", t.trim_end_matches('0').trim_end_matches('.'))
    } else {
        "$0".into()
    }
}

fn age_label(created_ms: i64) -> String {
    let days = (chrono::Utc::now().timestamp_millis() - created_ms).max(0) / 86_400_000;
    match days {
        0 => "Started trading today".into(),
        1..=59 => format!("{} old", ui::count(days as usize, "day")),
        60..=729 => format!("{} months old", days / 30),
        _ => format!("{} years old", days / 365),
    }
}

/// The token's own picture, over its first letter.
fn logo_of(chain: &str, address: &str) -> String {
    if chain == "solana" {
        return format!("/logo/token/solana/{address}");
    }
    crate::lite::token_chain_id(chain).map(|id| crate::logos::token_logo_path(id, address)).unwrap_or_default()
}
fn round(symbol: &str, logo: &str) -> String {
    let img = if logo.is_empty() { String::new() } else { format!(r#"<img src="{}" alt="" loading="lazy" referrerpolicy="no-referrer" onerror="this.remove()">"#, esc(logo)) };
    format!(r#"<i class="sclg">{}{img}</i>"#, esc(&symbol.trim_start_matches('$').chars().take(1).collect::<String>().to_uppercase()))
}

/// The price line, with the suggested range behind it when the range is wide enough to be seen at this scale.
fn price_chart(history: &[Value], price: Option<f64>, lo_pct: f64, hi_pct: f64, show_range: bool) -> String {
    let pts: Vec<(i64, f64)> = history.iter().filter_map(|p| Some((p.get(0)?.as_i64()?, p.get(1)?.as_f64()?))).collect();
    let Some(price) = price.filter(|p| *p > 0.0 && pts.len() >= 7) else { return String::new() };
    let (low, high) = pts.iter().fold((price, price), |a, p| (a.0.min(p.1), a.1.max(p.1)));
    let (b_lo, b_hi) = ((price * (1.0 + lo_pct / 100.0)).max(0.0), price * (1.0 + hi_pct / 100.0));
    let (full_lo, full_hi) = (low.min(b_lo), high.max(b_hi));
    let band = show_range && b_hi - b_lo >= (full_hi - full_lo) * 0.18;
    let (lo, hi) = if band { (full_lo, full_hi) } else { (low, high) };
    let span = (hi - lo).max(price * 1e-6);
    let y = |v: f64| 4.0 + (1.0 - (v - lo) / span) * 92.0;
    let step = 100.0 / (pts.len() - 1) as f64;
    let line: String = pts.iter().enumerate().map(|(i, p)| format!("{}{:.2} {:.2}", if i == 0 { "M" } else { "L" }, i as f64 * step, y(p.1))).collect();
    let mark = |v: f64, cls: &str| format!(r#"<span class="{cls}" style="top:{:.1}%">{}</span>"#, y(v), esc(&fmt_price(v)));
    let (area, marks) = if band {
        (format!(r#"<rect x="0" y="{:.2}" width="100" height="{:.2}" fill="var(--blue)" fill-opacity=".13"/>"#, y(b_hi), y(b_lo) - y(b_hi)), mark(b_hi, "rg") + &mark(b_lo, "rg"))
    } else {
        (String::new(), mark(high, "") + &mark(low, ""))
    };
    let day = |t: i64| chrono::DateTime::from_timestamp(t, 0).map(|d| d.format("%-d %b").to_string()).unwrap_or_default();
    format!(
        r#"<div class="sch" role="img" aria-label="Price over {n} days, from {} to {}"><svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">{area}<path d="{line}" fill="none" stroke="var(--text)" stroke-width="2" stroke-linejoin="round"/></svg>{marks}</div><div class="scx"><span>{}</span><span>{}</span></div>"#,
        fmt_price(pts[0].1), fmt_price(pts[pts.len() - 1].1), day(pts[0].0), day(pts[pts.len() - 1].0), n = pts.len()
    )
}

/// A wallet's short address, leading to the explorer.
fn who(d: &Value, addr: &str) -> String {
    let base = s(d, "explorer");
    if base.is_empty() || addr.is_empty() {
        return esc(&short_addr(addr));
    }
    let kind = if s(d, "chainSlug") == "solana" { "account" } else { "address" };
    format!(r#"<a href="{}/{kind}/{}" target="_blank" rel="noreferrer noopener">{}</a>"#, esc(base), esc(addr), esc(&short_addr(addr)))
}

/// Everything most people do not need, for the one "Show more". A part without real data is left out.
fn more(d: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut panel = |title: &str, body: String| if !body.is_empty() { parts.push(format!(r#"<section class="panel scp"><h2>{}</h2>{body}</section>"#, esc(title))) };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let row = |left: &str, mid: &str, right: &str| format!(r#"<div class="scr"><span>{left}</span><span class="muted">{mid}</span><b>{right}</b></div>"#);

    let marks: String = list(&d["pillars"]).iter().filter(|p| p["vsOthers"].is_string()).map(|p| {
        let name = match s(p, "key") { "safety" => "Contract", "depth" => "Liquidity", "concentration" => "Spread over wallets", "holders" => "Number of holders", "flow" => "Trading today", _ => s(p, "label") };
        let (word, color) = match s(p, "vsOthers") { "better" => ("Better", "green"), "worse" => ("Worse", "red"), _ => ("Average", "mute") };
        row(&esc(name), "", &format!(r#"<span style="color:var(--{color})">{word}</span>"#))
    }).collect();
    // Fewer than 100 tokens are no measure.
    if let Some(n) = d["ranks"]["fleetN"].as_u64().filter(|n| *n >= 100) {
        panel(&format!("Against {n} other tokens"), marks);
    }

    if let Some(c) = d["concentration"].as_object() {
        let split: Vec<(&str, f64, &str)> = [("r11to50", "Next 40 wallets", "var(--blue)"), ("r51to100", "Next 50 wallets", "color-mix(in srgb,var(--blue) 55%,var(--card))"), ("pools", "Pools and locks", "var(--green)"), ("rest", "Everyone else", "var(--line2)")]
            .iter().filter_map(|(k, l, col)| c.get(*k).and_then(|v| v.as_f64()).map(|v| (*l, v, *col))).collect();
        let top = c.get("top10").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let bar: String = std::iter::once(("Top 10 wallets", top, "var(--text)")).chain(split.iter().copied()).filter(|x| x.1 > 0.002).map(|(l, v, col)| format!(r#"<div title="{l}: {:.1}%" style="flex:{v:.4};background:{col}"></div>"#, v * 100.0)).collect();
        let key = |l: &str, v: String, col: &str| row(&format!(r#"<i style="background:{col}"></i>{l}"#), "", &v);
        panel("Who has the supply", format!(r#"<div class="scst">{bar}</div>{}{}"#, key("Top 10 wallets", format!("{:.1}%", top * 100.0), "var(--text)"), split.iter().map(|(l, v, col)| key(l, format!("{:.1}%", v * 100.0), col)).collect::<String>()));
    }

    let mut wallets: String = list(&d["topHolders"]).iter().take(10).map(|h| {
        let tag = h["label"].as_str().or_else(|| (h["contract"] == true).then_some("Contract")).map(|l| format!(r#" <span class="muted">{}</span>"#, esc(l))).unwrap_or_default();
        row(&format!("{}{tag}", who(d, s(h, "address"))), &h["usd"].as_f64().map(usd).unwrap_or_default(), &h["share"].as_f64().map(|x| format!("{:.2}%", x * 100.0)).unwrap_or_else(|| "not known".into()))
    }).collect();
    if !wallets.is_empty() {
        let (into, out) = (d["whaleFlow"]["inflowUsd"].as_f64().unwrap_or(0.0), d["whaleFlow"]["outflowUsd"].as_f64().unwrap_or(0.0));
        if into + out > 0.0 {
            wallets.push_str(&format!(r#"<p class="scft">Big wallets lately took in {} and sent out {}.</p>"#, usd(into), usd(out)));
        }
        if let (Some(a), Some(l)) = (d["retention"]["arrived"].as_u64(), d["retention"]["left"].as_u64()) {
            wallets.push_str(&format!(r#"<p class="scft">Of the 200 biggest, {a} are new and {l} left since {}.</p>"#, esc(s(&d["retention"], "sinceDay"))));
        }
    }
    panel("Biggest wallets", wallets);

    panel("Biggest trades lately", list(&d["flow"]["big"]).iter().take(8).map(|t| {
        let (word, color) = if t["buy"] == true { ("Bought", "green") } else { ("Sold", "red") };
        row(&who(d, s(t, "wallet")), &format!(r#"<span style="color:var(--{color})">{word}</span>"#), &t["usd"].as_f64().map(usd).unwrap_or_else(|| "not known".into()))
    }).collect());

    // One size for all says nothing.
    let groups: Vec<Value> = list(&d["cohorts"]["cohorts"]).into_iter().filter(|c| c["wallets"].as_u64().unwrap_or(0) > 0).collect();
    let sizes: String = groups.iter().filter(|_| groups.len() > 1).map(|c| {
        row(&esc(&s(c, "range").replace('–', " to ").replace("k+", "k or more").replace('k', ",000")), &c["usd"].as_f64().map(usd).unwrap_or_default(), &ui::count(c["wallets"].as_u64().unwrap_or(0) as usize, "wallet"))
    }).collect();
    let sampled = d["cohorts"]["sampledTop"].as_u64().unwrap_or(0);
    panel(&if d["cohorts"]["exact"] == true || sampled == 0 { "How much each wallet holds".to_string() } else { format!("How much the {sampled} biggest hold") }, sizes);

    let mut past = list(&d["scanHistory"]);
    let now = d["scannedAt"].as_i64().unwrap_or(i64::MAX);
    past.retain(|p| p["at"].as_i64().is_some_and(|t| t < now));
    panel("Earlier checks", past.iter().rev().filter(|_| past.len() > 1).take(6).map(|p| {
        let when = p["at"].as_i64().and_then(chrono::DateTime::from_timestamp_millis).map(|t| t.format("%-d %b, %H:%M UTC").to_string()).unwrap_or_default();
        row(&when, &p["holders"].as_u64().map(|n| format!("{} holders", thousands(n))).unwrap_or_default(), &p["score"].as_f64().map(|x| format!("Grade {}", crate::scan::letter_for(x))).unwrap_or_default())
    }).collect());
    if parts.is_empty() {
        return String::new();
    }
    format!(r#"<details class="scmore"><summary class="btn">Show more</summary><div class="scg">{}</div></details>"#, parts.concat())
}

/// The questions people paste an address with, answered in full sentences from the check. Shown on the page and given to
/// search engines in the same words; a number nobody could read is left out.
fn questions(d: &Value) -> Vec<(String, String)> {
    let (sym, token, net) = (s(d, "symbol"), s(d, "token"), s(d, "chain"));
    let name = Some(s(d, "name")).filter(|n| !n.is_empty()).unwrap_or(sym);
    let full = if name.eq_ignore_ascii_case(sym) { sym.to_string() } else { format!("{name} ({sym})") };
    let at = d["scannedAt"].as_i64().and_then(chrono::DateTime::from_timestamp_millis).map(|t| t.format(" on %B %-d, %Y at %H:%M UTC").to_string()).unwrap_or_default();
    let mut out = vec![];
    let id = d["chainId"].as_i64().filter(|i| *i > 0).map(|i| format!(" (chain ID {i})")).unwrap_or_default();
    let born = d["meta"]["createdAt"].as_i64().and_then(chrono::DateTime::from_timestamp_millis).map(|t| format!(" Its first pool opened on {}.", t.format("%B %-d, %Y"))).unwrap_or_default();
    out.push((format!("What is {token}?"), format!("It is the contract address of {full}, a token on {net}{id}.{born}")));
    let pools_read = d["read"]["pools"] != false;
    if let Some(p) = d["priceUsd"].as_f64().filter(|p| *p > 0.0) {
        let mut a = format!("{sym} was {}{at}", fmt_price(p));
        if let Some(c) = d["change"]["h24"].as_f64() {
            a.push_str(&if c.abs() < 0.05 { ", the same as a day before".to_string() } else { format!(", {} {:.1}% in 24 hours", if c > 0.0 { "up" } else { "down" }, c.abs()) });
        }
        a.push('.');
        if let Some(m) = d["marketCapUsd"].as_f64().filter(|m| *m > 0.0 && d["marketCapReliable"] != false) {
            a.push_str(&format!(" Its market cap is {}.", usd(m)));
        }
        if let Some(v) = d["volume24hUsd"].as_f64().filter(|v| pools_read && *v > 0.0) {
            a.push_str(&format!(" People traded {} of it in 24 hours.", usd(v)));
        }
        out.push((format!("What is the price of {sym}?"), a));
    }
    if d["answer"]["level"].as_str().is_some_and(|l| l != "unknown") {
        let found: Vec<&str> = d["points"].as_array().into_iter().flatten().map(|p| s(p, "text")).filter(|t| !t.is_empty()).take(6).collect();
        let grade = d["grade"]["letter"].as_str().map(|l| format!(" BTB grades it {l}, where A is best and F is worst.")).unwrap_or_default();
        out.push((format!("Is {sym} safe to buy?"), format!("{}.{grade}{} A check finds known risks; it cannot promise that a token is safe.", s(&d["answer"], "text").trim_end_matches('.'), if found.is_empty() { String::new() } else { format!(" What the check found: {}.", found.join("; ")) })));
    }
    if let Some(h) = d["holders"].as_u64().filter(|h| *h > 0) {
        let top = d["top10Share"].as_f64().map(|t| format!(" The ten biggest wallets hold {:.0}% of the supply.", t * 100.0)).unwrap_or_default();
        out.push((format!("How many people hold {sym}?"), format!("{} wallets hold {sym}.{top}", thousands(h))));
    }
    if let Some(l) = d["liquidityUsd"].as_f64().filter(|l| pools_read && *l > 0.0) {
        let n = d["poolCount"].as_u64().unwrap_or(0) as usize;
        let mut dexes: Vec<String> = vec![];
        for p in d["lp"]["pools"].as_array().into_iter().flatten() {
            let dex = shown_dex(s(p, "dex"));
            let dex = dex.chars().next().map(|c| c.to_uppercase().collect::<String>() + &dex[c.len_utf8()..]).unwrap_or_default();
            let x = format!("{dex} {} against {}", s(p, "version"), s(p, "quote")).replace("  ", " ");
            if !dexes.contains(&x) && dexes.len() < 3 {
                dexes.push(x);
            }
        }
        out.push((format!("Where can I trade {sym}?"), format!("On {net}, {} is in {}{} with {sym}.{}", usd(l), ui::count(n.max(1), "pool"), if n >= 30 { " or more" } else { "" }, if dexes.is_empty() { String::new() } else { format!(" The biggest: {}.", dexes.join(", ")) })));
    }
    out
}

/// The whole answer of `token_scan` as a page part (unit-tested). `pools`: the pools with the token, or an empty place
/// (`#scslot`) that the page's own list moves into.
pub fn render_scan(d: &Value, refresh_href: &str, pools: &str) -> String {
    let (sym, name, token) = (s(d, "symbol"), s(d, "name"), s(d, "token"));
    let level = d["answer"]["level"].as_str().unwrap_or("unknown");
    let (good, bad) = (level == "good", level == "bad");
    // Without the contract or the pools a letter would look like an all clear.
    let letter = if level == "unknown" { "?" } else { d["grade"]["letter"].as_str().unwrap_or("?") };
    let mut meta = format!(r#"<span>{}</span>"#, esc(s(d, "chain")));
    if let Some(c) = d["meta"]["createdAt"].as_i64() {
        meta.push_str(&format!("<span>{}</span>", age_label(c)));
    }
    meta.push_str(&format!(r#"<button type="button" data-copy="scaddr" title="Copy the address">{}</button><span class="sr" id="scaddr">{}</span>"#, esc(&short_addr(token)), esc(token)));
    let out = |url: &str, label: &str| if url.starts_with("https://") || url.starts_with("http://") { format!(r#"<a href="{}" target="_blank" rel="noreferrer noopener nofollow">{}</a>"#, esc(url), esc(label)) } else { String::new() };
    if let Some(w) = d["meta"]["websites"][0].as_str() {
        meta.push_str(&out(w, "Website"));
    }
    if let Some(x) = d["meta"]["socials"].as_array().into_iter().flatten().find(|x| x["type"] == "twitter") {
        meta.push_str(&out(s(x, "url"), "X"));
    }
    if !s(d, "explorer").is_empty() {
        meta.push_str(&out(&format!("{}/token/{token}", s(d, "explorer")), "Explorer"));
    }
    let points: String = d["points"].as_array().into_iter().flatten().map(|p| {
        let lv = match s(p, "level") { "good" => "good", "serious" => "serious", _ => "care" };
        format!(r#"<li class="{lv}"><span>{}{}</span></li>"#, esc(s(p, "text")), if p["new"] == true { " <em>new</em>" } else { "" })
    }).collect();
    let note = d["answer"]["note"].as_str().map(|n| format!("<small>{}</small>", esc(n))).unwrap_or_default();
    let swap = format!(r#"<a class="btn{}" href="/swap?chain={}&amp;to={}">Swap {}</a>"#, if good { " go" } else { "" }, esc(s(d, "chainSlug")), urlenc(token), esc(sym));
    let mut h = format!(
        r#"<section class="panel scp"><div class="scwho">{}<div style="min-width:0"><h2>{} <span>{}</span></h2><div class="scmeta">{meta}</div></div></div><div class="scans"><div class="scgr {}" title="Grade">{}</div><p>{}{note}</p></div><ul class="scpts">{points}</ul><div class="scact">{swap}<a class="btn" href="{}">Check again</a></div></section>"#,
        round(sym, &logo_of(s(d, "chainSlug"), token)), esc(sym), if name.eq_ignore_ascii_case(sym) { String::new() } else { esc(name) }, esc(level), esc(letter), esc(d["answer"]["text"].as_str().unwrap_or("We could not check it fully")), esc(refresh_href)
    );

    // ── The main numbers, each once ──
    let pools_read = d["read"]["pools"] != false;
    let num = |label: &str, v: Option<String>, sub: String| format!("<div><dt class=\"k\">{label}</dt><dd{}>{}{}</dd></div>", if v.is_none() { r#" class="no""# } else { "" }, v.as_deref().unwrap_or("Not known"), if sub.is_empty() { sub } else { format!("<small>{sub}</small>") });
    let read = |k: &str| d[k].as_f64().filter(|x| pools_read || *x > 0.0).map(usd);
    let day = d["change"]["h24"].as_f64().map(|c| { let c = if c.abs() < 0.05 { 0.0 } else { c }; format!(r#"<span style="color:var(--{})">{c:+.1}%</span> today"#, if c > 0.0 { "green" } else if c < 0.0 { "red" } else { "mute" }) }).unwrap_or_default();
    let cap = num("Market cap", d["marketCapUsd"].as_f64().map(usd), String::new());
    let cap = if d["marketCapReliable"] == false { cap.replace("<dd>", r#"<dd class="no">"#).replace("</dd>", "<small>Not reliable, too little money in pools</small></dd>") } else { cap };
    let n = d["poolCount"].as_u64().unwrap_or(0) as usize;
    h.push_str(&format!(
        r#"<section class="panel scp"><dl class="scnum">{}{}{}{}{}{}</dl></section>"#,
        num("Price", d["priceUsd"].as_f64().map(fmt_price), day),
        cap,
        num("Liquidity", read("liquidityUsd"), if n > 0 { format!("in {}{}", ui::count(n, "pool"), if n >= 30 { " or more" } else { "" }) } else { String::new() }),
        num("Volume 24h", read("volume24hUsd"), String::new()),
        num("Holders", d["holders"].as_u64().map(thousands), String::new()),
        num("Top 10 wallets hold", d["top10Share"].as_f64().map(|x| format!("{:.0}%", x * 100.0)), String::new()),
    ));

    // ── Price and the range for liquidity ──
    let lp = &d["lp"];
    let avoid = bad || lp["stance"] == "avoid";
    let ends = lp["lowerPct"].as_f64().zip(lp["upperPct"].as_f64());
    let (lo, hi) = ends.unwrap_or((0.0, 0.0));
    let daily = d["history"].as_array().is_some_and(|h| h.len() > 7);
    // Without its daily prices a range would be a guess from one day's move.
    let suggest = daily && ends.is_some() && !avoid && level != "unknown" && d["priceUsd"].is_number();
    let range = if avoid { "Adding liquidity is not a good idea now.".to_string() } else if suggest {
        let kept = lp["backtest"]["daysIn"].as_u64().zip(lp["backtest"]["days"].as_u64()).map(|(a, b)| format!(" The price stayed inside on {a} of the last {b} days.")).unwrap_or_default();
        format!("Suggested range for liquidity: <b>{lo:+.0}% to {hi:+.0}%</b>.{kept}")
    } else { String::new() };
    let chart = price_chart(d["history"].as_array().map_or(&[], |v| v.as_slice()), d["priceUsd"].as_f64(), lo, hi, suggest);
    if !chart.is_empty() {
        let days = d["history"].as_array().map_or(0, |v| v.len());
        h.push_str(&format!(r#"<section class="panel scp"><h2>Last {days} days</h2>{chart}{}</section>"#, if range.is_empty() { String::new() } else { format!(r#"<p class="scrg">{range}</p>"#) }));
    } else if !range.is_empty() {
        h.push_str(&format!(r#"<p class="scrg alone">{range}</p>"#));
    }
    h.push_str(&format!(r#"<div id="scslot">{pools}</div>{}{}<p class="scft">Not financial advice.</p>"#, more(d), ui::answers(&format!("About {sym}"), &questions(d))));
    h
}

/// The biggest pools with this token that BTB tracks, or nothing.
async fn pools_with(app: &App, chain: &str, token: &str, sym: &str) -> String {
    let r = api_uncounted(app, "top_pools", args(&[("chain", json!(chain)), ("query", json!(token)), ("sortBy", json!("tvl")), ("minTvlUsd", json!(0)), ("limit", json!(5))])).await;
    let Ok(v) = r else { return String::new() };
    let list = v["pools"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return String::new();
    }
    let staking = list.iter().any(|p| !staked_cell(p).is_empty());
    let rows: String = list.iter().map(|p| {
        let href = pool_href(s(p, "key"));
        let acts = if p["canAddOnBtb"] == true { format!(r#"<a class="btn" href="{href}/add">Add LP</a><a class="btn" href="{href}#sim">Simulate</a>"#) } else { format!(r#"<a class="btn" href="{href}">View</a>"#) };
        format!(
            r#"<tr><td><div class="pc">{}<div><a href="{href}"><b>{}</b></a><div class="muted sub2" style="font-size:var(--t-foot)">{} · {}</div></div></div></td>{}<td class="n up">{}</td><td class="n">{}</td><td class="acts">{acts}</td></tr>"#,
            pair_logos(p), esc(s(p, "pair")), esc(s(p, "chain")), esc(&shown_dex(s(p, "dex"))), if staking { format!(r#"<td class="n up stk">{}</td>"#, staked_cell(p)) } else { String::new() }, apr_cell(p), usd_v(&p["tvlUsd"])
        )
    }).collect();
    let total = v["total"].as_u64().unwrap_or(0);
    let all = if total > list.len() as u64 { format!(r#"<a class="btn" href="/pools?q={}">See all</a>"#, urlenc(token)) } else { String::new() };
    format!(
        r#"<section class="panel" id="scpools" style="margin-top:12px"><div class="ph"><h2>Pools with {}</h2>{all}</div><div class="scroll"><table><thead><tr><th>Pool</th>{}<th class="n">APR</th><th class="n">TVL</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#,
        esc(sym), if staking { r#"<th class="n">Staked</th>"# } else { "" }
    )
}

/// The pools the scan found, for a token BTB tracks no pool of.
fn other_pools(d: &Value) -> String {
    let list = d["lp"]["pools"].as_array().map_or(&[][..], |v| v.as_slice());
    if list.is_empty() {
        return String::new();
    }
    let rows: String = list.iter().take(5).map(|p| format!(
        r#"<tr><td><b>{} / {}</b><div class="muted" style="font-size:var(--t-foot)">{} {}</div></td><td class="n up">{}</td><td class="n">{}</td><td class="acts"><a class="btn" href="{}" target="_blank" rel="noreferrer noopener">View</a></td></tr>"#,
        esc(s(d, "symbol")), esc(s(p, "quote")), esc(&shown_dex(s(p, "dex"))), esc(s(p, "version")), p["feeApr"].as_f64().map(|a| format!("{:.0}%", a * 100.0)).unwrap_or_else(|| "not known".into()), usd_v(&p["liquidityUsd"]), esc(s(p, "url"))
    )).collect();
    format!(r#"<section class="panel" id="scpools" style="margin-top:12px"><div class="ph"><h2>Pools with {}</h2></div><div class="scroll"><table><thead><tr><th>Pool</th><th class="n">APR</th><th class="n">TVL</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, esc(s(d, "symbol")))
}

/// Results while the person types; Enter or the button still checks what was typed.
const LIVE_JS: &str = r#"(function(){var i=document.querySelector('.scform input[name=token]'),o=document.getElementById('schits');if(!i||!o||i._l)return;i._l=1;i.form.addEventListener('submit',function(e){if(!i.value.trim()||!window.__drOpen)return;e.preventDefault();window.__drOpen(new URL('/scan?'+new URLSearchParams(new FormData(i.form)),location.href))});var t=0,c=null,first=o.innerHTML;
function get(q,left){fetch('/scan/find?q='+encodeURIComponent(q),{signal:c.signal}).then(function(r){var m=r.headers.get('x-more');return r.text().then(function(h){if(i.value.trim()!==q)return;o.innerHTML=h;if(m&&left)t=setTimeout(function(){get(q,left-1)},700)})}).catch(function(){})}
i.addEventListener('input',function(){clearTimeout(t);var q=i.value.trim();if(c)c.abort();if(!q){o.innerHTML=first;return}t=setTimeout(function(){c=new AbortController();get(q,2)},100)});
if(!i.value&&matchMedia('(hover:hover)').matches)i.focus()})();"#;
/// Puts the answer in, then moves the page's own pool list to its place in it. A failed read says so.
const FILL_JS: &str = r#"(function(){var el=document.getElementById('scres');if(!el)return;fetch(el.dataset.u,{credentials:'same-origin',cache:'no-store'}).then(function(r){if(!r.ok)throw 0;return r.text()}).then(function(h){el.innerHTML=h;var p=document.querySelector('#scwait #scpools'),s=document.getElementById('scslot');if(p&&s)s.replaceChildren(p)}).catch(function(){el.innerHTML='<div class="note bad">The check did not finish, so nothing is known about this token yet.</div><a class="btn go" href="'+location.pathname+location.search+'">Try again</a>'})})();"#;
static FILL_LIVE_JS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{FILL_JS}{LIVE_JS}"));

/// One token to tap. Without `sub`, the network stands under the name.
fn hit(chain: &str, address: &str, symbol: &str, sub: &str, logo: &str, right: &str) -> String {
    let label = CHAINS.iter().find(|c| c.0 == chain).map_or(chain, |c| c.1);
    let (under, side) = if sub.is_empty() { (label, "") } else { (sub, label) };
    format!(
        r#"<a href="/scan?chain={}&amp;token={}">{}<div style="min-width:0"><b>{}</b><span>{}</span></div><div class="r"><b>{}</b>{}</div></a>"#,
        esc(&urlenc(chain)), esc(&urlenc(address)), round(symbol, logo), esc(symbol), esc(under), esc(right), if side.is_empty() { String::new() } else { format!("<span>{}</span>", esc(side)) }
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
    let say = if more { "Searching..." } else { "No token by that name. Paste its address." };
    let mut out = super::swap_page::fragment(format!(r#"<div class="schits">{}</div>"#, if rows.is_empty() { format!(r#"<div class="pad muted">{say}</div>"#) } else { rows }));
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
            rows.push_str(&hit(&chain, &a, &sym, "", &logo_of(&chain, &a), &usd(vol)));
            seen.push(sym);
        }
    }
    if rows.is_empty() { rows } else { format!(r#"<h2>Traded most today</h2><div class="schits">{rows}</div>"#) }
}

fn slug_of(p: &crate::pools::Pool) -> Option<&'static str> {
    CHAINS.iter().find(|c| crate::pools::chain_key(c.0) == crate::pools::chain_key(&p.chain)).map(|c| c.0)
}

/// The one address of a token's page. A Solana address is case sensitive. The same order as every link to this page:
/// another order is another page to a search engine.
fn canon_of(chain: &str, token: &str) -> String {
    format!("/scan?chain={chain}&token={}", urlenc(&if chain == "solana" { token.to_string() } else { token.to_lowercase() }))
}

/// `/token/{chain}/{address}`, as people and assistants write it, goes to the token's page.
pub async fn by_path(axum::extract::Path((chain, token)): axum::extract::Path<(String, String)>) -> Response {
    let chain = chain_of(&HashMap::from([("chain".to_string(), chain)]));
    if chain.is_empty() || !is_wallet(&token) {
        return super::redirect("/scan");
    }
    super::redirect_perm(&canon_of(chain, &token))
}

/// The pages made from live data that are worth a place in a search engine: tokens and pools with real money in them,
/// biggest first, and every tokenized stock.
pub(crate) async fn live_sitemap_xml(app: &App) -> String {
    let mut by: HashMap<String, f64> = HashMap::new();
    let mut pools: Vec<(String, f64)> = vec![];
    if let Some(sn) = crate::snapshot_now(app).await {
        for p in &sn.pools {
            if p.tvl() >= 500_000.0 {
                pools.push((pool_href(&crate::pools::pool_key(p)), p.tvl()));
            }
            let Some(chain) = slug_of(p) else { continue };
            for t in p.tokens().iter().filter(|t| is_wallet(t)) {
                *by.entry(canon_of(chain, t)).or_default() += p.tvl();
            }
        }
    }
    let mut all: Vec<_> = by.into_iter().filter(|(_, tvl)| *tvl >= 250_000.0).collect();
    for l in [&mut all, &mut pools] {
        l.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    }
    let stocks = crate::rwa::stock_tickers().into_iter().filter(|t| t.3 >= 100_000.0).map(|t| stocks_page::path_of(&t.0));
    let list: Vec<String> = all.into_iter().take(1000).chain(pools.into_iter().take(2000)).map(|x| x.0).chain(stocks).chain(funding_page::COINS.iter().map(|c| format!("/funding/{}", c.to_lowercase()))).collect();
    let rows: String = list.iter().map(|u| format!("<url><loc>{}{}</loc><changefreq>daily</changefreq></url>", super::SITE, esc(u))).collect();
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">{rows}</urlset>"#)
}

pub async fn live_sitemap(State(app): State<App>) -> Response {
    ([("content-type", "application/xml; charset=utf-8"), ("cache-control", "public, max-age=3600")], live_sitemap_xml(&app).await).into_response()
}

/// `/scan`: the search and the token's pools at once. A person gets the page at once and the check from `/scan/data` when
/// it is not ready; a search engine or an assistant does not wait for scripts, so its page is sent with the check in it.
pub async fn scan(State(app): State<App>, headers: HeaderMap, Query(qm): Q) -> Response {
    let mut chain = chain_of(&qm);
    let token = q(&qm, "token");
    let refresh = q(&qm, "refresh") == "1";
    let mut pg = Page::new("Token check: is this token safe to buy?", "scan", None);
    pg.tools.extend(["token_scan", "quick_token_check", "token_safety", "token_holders", "find_token"]);
    pg.extra_js = Some(if token.is_empty() { LIVE_JS } else { FILL_LIVE_JS.as_str() });

    // An address of our own pools: its name and network are known before the check is done.
    let mut sym = String::new();
    if is_wallet(token) && let Some(sn) = crate::snapshot_now(&app).await {
        let known = sn.pools.iter().filter(|p| p.tokens().iter().any(|t| t.eq_ignore_ascii_case(token)) && slug_of(p).is_some_and(|c| chain.is_empty() || c == chain)).max_by(|a, b| a.tvl().total_cmp(&b.tvl()));
        if let Some(p) = known {
            chain = slug_of(p).unwrap_or(chain);
            sym = p.tokens().iter().position(|t| t.eq_ignore_ascii_case(token)).and_then(|i| p.pair.split(['-', '/']).nth(i)).unwrap_or("").trim().to_string();
        }
    }
    let mut ready = if refresh || chain.is_empty() { None } else { crate::scan::recent(chain, token) };
    if ready.is_none() && !refresh && is_wallet(token) && !super::ai_md::is_person(&headers) {
        let ask = api_uncounted(&app, "token_scan", args(&[("chain", json!(chain)), ("token", json!(token))]));
        ready = tokio::time::timeout(std::time::Duration::from_secs(12), ask).await.ok().and_then(Result::ok);
    }
    // A token of none of our pools has a page of its own when real money trades it.
    if let Some(d) = &ready && sym.is_empty() && d["liquidityUsd"].as_f64().is_some_and(|l| l >= 10_000.0) {
        chain = CHAINS.iter().map(|c| c.0).find(|c| *c == s(d, "chainSlug")).unwrap_or(chain);
        sym = s(d, "symbol").to_string();
    }
    let network = CHAINS.iter().find(|c| c.0 == chain).map_or("", |c| c.1);
    let short_tok = short_addr(token);
    let (title_s, canon_s);
    let mut desc_s = "Check any token before you buy: can it be sold, who holds it, how much money is in its pools, and a grade from A to F.".to_string();
    let heading = if token.is_empty() { "Token check".to_string() } else if sym.is_empty() { format!("Check of {short_tok}") } else { format!("Is {sym} safe to buy?") };
    if !token.is_empty() {
        if sym.is_empty() {
            title_s = format!("Token check: {short_tok}");
            pg.canonical = Some("/scan");
            pg.noindex = true;
        } else {
            title_s = format!("{sym} on {network}: price, holders and safety check");
            desc_s = format!("{sym} on {network} ({token}): warnings, grade, price, holders, liquidity and the pools that trade it, checked live.");
            if let Some(d) = &ready && let Some(p) = d["priceUsd"].as_f64().filter(|p| *p > 0.0) {
                let name = Some(s(d, "name")).filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(&sym)).map(|n| format!(" ({n})")).unwrap_or_default();
                desc_s = format!("{token} is {sym}{name} on {network}. Price {}{}. {}.", fmt_price(p), d["holders"].as_u64().map(|h| format!(", {} holders", thousands(h))).unwrap_or_default(), s(&d["answer"], "text"));
            }
            canon_s = canon_of(chain, token);
            pg.canonical = Some(&canon_s);
        }
        pg.title = &title_s;
    }
    pg.desc = Some(&desc_s);

    let opts: Vec<(String, String)> = std::iter::once((String::new(), "Any".to_string())).chain(CHAINS.iter().map(|(v, l)| (v.to_string(), l.to_string()))).collect();
    let net = ui::Pick { name: "chain", title: "Network", cur: chain, none: "", opts: &opts, logos: &[] }.setting();
    app.tokens.warm(&app.http);
    let pools = if sym.is_empty() { String::new() } else { pools_with(&app, chain, token, &sym).await };
    let first = if token.is_empty() { popular(&app).await } else { String::new() };
    let result = if token.is_empty() { String::new() } else if let Some(d) = &ready {
        let again = format!("/scan?chain={}&token={}&refresh=1", urlenc(s(d, "chainSlug")), urlenc(s(d, "token")));
        format!("<div>{}</div>", render_scan(d, &again, &if pools.is_empty() { other_pools(d) } else { pools }))
    } else {
        let url = format!("/scan/data?chain={chain}&token={}{}{}", urlenc(token), if refresh { "&refresh=1" } else { "" }, if pools.is_empty() { "&pools=1" } else { "" });
        format!(r#"<div id="scres" data-u="{}" aria-live="polite"><section class="panel scp"><p class="muted" style="margin:0 0 14px">Checking {}...</p><div class="skel" style="height:150px"></div></section></div><div id="scwait">{pools}</div>"#, esc(&url), esc(if sym.is_empty() { &short_tok } else { &sym }))
    };
    let body = format!(
        r#"{STYLE}<h1 class="sr">{}</h1>{}<form class="tb scform noembed" method="get" action="/scan"><div class="tb-l">{}{net}</div><div class="tb-r"><button class="tbp{}" type="submit">Check</button></div></form><div id="schits">{first}</div>{result}"#,
        esc(&heading), if token.is_empty() { "" } else { r#"<a class="muted noembed" href="/scan">&larr; Token check</a>"# }, ui::search("token", "", token, "Token name or address"), if token.is_empty() { " go" } else { "" }
    );
    ok(pg.render(&body), "public, max-age=30")
}

/// `/scan/data`: the finished check as a page part.
pub async fn data(State(app): State<App>, Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let token = q(&qm, "token").trim().to_string();
    let refresh = q(&qm, "refresh") == "1";
    if token.is_empty() || token.len() > 80 {
        return super::swap_page::fragment(note("Type a token name or address.", true));
    }
    match api(&app, "token_scan", args(&[("chain", json!(chain)), ("token", json!(token)), ("refresh", if refresh { json!(true) } else { Value::Null })])).await {
        Ok(v) => {
            let again = format!("/scan?chain={}&token={}&refresh=1", urlenc(s(&v, "chainSlug")), urlenc(s(&v, "token")));
            let pools = if q(&qm, "pools") == "1" {
                let ours = pools_with(&app, s(&v, "chainSlug"), s(&v, "token"), s(&v, "symbol")).await;
                if ours.is_empty() { other_pools(&v) } else { ours }
            } else { String::new() };
            super::swap_page::fragment(render_scan(&v, &again, &pools))
        }
        // Not a token: the address may be a wallet.
        Err(e) => {
            let wallet = if is_wallet(&token) { format!(r#"<a class="btn go" href="/portfolio/{}">Open as wallet</a>"#, urlenc(&token)) } else { String::new() };
            super::swap_page::fragment(format!(r#"<section class="panel scp"><div class="scans" style="margin:0 0 20px"><div class="scgr">?</div><p>We could not check this<small>{}</small></p></div><div class="scact">{wallet}<a class="btn" href="/scan?chain={chain}&amp;token={}">Try again</a></div></section>"#, esc(&e), urlenc(&token)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({
            "chain": "Base", "chainSlug": "base", "explorer": "https://base.blockscout.com", "token": "0xed664536023d8e4b1640c394777d34abaff1df8f",
            "symbol": "POD", "name": "Dolphin", "scannedAt": 1766016000000_i64, "priceUsd": 0.2835, "marketCapUsd": 84200000.0, "change": { "h24": -4.2 },
            "liquidityUsd": 2500000.0, "poolCount": 4, "volume24hUsd": 1200000.0, "holders": 1453, "top10Share": 0.444,
            "concentration": { "top10": 0.444, "r11to50": 0.339, "r51to100": 0.107, "pools": 0.0, "rest": 0.11 },
            "cohorts": { "sampledTop": 200, "exact": false, "cohorts": [{ "name": "Whale", "range": "$100k+", "wallets": 25, "usd": 50000000.0 }] },
            "topHolders": [{ "address": "0x1111111111111111111111111111111111111111", "share": 0.12, "usd": 10104000.0, "label": null, "contract": false }],
            "grade": { "score": 68.0, "letter": "C", "capped": null }, "pillars": [{ "key": "safety", "label": "Safety", "score": 100.0, "vsOthers": "better" }],
            "ranks": { "fleetN": 287 }, "read": { "pools": true, "contract": true, "sellTest": true, "holders": true },
            "answer": { "level": "careful", "text": "Be careful with this token", "note": null },
            "points": [{ "level": "care", "text": "Ten wallets hold a large part", "new": true }, { "level": "good", "text": "Its code is public", "new": false }],
            "flow": { "big": [{ "usd": 4200.0, "buy": true, "wallet": "0x2222222222222222222222222222222222222222" }] },
            "history": (0..30).map(|i| json!([1765000000 + i * 86400, 0.25 + i as f64 * 0.001])).collect::<Vec<_>>(),
            "lp": { "stance": "careful", "lowerPct": -20.0, "upperPct": 20.0, "pools": [{ "quote": "WETH", "dex": "uniswap", "version": "v3", "liquidityUsd": 1500000.0, "feeApr": 0.65, "url": "https://dexscreener.com/base/0x1" }], "backtest": { "days": 30, "daysIn": 24 } },
            "scanHistory": [{ "at": 1765843200000_i64, "score": 60.0, "holders": 1400 }, { "at": 1765929600000_i64, "score": 66.0, "holders": 1440 }, { "at": 1766016000000_i64, "score": 68.0, "holders": 1453 }], "meta": {}
        })
    }
    /// What is seen before "Show more" is opened.
    fn seen(h: &str) -> &str {
        h.split(r#"<details class="scmore">"#).next().unwrap()
    }

    /// Someone pastes an address into a search engine or an assistant: the page says in words what it is, and never says a
    /// number that was not read.
    #[test]
    fn the_page_answers_an_address_in_words() {
        let mut d = sample();
        let all = |d: &Value| questions(d).iter().map(|(q, a)| format!("{q} {a}\n")).collect::<String>();
        let t = all(&d);
        for want in ["What is 0xed664536023d8e4b1640c394777d34abaff1df8f? It is the contract address of Dolphin (POD), a token on Base.", "down 4.2% in 24 hours", "Its market cap is $84.20M.", "1,453 wallets hold POD.", "BTB grades it C", "$2.50M is in 4 pools with POD. The biggest: Uniswap v3 against WETH."] {
            assert!(t.contains(want), "{want} in {t}");
        }
        assert!(render_scan(&d, "/scan", "").contains("<summary><h2>About POD</h2></summary>"));
        d["priceUsd"] = Value::Null;
        d["holders"] = Value::Null;
        d["read"]["pools"] = json!(false);
        d["answer"]["level"] = json!("unknown");
        let t = all(&d);
        assert_eq!(t.lines().count(), 1, "{t}");
        assert_eq!(canon_of("base", "0xAB"), "/scan?chain=base&token=0xab");
        assert_eq!(canon_of("solana", "AbC"), "/scan?chain=solana&token=AbC");
    }

    #[test]
    fn the_answer_leads_and_a_number_stands_once() {
        let d = sample();
        let h = render_scan(&d, "/scan?chain=base&token=POD&refresh=1", &other_pools(&d));
        let at = |t: &str| h.find(t).unwrap_or_else(|| panic!("missing {t}"));
        let order = ["Be careful with this token", "Ten wallets hold a large part", "Its code is public", "Market cap", "Last 30 days", "Pools with POD", "Show more", "Against 287 other tokens", "Who has the supply", "Biggest wallets", "Biggest trades lately", "Earlier checks"];
        assert!(order.windows(2).all(|w| at(w[0]) < at(w[1])), "order: {:?}", order.map(at));
        // Said again in words only in the closed part at the end.
        let (page, words) = h.split_once(r#"<script type="application/ld+json">"#).unwrap();
        for once in ["$2.50M", "$84.20M", "1,453", "44%"] {
            assert_eq!((page.matches(once).count(), words.matches(once).count()), (1, 2), "{once}");
        }
        assert!(h.contains("24 of the last 30 days") && h.contains("<em>new</em>"));
        let mut few = d.clone();
        few["ranks"]["fleetN"] = json!(99);
        few["marketCapReliable"] = json!(false);
        let f = render_scan(&few, "/scan", "");
        assert!(!f.contains("other tokens") && f.contains("Not reliable") && !h.contains("Not reliable"));
    }

    /// Every risk flag of the security check is on the page without opening anything.
    #[test]
    fn every_risk_flag_is_seen_without_show_more() {
        let mut flags: Vec<String> = crate::scan::GOPLUS_FLAGS.iter().map(|f| f.1.to_string()).collect();
        flags.extend(["the mint authority is still set: more can be created", "the freeze authority is still set: holders' tokens can be frozen", "the creator still holds 12% of the supply", "some new flag"].map(String::from));
        for f in &flags {
          for gone in [true, false] {
            let safety = json!({ "checked": true, "flags": [f], "details": { "ownerGone": gone } });
            let read = json!({ "pools": true, "contract": true, "sellTest": true, "holders": true });
            let points = crate::scan::points_of(&[], &safety, &read, None, None);
            let mut d = sample();
            d["points"] = json!(points);
            d["answer"] = crate::scan::answer_of(&points, &read, 90.0);
            let h = render_scan(&d, "/scan", "");
            let words = points[0]["text"].as_str().unwrap();
            assert!(points[0]["level"] != "good" && seen(&h).contains(&esc(words)), "{f} is not seen");
          }
        }
    }

    #[test]
    fn what_was_not_read_is_said_and_never_looks_safe() {
        let mut d = sample();
        for k in ["priceUsd", "marketCapUsd", "holders", "top10Share", "concentration", "cohorts", "ranks", "flow"] { d[k] = Value::Null; }
        for k in ["topHolders", "history", "scanHistory", "pillars"] { d[k] = json!([]); }
        d["liquidityUsd"] = json!(0.0);
        d["volume24hUsd"] = json!(0.0);
        d["poolCount"] = json!(0);
        d["read"] = json!({ "pools": false, "contract": false, "sellTest": false, "holders": false });
        d["grade"] = json!({ "score": 95.0, "letter": "A" });
        d["answer"] = crate::scan::answer_of(&[], &d["read"], 95.0);
        let h = render_scan(&d, "/scan", "");
        assert_eq!(h.matches("Not known").count(), 6);
        assert!(h.contains("We could not check it fully") && h.contains("We could not read the contract") && h.contains(r#"title="Grade">?<"#));
        assert!(!h.contains("$0") && !h.contains("Show more") && !h.contains("btn go") && !h.contains("Suggested range"));
        // An older answer without these fields is no all clear either.
        d["answer"] = Value::Null;
        assert!(render_scan(&d, "/scan", "").contains("We could not check it fully"));
    }

    #[test]
    fn small_prices_keep_their_digits() {
        assert_eq!(fmt_price(4.023e-6), "$0.000004023");
        assert_eq!((fmt_price(0.2835).as_str(), fmt_price(821.06).as_str()), ("$0.2835", "$821.06"));
        let net = |c: &str| chain_of(&[("chain".to_string(), c.to_string())].into_iter().collect());
        assert_eq!((net("bsc"), net("nowhere")), ("bnb", ""));
    }
}
