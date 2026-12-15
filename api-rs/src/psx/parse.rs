//! PSX page and feed parsers, ported from PSX Lens (convex/lib/psxparse.ts, itself a port of the old Rust
//! backend/src/parse.rs with later fixes: people tables, name badges, bank and insurer revenue labels, as-of time).

use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).expect("regex"));
    };
}

pub fn decode(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&rsquo;", "\u{2019}")
        .replace("&ldquo;", "\u{201c}")
        .replace("&rdquo;", "\u{201d}")
        .replace("&ndash;", "\u{2013}")
        .replace("&mdash;", "\u{2014}")
}

re!(TAG, r"<[^>]+>");
re!(WS, r"\s+");

pub fn strip_tags(s: &str) -> String {
    TAG.replace_all(s, "").into_owned()
}

pub fn clean(s: &str) -> String {
    WS.replace_all(&decode(&strip_tags(s)), " ").trim().to_string()
}

re!(RS_TAIL, r"(?i)[Rs.\s]*$");
re!(RS_HEAD, r"(?i)^Rs\.?\s*");

/// "1,463,399" -> 1463399; "(0.74)" -> -0.74; "-" -> None
pub fn to_number(raw: Option<&str>) -> Option<f64> {
    let mut s = raw?.trim().to_string();
    if s.is_empty() || s == "-" || s == "--" || s.eq_ignore_ascii_case("n/a") {
        return None;
    }
    let mut negative = false;
    if s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        negative = true;
        s = s[1..s.len() - 1].to_string();
    }
    let s = RS_TAIL.replace(&s, "").into_owned();
    let s = RS_HEAD.replace(&s, "").into_owned();
    let s: String = s.chars().filter(|c| *c != ',' && !c.is_whitespace()).collect();
    if s.is_empty() || s == "-" || s == "--" {
        return None;
    }
    let n: f64 = s.parse().ok()?;
    if !n.is_finite() {
        return None;
    }
    Some(if negative { -n } else { n })
}

fn num(s: &str) -> Option<f64> {
    to_number(Some(s))
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ParsedQuote {
    pub symbol: String,
    pub marker: Option<String>,
    pub sector: Option<String>,
    pub ldcp: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub price: Option<f64>,
    pub change: Option<f64>,
    pub change_pct: Option<f64>,
    pub volume: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ParsedIndex {
    pub id: String,
    pub value: Option<f64>,
    pub change: Option<f64>,
    pub change_pct: Option<f64>,
}

re!(THEAD, r"(?s)<thead[^>]*>(.*?)</thead>");
re!(DATA_NAME, r#"data-name="([^"]+)""#);
re!(TBODY, r"(?s)<tbody[^>]*>(.*?)</tbody>");
re!(TR, r"(?s)<tr[^>]*>(.*?)</tr>");
re!(TR_PLAIN, r"(?s)<tr>(.*?)</tr>");
re!(TD, r"(?s)<td[^>]*>(.*?)</td>");
re!(TD_ATTR, r"(?s)<td([^>]*)>(.*?)</td>");
re!(TH, r"(?s)<th[^>]*>(.*?)</th>");
re!(X_MARKER, r"^(.*?)(X[DBRI])$");

fn cells(row: &str) -> Vec<String> {
    TD.captures_iter(row).map(|c| clean(&c[1])).collect()
}

pub fn parse_market_watch(html: &str) -> Vec<ParsedQuote> {
    let names: Vec<String> = THEAD.captures(html).map(|h| DATA_NAME.captures_iter(&h[1]).map(|c| c[1].to_string()).collect()).unwrap_or_default();
    let Some(body) = TBODY.captures(html) else { return vec![] };
    let mut out = Vec::new();
    for row in TR.captures_iter(&body[1]) {
        let cs = cells(&row[1]);
        if cs.len() < 5 {
            continue;
        }
        let rec: HashMap<&str, &str> = names.iter().enumerate().filter_map(|(i, n)| cs.get(i).map(|c| (n.as_str(), c.as_str()))).collect();
        let sym = rec.get("symbol").copied().unwrap_or(cs[0].as_str()).trim().to_string();
        if sym.is_empty() {
            continue;
        }
        let pct = to_number(rec.get("changePercent").or(rec.get("percentChange")).copied());
        out.push(ParsedQuote {
            symbol: sym,
            marker: None,
            sector: rec.get("sectorName").map(|s| s.to_string()),
            ldcp: to_number(rec.get("ldcp").copied()),
            open: to_number(rec.get("open").copied()),
            high: to_number(rec.get("high").copied()),
            low: to_number(rec.get("low").copied()),
            price: to_number(rec.get("current").or(rec.get("close")).copied()),
            change: to_number(rec.get("change").copied()),
            change_pct: pct.map(|p| p / 100.0),
            volume: to_number(rec.get("volume").copied()),
        });
    }
    let present: std::collections::HashSet<String> = out.iter().map(|r| r.symbol.clone()).collect();
    for row in out.iter_mut() {
        if let Some(m) = X_MARKER.captures(&row.symbol.clone())
            && !present.contains(&m[1])
        {
            row.symbol = m[1].to_string();
            row.marker = Some(m[2].to_string());
        }
    }
    out
}

re!(INDICES, r#"(?s)<div class="topIndices__item__name">(.*?)</div>\s*<div class="topIndices__item__val">(.*?)</div>\s*</div>\s*<div class="([^"]*)">\s*<div class="topIndices__item__change">(.*?)</div>\s*<div class="topIndices__item__changep">(.*?)</div>"#);

pub fn parse_indices(html: &str) -> Vec<ParsedIndex> {
    INDICES
        .captures_iter(html)
        .filter_map(|m| {
            let id = clean(&m[1]);
            if id.is_empty() {
                return None;
            }
            // PSX writes "471.27" and "(0.28%)" and shows the direction only as a class (change__text--pos / --neg).
            let sign = if m[3].contains("neg") { -1.0 } else { 1.0 };
            let signed = |t: &str| num(t.trim_start_matches(['+', '-'])).map(|v| v * sign);
            let pct = signed(&clean(&m[5]).replace(['(', ')', '%', ' '], ""));
            // change_pct in percent (0.28 for 0.28%), as the board and every page read index changes.
            Some(ParsedIndex { id, value: num(&clean(&m[2])), change: signed(&clean(&m[4])), change_pct: pct })
        })
        .collect()
}

/// `/timeseries/int/{SYM}`: `{"status":1,"data":[[unixSeconds, price, volume], ...]}` newest first -> oldest first.
pub fn parse_intraday(raw: &str) -> Vec<(i64, f64)> {
    let v: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
    let mut out: Vec<(i64, f64)> = v["data"].as_array().into_iter().flatten().filter_map(|r| Some((r.get(0)?.as_f64()? as i64, r.get(1)?.as_f64()?))).collect();
    out.sort_by_key(|x| x.0);
    out
}

pub const PSX_BASE: &str = "https://dps.psx.com.pk";
pub const USER_AGENT: &str = "psx-lens/0.1 (+https://psxlens.com; research data ingest)";

/// A PSX page (GET), or an error for a non-2xx answer.
pub async fn psx_fetch(http: &reqwest::Client, path: &str) -> Result<String, String> {
    let base = std::env::var("PSX_BASE_URL").unwrap_or_else(|_| PSX_BASE.into());
    let r = http.get(format!("{base}{path}")).header("user-agent", USER_AGENT).timeout(std::time::Duration::from_secs(30)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("psx {path} -> {}", r.status().as_u16()));
    }
    r.text().await.map_err(|e| e.to_string())
}

pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "unknown".into() } else { out }
}

pub fn announcement_category(kind: &str) -> &'static str {
    let k = kind.to_lowercase();
    if k.contains("result") || k.contains("financial") {
        "financial_results"
    } else if k.contains("board") {
        "board_meetings"
    } else if k.contains("dividend") {
        "dividends"
    } else if k.contains("book") || k.contains("closure") {
        "book_closures"
    } else if k.contains("acqui") {
        "acquisitions"
    } else if k.contains("merger") {
        "mergers"
    } else if k.contains("default") {
        "defaults"
    } else if k.contains("rating") {
        "credit_rating"
    } else if k.contains("regulat") {
        "regulatory_notices"
    } else if k.contains("management") || k.contains("ceo") || k.contains("director") {
        "management_changes"
    } else if k.contains("buyback") {
        "buybacks"
    } else if k.contains("capital") || k.contains("right") {
        "capital_changes"
    } else {
        "material_information"
    }
}

fn month_of(s: &str) -> Option<u32> {
    let k = s.get(..3)?.to_lowercase();
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|m| *m == k).map(|i| i as u32 + 1)
}

pub fn iso(y: i32, m: u32, d: u32) -> Option<String> {
    chrono::NaiveDate::from_ymd_opt(y, m, d).map(|dt| dt.format("%Y-%m-%d").to_string())
}

re!(US_DATE, r"([A-Za-z]{3,9})\s+(\d{1,2}),\s*(\d{4})");
re!(DMY, r"^(\d{1,2})/(\d{1,2})/(\d{4})$");
re!(DMY_ALL, r"(\d{1,2}/\d{1,2}/\d{4})");

/// "Jul 29, 2026" / "July 29, 2026 3:23 PM" -> "2026-07-29"
pub fn parse_us_date(raw: &str) -> Option<String> {
    let c = US_DATE.captures(raw)?;
    iso(c[3].parse().ok()?, month_of(&c[1])?, c[2].parse().ok()?)
}

/// "11/08/2026" (dd/mm/yyyy) -> ISO
pub fn parse_dmy_date(raw: &str) -> Option<String> {
    let c = DMY.captures(raw.trim())?;
    iso(c[3].parse().ok()?, c[2].parse().ok()?, c[1].parse().ok()?)
}

fn first_match(html: &str, re: &Regex) -> Option<String> {
    re.captures(html).map(|m| clean(&m[1]))
}

fn pct_ratio(v: Option<&str>) -> Option<f64> {
    to_number(v).map(|n| n / 100.0)
}

// ---- symbols feed + EOD timeseries ----

#[derive(Debug, Clone, serde::Serialize)]
pub struct SymbolEntry {
    pub symbol: String,
    pub name: Option<String>,
    pub sector_name: Option<String>,
    pub is_debt: bool,
    pub is_etf: bool,
}

pub fn parse_symbols_json(raw: &str) -> Vec<SymbolEntry> {
    let v: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .map(|e| SymbolEntry {
            symbol: e["symbol"].as_str().unwrap_or("").to_string(),
            name: e["name"].as_str().map(String::from),
            sector_name: e["sectorName"].as_str().map(String::from),
            is_debt: e["isDebt"].as_bool().unwrap_or(false),
            is_etf: e["isETF"].as_bool().unwrap_or(false),
        })
        .collect()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct EodBar {
    pub date: String,
    pub close: f64,
    pub volume: Option<f64>,
    pub open: Option<f64>,
}

/// `[unixSeconds, close, volume, open]` newest first; returned oldest first.
pub fn parse_eod_json(raw: &str) -> Vec<EodBar> {
    let v: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
    if v["status"].as_i64().unwrap_or(0) != 1 {
        return vec![];
    }
    let as_num = |x: &serde_json::Value| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok()));
    let mut bars: Vec<EodBar> = v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let r = r.as_array()?;
            if r.len() < 2 {
                return None;
            }
            let ts = as_num(&r[0])?;
            let close = as_num(&r[1])?;
            let date = chrono::DateTime::from_timestamp(ts as i64, 0)?.format("%Y-%m-%d").to_string();
            Some(EodBar { date, close, volume: r.get(2).and_then(as_num), open: r.get(3).and_then(as_num) })
        })
        .collect();
    bars.reverse();
    bars
}

// ---- index constituents (/indices/KSE100) ----

#[derive(Debug, Clone, serde::Serialize)]
pub struct ParsedIndexMember {
    pub symbol: String,
    pub name: String,
    pub index_weight_pct: Option<f64>,
    pub free_float_m: Option<f64>,
    pub market_cap_m: Option<f64>,
}

re!(COMPANY_HREF, r#"href="/company/([A-Za-z0-9]+)""#);
re!(DATA_ORDER, r#"data-order="([A-Za-z0-9]+)""#);
re!(SYMBOL_OK, r"^[A-Z0-9]+$");

pub fn parse_index_members(html: &str) -> Vec<ParsedIndexMember> {
    let mut out = Vec::new();
    for row in TR.captures_iter(html) {
        let raw: Vec<(String, String)> = TD_ATTR.captures_iter(&row[1]).map(|c| (c[1].to_string(), c[2].to_string())).collect();
        let cs: Vec<String> = raw.iter().map(|(_, b)| clean(b)).collect();
        if cs.len() < 11 {
            continue;
        }
        // The symbol cell carries status badges ("ABL" + "XD"): read the symbol from its link or data-order.
        let linked = COMPANY_HREF.captures(&raw[0].1).map(|c| c[1].to_string()).or_else(|| DATA_ORDER.captures(&raw[0].0).map(|c| c[1].to_string())).unwrap_or_else(|| cs[0].clone());
        let symbol = linked.trim().to_uppercase();
        if symbol.is_empty() || symbol == "SYMBOL" || !SYMBOL_OK.is_match(&symbol) {
            continue;
        }
        out.push(ParsedIndexMember { symbol, name: cs[1].clone(), index_weight_pct: num(&cs[6]), free_float_m: num(&cs[9]), market_cap_m: num(&cs[10]) });
    }
    out
}

// ---- market-wide announcement listing (POST /announcements) ----

#[derive(Debug, Clone, serde::Serialize)]
pub struct ParsedAnnouncementRow {
    pub symbol: String,
    pub company: String,
    pub date: String,
    pub time: Option<String>,
    pub title: String,
    pub document_url: Option<String>,
}

re!(DOC_HREF, r#"href="([^"]*/download/document/[^"]+)""#);

pub fn parse_announcement_rows(html: &str, base_url: &str) -> Vec<ParsedAnnouncementRow> {
    let mut out = Vec::new();
    for row in TR.captures_iter(html) {
        let raw = &row[1];
        let cs = cells(raw);
        if cs.len() < 5 {
            continue;
        }
        let Some(date) = parse_us_date(&cs[0]) else { continue };
        let symbol = cs[2].trim().to_uppercase();
        if symbol.is_empty() || !SYMBOL_OK.is_match(&symbol) {
            continue;
        }
        let document_url = DOC_HREF.captures(raw).map(|h| if h[1].starts_with("http") { h[1].to_string() } else { format!("{}{}", base_url.trim_end_matches('/'), &h[1]) });
        out.push(ParsedAnnouncementRow { symbol, company: cs[3].clone(), date, time: (!cs[1].trim().is_empty()).then(|| cs[1].clone()), title: cs[4].clone(), document_url });
    }
    out
}

// ---- payouts listing (POST /payouts) ----

#[derive(Debug, Clone, serde::Serialize)]
pub struct PayoutComponent {
    pub raw: String,
    pub percent: Option<f64>,
    /// A cash dividend stated in rupees per share ("Rs. 8.25 (D)") rather than as a percent of par.
    pub rupees: Option<f64>,
    pub kind: String,
    pub is_final: bool,
    pub is_special: bool,
    pub interim: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ParsedPayout {
    pub symbol: String,
    pub company: String,
    pub sector: String,
    pub raw: String,
    pub percent: Option<f64>,
    pub amount: Option<f64>,
    pub kind: String,
    pub is_final: bool,
    pub is_special: bool,
    pub interim: Option<String>,
    pub announced: Option<String>,
    pub closure_from: Option<String>,
    pub closure_to: Option<String>,
    pub closure_from_raw: Option<String>,
    pub closure_corrected: bool,
}

re!(PERCENT, r"([\d.]+)\s*%");
// PSX sometimes drops the % sign: "80(ii) (D)" is 80% of face value. Only a number right before a period marker.
re!(BARE_PERCENT, r"(?i)^\s*(\d+(?:\.\d+)?)\s*\((?:i{1,3}|iv|v|vi|f)\)");
re!(KIND, r"\(([DBRdbr])\)");
re!(RUPEES, r"(?i)Rs\.?\s*(\d+(?:\.\d+)?)");
re!(INTERIM, r"\((i{1,3}|iv|I{1,3}|IV)\)");
re!(PART_SPLIT, r"\s+-\s+");
re!(HAS_DIGIT, r"\d");

pub fn parse_payout_components(raw: &str) -> Vec<PayoutComponent> {
    let text = raw.trim();
    if text.is_empty() {
        return vec![];
    }
    let mut parts: Vec<&str> = PART_SPLIT.split(text).filter(|p| HAS_DIGIT.is_match(p)).collect();
    if parts.is_empty() {
        parts = vec![text];
    }
    parts
        .into_iter()
        .map(|part| {
            let percent = PERCENT
                .captures(part)
                .or_else(|| if RUPEES.is_match(part) { None } else { BARE_PERCENT.captures(part) })
                .and_then(|c| c[1].parse::<f64>().ok())
                .filter(|x| x.is_finite());
            let kind = match KIND.captures(part).map(|c| c[1].to_uppercase()) {
                Some(k) if k == "B" => "bonus",
                Some(k) if k == "R" => "right",
                _ => "dividend",
            };
            // Only an explicit "Rs.": a bare number is ambiguous ("80(ii) (D)" is 80% of par, not Rs 80).
            let rupees = if percent.is_none() && kind == "dividend" { RUPEES.captures(part).and_then(|c| c[1].parse::<f64>().ok()).filter(|n| *n > 0.0) } else { None };
            PayoutComponent {
                raw: part.trim().to_string(),
                percent,
                rupees,
                kind: kind.into(),
                is_final: part.contains("(F)"),
                is_special: part.to_lowercase().contains("special"),
                interim: INTERIM.captures(part).map(|c| c[1].to_lowercase()),
            }
        })
        .collect()
}

/// Outer bounds of every dd/mm/yyyy date in a book-closure cell.
pub fn parse_closure_range(cell: &str) -> (Option<String>, Option<String>) {
    let mut dates: Vec<String> = DMY_ALL.captures_iter(cell).filter_map(|m| parse_dmy_date(&m[1])).collect();
    if dates.is_empty() {
        return (None, None);
    }
    dates.sort();
    (dates.first().cloned(), dates.last().cloned())
}

fn shift_years(iso_date: &str, years: i32) -> Option<String> {
    let d = chrono::NaiveDate::parse_from_str(iso_date, "%Y-%m-%d").ok()?;
    iso(d.year_ce().1 as i32 + years, d.month0() + 1, d.day0() + 1)
}

use chrono::Datelike;

/// Move a book closure forward until it follows its announcement (only a closure months before it is a year typo).
pub fn repair_closure_dates(from: Option<String>, to: Option<String>, announced: Option<&str>) -> (Option<String>, Option<String>, bool) {
    let (Some(f), Some(a)) = (from.as_deref(), announced) else { return (from, to, false) };
    if f >= a {
        return (from, to, false);
    }
    let days = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
    let gap = match (days(a), days(f)) {
        (Some(x), Some(y)) => (x - y).num_days(),
        _ => 0,
    };
    if gap <= 90 || to.as_deref().is_some_and(|t| t >= a) {
        return (from, to, false);
    }
    for shift in 1..=2 {
        if let Some(moved) = shift_years(f, shift)
            && moved.as_str() >= a
        {
            return (Some(moved), to.as_deref().and_then(|t| shift_years(t, shift)), true);
        }
    }
    (from, to, false)
}

re!(TOTAL, r"of\s+([\d,]+)\s+entries");

/// "of 1,234 entries" -> 1234
pub fn parse_total(html: &str) -> Option<i64> {
    TOTAL.captures(html).and_then(|c| num(&c[1])).map(|n| n.trunc() as i64)
}

re!(PAYOUT_BODY, r#"(?s)<tbody class="tbl__body">(.*?)</tbody>"#);

pub fn parse_payouts(html: &str) -> Vec<ParsedPayout> {
    let Some(body) = PAYOUT_BODY.captures(html) else { return vec![] };
    let mut out = Vec::new();
    for row in TR_PLAIN.captures_iter(&body[1]) {
        let cs = cells(&row[1]);
        if cs.len() < 6 {
            continue;
        }
        let announced = parse_us_date(&cs[4]);
        let (raw_from, raw_to) = parse_closure_range(&cs[5]);
        let (closure_from, closure_to, closure_corrected) = repair_closure_dates(raw_from.clone(), raw_to, announced.as_deref());
        for c in parse_payout_components(&cs[3]) {
            let is_cash = c.kind == "dividend";
            let amount = if !is_cash { None } else if let Some(p) = c.percent { Some((p / 10.0 * 100.0).round() / 100.0) } else { c.rupees };
            out.push(ParsedPayout {
                symbol: cs[0].clone(),
                company: cs[1].clone(),
                sector: cs[2].clone(),
                raw: c.raw,
                percent: c.percent,
                amount,
                kind: c.kind,
                is_final: c.is_final,
                is_special: c.is_special,
                interim: c.interim,
                announced: announced.clone(),
                closure_from: closure_from.clone(),
                closure_to: closure_to.clone(),
                closure_from_raw: raw_from.clone(),
                closure_corrected,
            });
        }
    }
    out
}

/// ParsedPayout -> a dividend row.
pub fn payout_to_dividend_row(p: &ParsedPayout) -> serde_json::Value {
    let raw_l = p.raw.to_lowercase();
    let dtype = if p.kind == "bonus" {
        "bonus"
    } else if p.kind == "right" {
        "right"
    } else if raw_l.contains("special") {
        "special"
    } else if p.is_final {
        "final"
    } else {
        "interim"
    };
    let cash = dtype != "bonus" && dtype != "right";
    serde_json::json!({
        "symbol": p.symbol.to_uppercase(),
        "announced_date": p.announced,
        "ex_date": p.closure_from,
        "book_closure_from": p.closure_from,
        "book_closure_to": p.closure_to,
        "book_closure_date": p.closure_to.clone().or(p.closure_from.clone()),
        "dps": if cash { p.amount } else { None },
        "percent": p.percent,
        "period": if p.is_final { "final" } else { "interim" },
        "fiscal_year": p.announced.as_ref().map(|a| a[..4.min(a.len())].to_string()),
        "dividend_type": dtype,
        "is_special": p.is_special || raw_l.contains("special"),
        "raw": p.raw,
        "payment_date": serde_json::Value::Null,
        "source": "psx",
    })
}

// ---- company page (/company/{SYMBOL}) ----

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ParsedProfile {
    pub description: Option<String>,
    pub website: Option<String>,
    pub address: Option<String>,
    pub auditor: Option<String>,
    pub registrar: Option<String>,
    pub fiscal_year_end: Option<String>,
    pub people: Vec<(String, String)>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ParsedFinancialPeriod {
    pub period: String,
    pub revenue: Option<f64>,
    pub net_profit: Option<f64>,
    pub eps: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ParsedCompanyAnnouncement {
    pub kind: String,
    pub date: String,
    pub title: String,
    pub doc_url: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ParsedCompany {
    pub symbol: String,
    pub name: Option<String>,
    pub marker: Option<String>,
    pub listing_status: Option<String>,
    pub market_classification: Option<String>,
    pub sector: Option<String>,
    pub price: Option<f64>,
    pub change: Option<f64>,
    pub change_pct: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub volume: Option<f64>,
    pub ldcp: Option<f64>,
    pub low52: Option<f64>,
    pub high52: Option<f64>,
    pub pe: Option<f64>,
    pub year_change: Option<f64>,
    pub ytd_change: Option<f64>,
    pub market_cap: Option<f64>,
    pub shares: Option<f64>,
    pub free_float: Option<f64>,
    /// Face (par) value per share in rupees: Rs 10 for most, but not all (LCI is Rs 2). Dividends announced as a
    /// percent are a percent of this.
    pub face_value: Option<f64>,
    /// The quote's own "As of" stamp, ISO-8601 in PKT (+05:00).
    pub as_of: Option<String>,
    pub profile: ParsedProfile,
    pub annuals: Vec<ParsedFinancialPeriod>,
    pub quarters: Vec<ParsedFinancialPeriod>,
    pub announcements: Vec<ParsedCompanyAnnouncement>,
}

re!(STATS, r#"(?s)<div class="stats_item">\s*<div class="stats_label">(.*?)</div>\s*<div class="stats_value[^"]*">(.*?)</div>"#);
re!(LABEL_TAIL, r"[\^*\s]+$");

fn parse_stats(html: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for c in STATS.captures_iter(html) {
        let label = LABEL_TAIL.replace(&clean(&c[1]), "").trim().to_string();
        if !label.is_empty() {
            out.entry(label).or_insert_with(|| clean(&c[2]));
        }
    }
    out
}

re!(LOW_HIGH, r#"data-low="([^"]*)"\s*data-high="([^"]*)""#);

fn parse_52_week(html: &str) -> (Option<f64>, Option<f64>) {
    let Some(i) = html.find("52-WEEK RANGE") else { return (None, None) };
    let end = (i + 500).min(html.len());
    let window = html.get(i..end).unwrap_or(&html[i..]);
    match LOW_HIGH.captures(window) {
        Some(c) => (num(&c[1]), num(&c[2])),
        None => (None, None),
    }
}

struct HtmlTable {
    columns: Vec<String>,
    rows: HashMap<String, Vec<Option<f64>>>,
}

re!(TABLE, r"(?s)<table.*?</table>");

fn parse_table(html: &str, start: Option<&str>, panel: Option<&str>) -> Option<HtmlTable> {
    let mut scope = html;
    if let Some(m) = start {
        scope = &scope[scope.find(m)?..];
    }
    if let Some(p) = panel {
        let needle = format!(r#"<div class="tabs__panel" data-name="{p}">"#);
        scope = &scope[scope.find(&needle)?..];
    }
    let table = TABLE.find(scope)?.as_str();
    let head = TR_PLAIN.captures(table)?;
    let columns: Vec<String> = TH.captures_iter(&head[1]).map(|c| clean(&c[1])).filter(|c| !c.is_empty()).collect();
    let body = TBODY.captures(table).map(|b| b[1].to_string()).unwrap_or_else(|| table.to_string());
    let mut rows = HashMap::new();
    for row in TR_PLAIN.captures_iter(&body) {
        let cs = cells(&row[1]);
        if cs.len() < 2 {
            continue;
        }
        rows.insert(cs[0].clone(), cs[1..].iter().map(|c| num(c)).collect());
    }
    Some(HtmlTable { columns, rows })
}

re!(P_DESC, r"(?s)BUSINESS DESCRIPTION</div>\s*<p>(.*?)</p>");
re!(P_WEB, r"(?s)WEBSITE</div>\s*<p>\s*<a[^>]*>(.*?)</a>");
re!(P_ADDR, r"(?s)ADDRESS</div>\s*<p>(.*?)</p>");
re!(P_AUD, r"(?s)AUDITOR</div>\s*<p>(.*?)</p>");
re!(P_REG, r"(?s)REGISTRAR</div>\s*<p>(.*?)</p>");
re!(P_FYE, r"(?s)Fiscal Year End</div>\s*<p>(.*?)</p>");
re!(P_PEOPLE, r"(?s)KEY PEOPLE</div>(.*?)</table>");
re!(P_PERSON, r"(?s)<td[^>]*>\s*(?:<strong>)?(.*?)(?:</strong>)?\s*</td>\s*<td[^>]*>(.*?)</td>");
re!(P_PERSON_OLD, r"(?s)<p>(.*?)</p>\s*<span>(.*?)</span>");

fn parse_profile(html: &str) -> ParsedProfile {
    let mut p = ParsedProfile {
        description: first_match(html, &P_DESC),
        website: first_match(html, &P_WEB),
        address: first_match(html, &P_ADDR),
        auditor: first_match(html, &P_AUD),
        registrar: first_match(html, &P_REG),
        fiscal_year_end: first_match(html, &P_FYE),
        people: vec![],
    };
    if let Some(block) = P_PEOPLE.captures(html) {
        p.people = P_PERSON.captures_iter(&block[1]).map(|m| (clean(&m[1]), clean(&m[2]))).collect();
        if p.people.is_empty() {
            p.people = P_PERSON_OLD.captures_iter(&block[1]).map(|m| (clean(&m[1]), clean(&m[2]))).collect();
        }
    }
    p
}

re!(PDF_HREF, r#"(?i)href="(/download/document/[^"]+\.pdf)""#);

fn parse_company_announcements(html: &str) -> Vec<ParsedCompanyAnnouncement> {
    let Some(i) = html.find(r#"id="announcements""#) else { return vec![] };
    let rest = &html[i..];
    let scope = match rest.find(r#"id="financials""#) {
        Some(e) => &rest[..e],
        None => rest,
    };
    let starts: Vec<(usize, String)> = DATA_NAME.captures_iter(scope).map(|c| (c.get(0).map(|m| m.start()).unwrap_or(0), c[1].to_string())).collect();
    let mut out = Vec::new();
    for (k, (start, kind)) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map(|s| s.0).unwrap_or(scope.len());
        let panel = &scope[*start..end];
        let lk = kind.to_lowercase();
        if !lk.contains("result") && !lk.contains("board") && !lk.contains("other") {
            continue;
        }
        for row in TR_PLAIN.captures_iter(panel) {
            let cs = cells(&row[1]);
            if cs.len() < 2 {
                continue;
            }
            if let Some(date) = parse_us_date(&cs[0]) {
                let pdf = PDF_HREF.captures(&row[1]).map(|c| format!("{PSX_BASE}{}", &c[1]));
                out.push(ParsedCompanyAnnouncement { kind: kind.clone(), date, title: cs[1].clone(), doc_url: pdf });
            }
        }
    }
    out
}

re!(QUOTE_DATE, r#"(?s)<div class="quote__date">(.*?)</div>"#);
re!(AS_OF, r"(?i)As of\s+\w{3},\s+(\w{3})\s+(\d{1,2}),\s+(\d{4})\s+(\d{1,2}):(\d{2})\s*(AM|PM)");

/// `^ As of Wed, Nov 4, 2026 10:25 AM` -> "2026-11-04T10:25:00+05:00" (PSX prints PKT, which has no DST).
pub fn parse_quote_as_of(html: &str) -> Option<String> {
    let raw = first_match(html, &QUOTE_DATE)?;
    let m = AS_OF.captures(&raw)?;
    let month = month_of(&m[1])?;
    let mut hour: u32 = m[4].parse::<u32>().ok()? % 12;
    if m[6].eq_ignore_ascii_case("PM") {
        hour += 12;
    }
    Some(format!("{}-{:02}-{:02}T{:02}:{}:00+05:00", &m[3], month, m[2].parse::<u32>().ok()?, hour, &m[5]))
}

re!(NAME_BLOCK, r#"(?s)<div class="quote__name">(.*?)<div class="quote__sector">"#);
re!(NAME_TAG, r#"<div class="tag[^"]*">([^<]+)</div>"#);
re!(NAME_SIMPLE, r#"(?s)<div class="quote__name">(.*?)</div>"#);
re!(MARKER_TAG, r"^X[DBRI]$");
re!(MARKER_END, r"(X[DBRI])$");
re!(SECTOR, r#"(?s)<div class="quote__sector">\s*<span>(.*?)</span>"#);
re!(CLOSE, r#"(?s)<div class="quote__close">(.*?)</div>"#);
re!(CHANGE_V, r#"(?s)<div class="change__value">(.*?)</div>"#);
re!(CHANGE_P, r#"(?s)<div class="change__percent">(.*?)</div>"#);

/// PSX labels the top line by sector: "Sales", banks "Total Income", insurers "Net Premium Revenue".
const REVENUE_LABELS: &[&str] = &["Sales", "Net Sales", "Turnover", "Revenue", "Total Income", "Net Premium Revenue", "Mark-up Earned"];

pub fn parse_company(symbol: &str, html: &str) -> ParsedCompany {
    // The name block carries badges after the name ("...Limited" then WINDING-UP or XD): name before the first one.
    let block = NAME_BLOCK.captures(html).map(|c| c[1].to_string()).unwrap_or_default();
    let tags: Vec<String> = NAME_TAG.captures_iter(&block).map(|m| m[1].trim().to_uppercase()).collect();
    let before = block.split(r#"<div class="tag"#).next().unwrap_or("");
    let flat = clean(before);
    let raw_name = if flat.is_empty() { first_match(html, &NAME_SIMPLE) } else { Some(flat) };
    let marker = tags.iter().find(|t| MARKER_TAG.is_match(t)).cloned().or_else(|| raw_name.as_deref().and_then(|n| MARKER_END.captures(n).map(|c| c[1].to_string())));
    let listing_status = tags.iter().find_map(|t| match t.as_str() {
        "DELISTED" => Some("delisted".to_string()),
        "SUSPENDED" => Some("suspended".to_string()),
        _ => None,
    });
    let market_classification = tags.iter().find_map(|t| match t.as_str() {
        "NON-COMPLIANT" | "DEFAULTER" | "DEFAULTERS" => Some("non-compliant".to_string()),
        "WINDING-UP" | "WINDING UP" => Some("winding-up".to_string()),
        _ => None,
    });
    let name = raw_name.map(|n| MARKER_END.replace(&n, "").trim().to_string());
    let stats = parse_stats(html);
    let st = |k: &str| to_number(stats.get(k).map(|s| s.as_str()));
    let (low52, high52) = parse_52_week(html);
    let fin = |t: Option<HtmlTable>| -> Vec<ParsedFinancialPeriod> {
        let Some(t) = t else { return vec![] };
        let revenue = REVENUE_LABELS.iter().find_map(|l| t.rows.get(*l));
        t.columns
            .iter()
            .enumerate()
            .map(|(i, period)| ParsedFinancialPeriod {
                period: period.clone(),
                revenue: revenue.and_then(|r| r.get(i).copied().flatten()).map(|v| v / 1000.0),
                net_profit: t.rows.get("Profit after Taxation").and_then(|r| r.get(i).copied().flatten()).map(|v| v / 1000.0),
                eps: t.rows.get("EPS").and_then(|r| r.get(i).copied().flatten()),
            })
            .collect()
    };
    ParsedCompany {
        symbol: symbol.to_uppercase(),
        name,
        marker,
        listing_status,
        market_classification,
        sector: first_match(html, &SECTOR),
        price: first_match(html, &CLOSE).and_then(|s| num(&s)),
        change: first_match(html, &CHANGE_V).and_then(|s| num(&s)),
        change_pct: first_match(html, &CHANGE_P).and_then(|s| num(&s.replace(['(', ')'], ""))).map(|p| p / 100.0),
        open: st("Open"),
        high: st("High"),
        low: st("Low"),
        volume: st("Volume"),
        ldcp: st("LDCP"),
        low52,
        high52,
        pe: st("P/E Ratio (TTM)"),
        year_change: pct_ratio(stats.get("1-Year Change").map(|s| s.as_str())),
        ytd_change: pct_ratio(stats.get("YTD Change").map(|s| s.as_str())),
        market_cap: st("Market Cap (000's)").map(|v| v / 1000.0),
        shares: st("Shares"),
        free_float: st("Free Float"),
        face_value: st("Face Value").filter(|v| *v > 0.0 && *v <= 1000.0),
        as_of: parse_quote_as_of(html),
        profile: parse_profile(html),
        annuals: fin(parse_table(html, Some(r#"id="financialTab""#), Some("Annual"))),
        quarters: fin(parse_table(html, Some(r#"id="financialTab""#), Some("Quarterly"))),
        announcements: parse_company_announcements(html),
    }
}

pub fn period_type_from_label(label: &str) -> &'static str {
    let u = label.to_uppercase();
    if u.starts_with('Q') || ["Q1", "Q2", "Q3", "Q4"].iter().any(|q| u.contains(q)) {
        "quarter"
    } else if u.contains("9M") || u.contains("NINE") {
        "nine_month"
    } else if ["H1", "H2", "HALF", "HY"].iter().any(|q| u.contains(q)) {
        "half_year"
    } else if u.len() == 4 && u.chars().all(|c| c.is_ascii_digit()) {
        "annual"
    } else {
        "other"
    }
}

// ---- filing statements (text extracted from a PDF) ----

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StatementUnit {
    Thousands,
    Millions,
    Unknown,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StatementFigures {
    pub equity: Option<f64>,
    pub assets: Option<f64>,
    pub liabilities: Option<f64>,
    pub debt: Option<f64>,
    pub cash: Option<f64>,
    pub operating_cf: Option<f64>,
    pub investing_cf: Option<f64>,
    pub financing_cf: Option<f64>,
    pub capex: Option<f64>,
    pub free_cash_flow: Option<f64>,
    pub source_unit: StatementUnit,
    pub matched_lines: Vec<String>,
}

pub fn detect_unit(text: &str) -> StatementUnit {
    let body = text.to_lowercase().replace(['\u{2018}', '\u{2019}'], "'");
    let th = ["rupees '000", "rupees in thousand", "rs. in '000", "rs in '000", "(rupees in '000", "amounts in thousand", "rupees in '000"].iter().any(|n| body.contains(n));
    let mi = ["rupees in million", "rs. in million", "rs in million", "(rupees in mn", "rupees 'mn"].iter().any(|n| body.contains(n));
    match (th, mi) {
        (true, false) => StatementUnit::Thousands,
        (false, true) => StatementUnit::Millions,
        _ => StatementUnit::Unknown,
    }
}

fn to_millions(u: StatementUnit, v: f64) -> Option<f64> {
    match u {
        StatementUnit::Thousands => Some(v / 1000.0),
        StatementUnit::Millions => Some(v),
        StatementUnit::Unknown => None,
    }
}

fn first_number(rest: &str) -> Option<f64> {
    let (mut buf, mut negative, mut started) = (String::new(), false, false);
    for c in rest.chars() {
        if !started && (c == '(' || c == '-') {
            negative = true;
        } else if c.is_ascii_digit() {
            started = true;
            buf.push(c);
        } else if started && c == ',' {
        } else if started && c == '.' {
            buf.push(c);
        } else if started {
            break;
        } else if c.is_ascii_alphabetic() {
            negative = false;
        }
    }
    if !started {
        return None;
    }
    let v: f64 = buf.parse().ok()?;
    Some(if negative { -v } else { v })
}

fn find_line(text: &str, needles: &[&str]) -> Option<(String, f64)> {
    for needle in needles {
        for line in text.lines() {
            let lower = line.to_lowercase();
            let Some(idx) = lower.find(needle) else { continue };
            let after = (idx + needle.len()).min(line.len());
            if let Some(v) = line.get(after..).and_then(first_number).filter(|v| *v != 0.0) {
                return Some((line.trim().chars().take(90).collect(), v));
            }
        }
    }
    None
}

fn section_subtotal(text: &str, headings: &[&str]) -> Option<(String, f64)> {
    let lines: Vec<&str> = text.lines().collect();
    for heading in headings {
        let Some(start) = lines.iter().position(|l| l.to_lowercase().trim().starts_with(heading)) else { continue };
        let mut last = None;
        for line in lines.iter().skip(start + 1).take(30) {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let alpha: String = t.chars().filter(|c| c.is_ascii_alphabetic()).collect();
            if alpha.len() > 4 && alpha == alpha.to_uppercase() {
                break;
            }
            if t.starts_with(|c: char| c.is_ascii_digit())
                && let Some(v) = first_number(t)
            {
                last = Some((format!("{heading} subtotal: {}", t.chars().take(40).collect::<String>()), v));
            }
        }
        if last.is_some() {
            return last;
        }
    }
    None
}

pub fn parse_statement(text: &str) -> StatementFigures {
    let unit = detect_unit(text);
    let mut matched = Vec::new();
    let mut take = |needles: &[&str]| -> Option<f64> {
        let (line, v) = find_line(text, needles)?;
        let v = to_millions(unit, v)?;
        matched.push(line);
        Some(v)
    };
    let mut equity = take(&["total equity", "total shareholders' equity", "total shareholders equity", "shareholders' equity", "total equity and reserves"]);
    let mut assets = take(&["total assets"]);
    let liabilities = take(&["total liabilities"]);
    let debt = take(&["long term financing", "long-term financing", "long term borrowings", "long-term borrowings", "total borrowings"]);
    let cash = take(&["cash and cash equivalents at the end", "cash and bank balances"]);
    let operating_cf = take(&["net cash generated from operating activities", "net cash from operating activities", "net cash used in operating activities", "cash generated from operations"]);
    let investing_cf = take(&["net cash used in investing activities", "net cash from investing activities"]);
    let financing_cf = take(&["net cash used in financing activities", "net cash from financing activities"]);
    let capex = take(&["capital expenditure", "purchase of property, plant and equipment", "additions to property, plant and equipment"]);
    if equity.is_none()
        && let Some((line, v)) = section_subtotal(text, &["share capital and reserves", "equity"])
        && let Some(v) = to_millions(unit, v)
    {
        equity = Some(v);
        matched.push(line);
    }
    if assets.is_none()
        && let (Some(e), Some(l)) = (equity, liabilities)
    {
        assets = Some(((e + l) * 1000.0).round() / 1000.0);
        matched.push("assets derived as equity + liabilities".into());
    }
    StatementFigures {
        equity,
        assets,
        liabilities,
        debt,
        cash,
        operating_cf,
        investing_cf,
        financing_cf,
        capex,
        free_cash_flow: match (operating_cf, capex) {
            (Some(o), Some(c)) => Some(((o - c.abs()) * 1000.0).round() / 1000.0),
            _ => None,
        },
        source_unit: unit,
        matched_lines: matched,
    }
}

pub fn looks_like_financial_statement(title: &str) -> bool {
    let t = title.to_lowercase();
    let pos = ["financial statement", "financial result", "quarterly report", "half yearly", "half-yearly", "annual report", "accounts", "period ended", "year ended"];
    let neg = ["notice", "book closure", "board meeting", "dividend mandate", "unclaimed"];
    pos.iter().any(|p| t.contains(p)) && !neg.iter().any(|n| t.contains(n))
}

pub fn statement_likelihood(title: &str) -> u8 {
    let t = title.to_lowercase();
    if !looks_like_financial_statement(title) {
        0
    } else if t.contains("transmission") || t.contains("annual report") {
        4
    } else if t.contains("financial statement") || t.contains("accounts") {
        3
    } else if t.contains("quarterly report") || t.contains("half year") || t.contains("half-yearly") {
        2
    } else {
        1
    }
}

pub fn contains_statements(text: &str) -> bool {
    let t = text.to_lowercase();
    ["total liabilities", "total assets", "share capital and reserves", "statement of financial position", "cash flow statement", "statement of cash flows", "operating activities"].iter().filter(|m| t.contains(*m)).count() >= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(to_number(Some("1,463,399")), Some(1463399.0));
        assert_eq!(to_number(Some("(0.74)")), Some(-0.74));
        assert_eq!(to_number(Some("-")), None);
        assert_eq!(to_number(Some("Rs. 12.50")), Some(12.5));
    }

    #[test]
    fn dates() {
        assert_eq!(parse_us_date("July 29, 2026 3:23 PM").as_deref(), Some("2026-07-29"));
        assert_eq!(parse_dmy_date("11/08/2026").as_deref(), Some("2026-08-11"));
        assert_eq!(parse_quote_as_of(r#"<div class="quote__date">^ As of Wed, Nov 4, 2026 10:25 PM</div>"#).as_deref(), Some("2026-11-04T22:25:00+05:00"));
        // A closure 4 months before the announcement is a year typo; a few days before is real.
        assert_eq!(repair_closure_dates(Some("2025-06-01".into()), None, Some("2025-10-20")).2, true);
        assert_eq!(repair_closure_dates(Some("2025-10-18".into()), Some("2025-10-24".into()), Some("2025-10-20")).2, false);
    }

    #[test]
    fn payouts() {
        let c = parse_payout_components("80%(ii) (D) - 10% (B)");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].kind, "dividend");
        assert_eq!(c[0].percent, Some(80.0));
        assert_eq!(c[1].kind, "bonus");
        assert_eq!(parse_payout_components("Rs. 8.25 (D)")[0].rupees, Some(8.25));
        assert_eq!(slugify("Oil & Gas Marketing"), "oil-gas-marketing");
        assert_eq!(period_type_from_label("2025"), "annual");
        assert_eq!(period_type_from_label("Q1 2026"), "quarter");
    }

    #[test]
    fn status_badges() {
        let html_wu = r#"<div class="quote__name">Crescent Jute Products Limited<div class="tag tag--skim tag--def">WINDING-UP</div><div class="quote__sector">JUTE</div>"#;
        let wu = parse_company("CJPL", html_wu);
        assert_eq!(wu.listing_status, None);
        assert_eq!(wu.market_classification.as_deref(), Some("winding-up"));
        let html_nc = r#"<div class="quote__name">Suhail Jute Mills Limited<div class="tag tag--skim tag--def">NON-COMPLIANT</div><div class="quote__sector">JUTE</div>"#;
        let nc = parse_company("SUHJ", html_nc);
        assert_eq!(nc.listing_status, None);
        assert_eq!(nc.market_classification.as_deref(), Some("non-compliant"));
        let html_su = r#"<div class="quote__name">Some Co<div class="tag">SUSPENDED</div><div class="quote__sector">TEXTILE</div>"#;
        assert_eq!(parse_company("TEST", html_su).listing_status.as_deref(), Some("suspended"));
    }
}

#[cfg(test)]
mod live_pages {
    use super::*;

    /// Saved PSX pages (tests/psx): the parser against the real markup.
    #[test]
    fn company_and_index_pages() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/psx/");
        if let Ok(html) = std::fs::read_to_string(format!("{dir}engro.html")) {
            let c = parse_company("ENGRO", &html);
            println!("ENGRO name={:?} sector={:?} price={:?} chg%={:?} vol={:?} pe={:?} mcap={:?} 52w={:?}-{:?} asOf={:?} people={} annuals={} quarters={} anns={}",
                c.name, c.sector, c.price, c.change_pct, c.volume, c.pe, c.market_cap, c.low52, c.high52, c.as_of, c.profile.people.len(), c.annuals.len(), c.quarters.len(), c.announcements.len());
            println!("  annual {:?}", c.annuals.first());
            assert!(c.price.is_some() && c.name.is_some());
        }
        if let Ok(html) = std::fs::read_to_string(format!("{dir}mebl.html")) {
            let c = parse_company("MEBL", &html);
            println!("MEBL revenue {:?}", c.annuals.first());
        }
        if let Ok(html) = std::fs::read_to_string(format!("{dir}kse100.html")) {
            let m = parse_index_members(&html);
            println!("KSE100 members {} first {:?}", m.len(), m.first());
            assert!(m.len() >= 90);
        }
    }
}

/// One row of PSX's /screener page: every listed share's current price and the day's change, on one page.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenerQuote {
    pub symbol: String,
    pub price: f64,
    /// Percent, e.g. -0.757 for -0.757%.
    pub change_pct: Option<f64>,
    /// Rupees.
    pub market_cap: Option<f64>,
}

/// Rows of dps.psx.com.pk/screener. Columns: symbol, sector code, indices, market cap, price, change %, ...;
/// numbers are read from each cell's data-order attribute (the exact value), not the shortened text.
pub fn parse_psx_screener(html: &str) -> Vec<ScreenerQuote> {
    let attr = |cell: &str| -> Option<f64> {
        let v = cell.split_once("data-order=\"")?.1.split_once('"')?.0.trim();
        v.parse::<f64>().ok().filter(|x| x.is_finite())
    };
    let mut out = Vec::new();
    for row in html.split("<tr>").skip(1) {
        let row = row.split("</tr>").next().unwrap_or("");
        let cells: Vec<&str> = row.split("<td").skip(1).collect();
        if cells.len() < 6 {
            continue;
        }
        let Some(symbol) = cells[0].split_once("data-order=\"").and_then(|(_, r)| r.split_once('"')).map(|(s, _)| s.trim().to_uppercase()) else { continue };
        if symbol.is_empty() || symbol.len() > 16 || !symbol.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
            continue;
        }
        let Some(price) = attr(cells[4]).filter(|p| *p > 0.0) else { continue };
        out.push(ScreenerQuote { symbol, price, change_pct: attr(cells[5]), market_cap: attr(cells[3]).filter(|m| *m > 0.0) });
    }
    out
}

#[cfg(test)]
mod screener_tests {
    #[test]
    fn reads_price_and_change_from_data_order() {
        let html = r#"<table><tr><th>SYMBOL</th></tr><tr><td data-order="LCI"><a class="tbl__symbol" href="/company/LCI"><strong>LCI</strong></a></td><td>0805</td><td>ALLSHR,KSE100</td><td class="right" data-order="83136998857.5" data-filter="83136998857.5">83.1B</td><td class="right" data-order="180.03" data-filter="180.03">180.03</td><td class="right change__text--pos" data-order="0.011000000000000001"><i class="icon-up-dir"></i> 0.01%</td><td class="right" data-order="-38.6">-38.63%</td></tr><tr><td data-order="ZERO"></td><td></td><td></td><td data-order=""></td><td data-order="0">0</td><td data-order="">-</td></tr></table>"#;
        let v = super::parse_psx_screener(html);
        assert_eq!(v.len(), 1, "zero price rows are skipped");
        assert_eq!(v[0].symbol, "LCI");
        assert_eq!(v[0].price, 180.03);
        assert!((v[0].change_pct.unwrap() - 0.011).abs() < 1e-9);
        assert_eq!(v[0].market_cap, Some(83136998857.5));
    }
}

#[cfg(test)]
mod bare_percent_tests {
    #[test]
    fn a_missing_percent_sign_still_reads_as_percent() {
        let c = super::parse_payout_components("80(ii) (D)");
        assert_eq!(c[0].percent, Some(80.0));
        assert_eq!(c[0].interim.as_deref(), Some("ii"));
        assert_eq!(c[0].kind, "dividend");
        assert_eq!(super::parse_payout_components("75%(i) (D)")[0].percent, Some(75.0));
        assert_eq!(super::parse_payout_components("Rs.8(ii) (D)")[0].percent, None);
        assert_eq!(super::parse_payout_components("Rs.8(ii) (D)")[0].rupees, Some(8.0));
    }
}

// "NOTICES OF BOOK CLOSURE FOR THE ENTITLEMENT OF 80% INTERIM CASH DIVIDEND ..." and similar notice titles.
re!(TITLE_DIVIDEND, r"(?i)(?:book\s+closure|entitlement).*?(\d+(?:\.\d+)?)\s*%\s*(?:\(\s*[ivx]+\s*\)\s*)?(interim|final|special)?\s*cash\s+dividend");

/// A cash dividend read from an announcement title (book closure or entitlement notices): percent of face value,
/// the period ("interim" / "final" / none) and whether it is special. None for anything else (bonus, rights, results).
pub fn dividend_from_title(title: &str) -> Option<(f64, Option<&'static str>, bool)> {
    let c = TITLE_DIVIDEND.captures(title)?;
    let pct = c[1].parse::<f64>().ok().filter(|p| *p > 0.0 && *p <= 5000.0)?;
    let kind = c.get(2).map(|m| m.as_str().to_lowercase());
    let period = match kind.as_deref() {
        Some("interim") => Some("interim"),
        Some("final") => Some("final"),
        _ => None,
    };
    Some((pct, period, kind.as_deref() == Some("special")))
}

#[cfg(test)]
mod title_dividend_tests {
    #[test]
    fn reads_book_closure_notices() {
        assert_eq!(super::dividend_from_title("NOTICES OF BOOK CLOSURE FOR THE ENTITLEMENT OF 80% INTERIM CASH DIVIDEND FOR SHAREHOLDERS OF MEEZAN BANK"), Some((80.0, Some("interim"), false)));
        assert_eq!(super::dividend_from_title("Book Closure for Entitlement of 262.5% Final Cash Dividend"), Some((262.5, Some("final"), false)));
        assert_eq!(super::dividend_from_title("Book closure for 25% (ii) interim cash dividend"), Some((25.0, Some("interim"), false)));
        assert_eq!(super::dividend_from_title("CREDIT OF INTERIM CASH DIVIDEND OF MEEZAN BANK LIMITED"), None);
        assert_eq!(super::dividend_from_title("Book closure for 10% bonus shares"), None);
        assert_eq!(super::dividend_from_title("FINANCIAL RESULTS FOR THE QUARTER ENDED SEPTEMBER 30, 2026"), None);
    }
}

