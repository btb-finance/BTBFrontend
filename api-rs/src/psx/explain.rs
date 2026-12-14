//! Plain-language readings of the numbers, plus the daily market wrap helpers.
//! Ported from PSX Lens lib/explain.ts and lib/wrap.ts. Every sentence is built only
//! from figures passed in; nothing is guessed or forecast.

use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

// ---------- number formatting helpers (JavaScript semantics) ----------

/// JavaScript Math.round: halves round toward positive infinity.
fn jsr(x: f64) -> f64 {
    (x + 0.5).floor()
}
fn r2(v: f64) -> f64 {
    jsr(v * 100.0) / 100.0
}

/// Number.prototype.toFixed, without a negative zero.
fn fixed(v: f64, dp: usize) -> String {
    let s = format!("{:.*}", dp, v);
    if s.starts_with('-') && s[1..].chars().all(|c| c == '0' || c == '.') {
        s[1..].to_string()
    } else {
        s
    }
}

fn group_digits(int_part: &str) -> String {
    let n = int_part.len();
    let mut out = String::new();
    for (i, c) in int_part.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// toLocaleString("en-US", { minimumFractionDigits, maximumFractionDigits }).
fn locale(v: f64, min_frac: usize, max_frac: usize) -> String {
    if !v.is_finite() {
        return "NaN".to_string();
    }
    let s = format!("{:.*}", max_frac, v.abs());
    let (ip, fp) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (s.clone(), String::new()),
    };
    let mut fp = fp;
    while fp.len() > min_frac && fp.ends_with('0') {
        fp.pop();
    }
    let neg = v < 0.0 && (ip.chars().any(|c| c != '0') || fp.chars().any(|c| c != '0'));
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.push_str(&group_digits(&ip));
    if !fp.is_empty() {
        out.push('.');
        out.push_str(&fp);
    }
    out
}

/// Default toLocaleString("en-US") for a number: up to 3 fraction digits.
fn locale_num(v: f64) -> String {
    locale(v, 0, 3)
}

/// String(number) for display: whole numbers without a decimal point.
fn js_str(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e21 { format!("{}", v as i64) } else { format!("{}", v) }
}

fn rs(v: f64) -> String {
    format!("Rs {}", locale(v.abs().round(), 0, 0))
}
fn pct(v: f64, dp: usize) -> String {
    format!("{}%", fixed(v.abs(), dp))
}
fn title_case(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut out = String::new();
    let mut prev_word = false;
    for c in lower.chars() {
        let is_word = c.is_alphanumeric() || c == '_';
        if is_word && !prev_word {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        prev_word = is_word;
    }
    out
}

// ---------- per100 and sectors ----------

pub struct Part {
    pub key: String,
    pub label: String,
    pub count: f64,
}

fn p(key: &str, label: &str, count: f64) -> Part {
    Part { key: key.into(), label: label.into(), count }
}

/// Whole numbers out of 100 that add up to exactly 100 (largest remainder).
/// Returns a JSON array of { key, label, n }.
pub fn per100(parts: &[Part]) -> Value {
    let total: f64 = parts.iter().map(|x| x.count).sum();
    let mk = |ns: Vec<f64>| -> Value {
        Value::Array(
            parts
                .iter()
                .zip(ns)
                .map(|(x, n)| json!({"key": x.key, "label": x.label, "n": n as i64}))
                .collect(),
        )
    };
    if total <= 0.0 {
        return mk(vec![0.0; parts.len()]);
    }
    let raw: Vec<f64> = parts.iter().map(|x| x.count / total * 100.0).collect();
    let mut out: Vec<f64> = raw.iter().map(|r| r.floor()).collect();
    let mut left = 100.0 - out.iter().sum::<f64>();
    let mut order: Vec<(f64, usize)> = raw.iter().enumerate().map(|(i, r)| (r - r.floor(), i)).collect();
    order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, i) in order {
        if left <= 0.0 {
            break;
        }
        out[i] += 1.0;
        left -= 1.0;
    }
    mk(out)
}

const PLAIN_SECTOR: &[(&str, &str)] = &[
    ("INV. BANKS / INV. COS. / SECURITIES COS.", "Brokers and investment firms"),
    ("SUGAR & ALLIED INDUSTRIES", "Sugar makers"),
    ("TEXTILE SPINNING", "Textiles (spinning)"),
    ("SYNTHETIC & RAYON", "Synthetic fibre makers"),
    ("COMMERCIAL BANKS", "Banks"),
    ("PHARMACEUTICALS", "Medicine makers"),
    ("PAPER, BOARD & PACKAGING", "Paper and packaging"),
    ("EXCHANGE TRADED FUNDS", "Index funds (ETFs)"),
    ("CEMENT", "Cement"),
    ("TEXTILE COMPOSITE", "Textiles (spinning to cloth)"),
    ("ENGINEERING", "Steel and engineering"),
    ("INSURANCE", "Insurance"),
    ("AUTOMOBILE PARTS & ACCESSORIES", "Car parts"),
    ("FERTILIZER", "Fertiliser"),
    ("AUTOMOBILE ASSEMBLER", "Car and motorbike makers"),
    ("TECHNOLOGY & COMMUNICATION", "Technology and telecom"),
    ("MISCELLANEOUS", "Other companies"),
    ("POWER GENERATION & DISTRIBUTION", "Power companies"),
    ("OIL & GAS MARKETING COMPANIES", "Fuel sellers (oil marketing)"),
    ("CHEMICAL", "Chemicals"),
    ("FOOD & PERSONAL CARE PRODUCTS", "Food and household goods"),
    ("TEXTILE WEAVING", "Textiles (weaving)"),
    ("JUTE", "Jute"),
    ("REFINERY", "Oil refineries"),
    ("LEATHER & TANNERIES", "Leather"),
    ("MODARABAS", "Modarabas (Islamic finance firms)"),
    ("GLASS & CERAMICS", "Glass and ceramics"),
    ("TRANSPORT", "Transport"),
    ("WOOLLEN", "Wool"),
    ("PROPERTY", "Property"),
    ("CABLE & ELECTRICAL GOODS", "Cables and electrical goods"),
    ("LEASING COMPANIES", "Leasing firms"),
    ("REAL ESTATE INVESTMENT TRUST", "Property trusts (REITs)"),
    ("CLOSE - END MUTUAL FUND", "Closed-end funds"),
    ("APPAREL", "Clothing makers"),
    ("TOBACCO", "Tobacco"),
    ("OIL & GAS EXPLORATION COMPANIES", "Oil and gas producers"),
    ("VANASPATI & ALLIED INDUSTRIES", "Cooking oil makers"),
];

/// A sector in everyday words; PSX's own name in title case when we have no plain one.
pub fn plain_sector(name: Option<&str>) -> Option<String> {
    let name = name.filter(|n| !n.is_empty())?;
    let key = name.trim().to_uppercase();
    Some(
        PLAIN_SECTOR
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.to_string())
            .unwrap_or_else(|| title_case(name)),
    )
}

// ---------- market ----------

pub struct KseIn {
    pub value: Option<f64>,
    pub change_pct: Option<f64>,
}

pub struct SectorTone {
    pub sector: String,
    pub median_change_pct: Option<f64>,
    pub company_count: Option<i64>,
}

pub struct MarketInput<'a> {
    pub kse: Option<KseIn>,
    pub advancing: i64,
    pub declining: i64,
    pub unchanged: i64,
    pub untraded: i64,
    pub sector_tone: &'a [SectorTone],
}

fn industry(s: &SectorTone) -> Value {
    json!({
        "sector": s.sector,
        "plain_name": plain_sector(Some(&s.sector)),
        "median_change_pct": s.median_change_pct,
        "company_count": s.company_count,
    })
}

/// The day in one line, out of every 100 shares, and the industries at each end.
/// Returns { mood, headline, sentence, per_100, industries: { best, worst } }.
pub fn explain_market(x: &MarketInput) -> Value {
    let k = x.kse.as_ref().and_then(|k| k.change_pct);
    let headline = match k {
        None => "Here is how the last session went.",
        Some(k) if k >= 1.5 => "Prices jumped.",
        Some(k) if k >= 0.4 => "Prices rose.",
        Some(k) if k > 0.1 => "Prices edged up.",
        Some(k) if k >= -0.1 => "Prices barely moved.",
        Some(k) if k > -0.4 => "Prices edged down.",
        Some(k) if k > -1.5 => "Prices slipped.",
        _ => "Prices fell sharply.",
    };

    let mut parts: Vec<String> = vec![];
    if let Some(k) = k {
        let level = match x.kse.as_ref().and_then(|k| k.value) {
            Some(v) => format!(" to {}", locale(jsr(v), 0, 0)),
            None => String::new(),
        };
        parts.push(if k == 0.0 {
            format!("The KSE-100 closed unchanged{}.", level)
        } else {
            format!("The KSE-100 {} {}{}.", if k > 0.0 { "rose" } else { "fell" }, pct(k, 2), level)
        });
    }
    let moved = x.advancing + x.declining;
    if moved > 0 {
        let down = x.declining as f64 / moved as f64;
        let lead = if down > 0.65 {
            "Most companies that traded lost value"
        } else if down > 0.53 {
            "Slightly more companies lost value than gained it"
        } else if down >= 0.47 {
            "Gainers and losers were about even"
        } else if down >= 0.35 {
            "Slightly more companies gained value than lost it"
        } else {
            "Most companies that traded gained value"
        };
        parts.push(format!("{}: {} down, {} up.", lead, x.declining, x.advancing));
    }
    let tone: Vec<&SectorTone> = x.sector_tone.iter().filter(|s| s.median_change_pct.is_some()).collect();
    let n = tone.len();
    let best_idx: Vec<usize> = (0..n.min(3)).collect();
    let mut worst_idx: Vec<usize> = (n.saturating_sub(3)..n).collect();
    worst_idx.reverse();
    if n >= 2 {
        let b = tone[best_idx[0]];
        let w = tone[worst_idx[0]];
        if b.median_change_pct.unwrap() > 0.0 && w.median_change_pct.unwrap() < 0.0 {
            parts.push(format!(
                "{} had the best day; {} the worst.",
                plain_sector(Some(&b.sector)).unwrap_or_default(),
                plain_sector(Some(&w.sector)).unwrap_or_default().to_lowercase()
            ));
        }
    }

    let score = if moved > 0 { Some(jsr(x.advancing as f64 / moved as f64 * 100.0)) } else { None };
    let mood = score.map(|s| {
        let label = if s < 30.0 {
            "Selling hard"
        } else if s < 45.0 {
            "Mostly selling"
        } else if s <= 55.0 {
            "Mixed"
        } else if s <= 70.0 {
            "Mostly buying"
        } else {
            "Buying hard"
        };
        json!({"score": s as i64, "label": label})
    });
    let worst_final: Vec<usize> = if n >= 6 {
        worst_idx
    } else {
        worst_idx.into_iter().filter(|i| !best_idx.contains(i)).collect()
    };
    json!({
        "mood": mood,
        "headline": headline,
        "sentence": parts.join(" "),
        "per_100": per100(&[
            p("rose", "rose", x.advancing as f64),
            p("fell", "fell", x.declining as f64),
            p("unchanged", "traded, no change", x.unchanged as f64),
            p("untraded", "did not trade", x.untraded as f64),
        ]),
        "industries": {
            "best": best_idx.iter().map(|&i| industry(tone[i])).collect::<Vec<_>>(),
            "worst": worst_final.iter().map(|&i| industry(tone[i])).collect::<Vec<_>>(),
        },
    })
}

// ---------- portfolio ----------

pub struct AllocationIn {
    pub name: String,
    pub weight: f64,
}

pub struct HoldingIn {
    pub symbol: String,
    pub name: Option<String>,
    pub market_value: Option<f64>,
    pub unrealized_pct: Option<f64>,
    pub day_rupees: Option<f64>,
}

pub struct PortfolioInput<'a> {
    pub cost_basis: f64,
    pub market_value: f64,
    pub unrealized_pnl: f64,
    pub realized_pnl: f64,
    pub dividend_income: f64,
    pub dividends_due: f64,
    pub total_pnl_with_dividends_due: f64,
    pub allocation: &'a [AllocationIn],
    pub holdings: &'a [HoldingIn],
    pub day_pnl: Option<f64>,
    pub day_pnl_pct: Option<f64>,
}

const MINUS: &str = "\u{2212}";

/// A portfolio in plain words: where it stands counting dividends, and what to watch.
/// Returns None when nothing was put in. Fields: headline, sentence, day, concentration, best, worst, left_out_small.
pub fn explain_portfolio(s: &PortfolioInput) -> Option<Value> {
    if !(s.cost_basis > 0.0) {
        return None;
    }
    let u = s.unrealized_pnl;
    let pc = u / s.cost_basis * 100.0;
    let mood = if pc.abs() < 1.0 {
        "Roughly flat"
    } else if pc > 0.0 {
        "Up"
    } else {
        "Down"
    };
    let headline = format!("{}: {} {} on {} put in.", mood, if u >= 0.0 { "up" } else { "down" }, rs(u), rs(s.cost_basis));

    let mut parts = vec![format!("That is {}{} on prices alone.", if pc >= 0.0 { "+" } else { MINUS }, pct(pc, 2))];
    let mut extras: Vec<String> = vec![];
    if s.realized_pnl != 0.0 {
        extras.push(format!("{} {} on shares already sold", rs(s.realized_pnl), if s.realized_pnl > 0.0 { "made" } else { "lost" }));
    }
    if s.dividend_income > 0.0 {
        extras.push(format!("{} in dividends received", rs(s.dividend_income)));
    }
    if s.dividends_due > 0.0 {
        extras.push(format!("{} in dividends due", rs(s.dividends_due)));
    }
    let t = s.total_pnl_with_dividends_due;
    if !extras.is_empty() {
        parts.push(format!(
            "Counting {}, you are {} {} what you put in.",
            extras.join(", "),
            rs(t),
            if t >= 0.0 { "above" } else { "below" }
        ));
    }

    let concentration = s.allocation.first().filter(|t| t.weight >= 0.25).map(|top| {
        let w = jsr(top.weight * 100.0) as i64;
        json!({
            "symbol": top.name,
            "weight_pct": w,
            "note": format!("{} is {}% of everything you hold. When it moves, your whole portfolio moves with it.", top.name, w),
        })
    });

    // Ranking a holding worth a few rupees says nothing about the portfolio.
    let floor = s.market_value * 0.01;
    let ranked: Vec<&HoldingIn> = s
        .holdings
        .iter()
        .filter(|h| h.unrealized_pct.is_some() && h.market_value.unwrap_or(0.0) >= floor)
        .collect();
    let small: Vec<&str> = s
        .holdings
        .iter()
        .filter(|h| h.unrealized_pct.is_some() && h.market_value.unwrap_or(0.0) < floor)
        .map(|h| h.symbol.as_str())
        .collect();
    let mut by_pct = ranked.clone();
    by_pct.sort_by(|a, b| {
        b.unrealized_pct.unwrap().partial_cmp(&a.unrealized_pct.unwrap()).unwrap_or(std::cmp::Ordering::Equal)
    });
    let pick = |h: &&HoldingIn| json!({"symbol": h.symbol, "name": h.name, "unrealized_pct": r2(h.unrealized_pct.unwrap())});

    let mut day = Value::Null;
    if let Some(d) = s.day_pnl {
        let mut movers: Vec<(String, f64)> = s
            .holdings
            .iter()
            .filter(|h| h.day_rupees.is_some_and(|r| r != 0.0))
            .map(|h| (h.symbol.clone(), jsr(h.day_rupees.unwrap())))
            .collect();
        movers.sort_by(|a, b| b.1.abs().partial_cmp(&a.1.abs()).unwrap_or(std::cmp::Ordering::Equal));
        let lead = movers.first();
        let share = match lead {
            Some(l) if d != 0.0 => l.1 / d,
            _ => 0.0,
        };
        let mut parts2 = vec![if d == 0.0 {
            "Your portfolio did not move in the last session.".to_string()
        } else {
            format!("You {} {} in the last session.", if d > 0.0 { "gained" } else { "lost" }, rs(d))
        }];
        if let Some(l) = lead
            && d != 0.0
            && l.1.signum() == d.signum()
            && l.1 != 0.0
            && share >= 0.5
        {
            parts2.push(format!("{} was {} of it.", l.0, if share >= 0.9 { "nearly all" } else { "more than half" }));
        }
        if let Some(dp) = s.day_pnl_pct {
            parts2.push(format!("That is {}{} for the day.", if dp >= 0.0 { "+" } else { MINUS }, pct(dp, 2)));
        }
        day = json!({
            "sentence": parts2.join(" "),
            "movers": movers.iter().take(8).map(|m| json!({"symbol": m.0, "rupees": m.1 as i64})).collect::<Vec<_>>(),
        });
    }

    let best: Vec<Value> = by_pct.iter().filter(|h| h.unrealized_pct.unwrap() > 0.0).take(3).map(pick).collect();
    let worst: Vec<Value> = by_pct.iter().filter(|h| h.unrealized_pct.unwrap() < 0.0).rev().take(3).map(pick).collect();
    Some(json!({
        "headline": headline,
        "sentence": parts.join(" "),
        "day": day,
        "concentration": concentration,
        "best": best,
        "worst": worst,
        "left_out_small": small,
    }))
}

/// A figure worth a second look before anyone acts on it: a trailing yield over 25%
/// or a P/E under 1 or over 200. The figure stays; the flag says why to check it.
pub fn value_flags(dividend_yield: Option<f64>, pe: Option<f64>) -> Vec<&'static str> {
    let mut flags = vec![];
    if dividend_yield.is_some_and(|y| y > 25.0) {
        flags.push("yield_over_25pct_check_history");
    }
    if pe.is_some_and(|p| p > 0.0 && p < 1.0) {
        flags.push("pe_under_1_check_earnings");
    }
    if pe.is_some_and(|p| p > 200.0) {
        flags.push("pe_over_200_check_earnings");
    }
    flags
}

// ---------- stock ----------

pub struct EpsYear {
    pub label: String,
    pub eps: f64,
}

pub struct Payout {
    pub ex_date: String,
    pub dps: f64,
}

pub struct StockInput<'a> {
    pub name: &'a str,
    pub sector: Option<&'a str>,
    pub price: Option<f64>,
    pub eps: Option<f64>,
    pub sector_pe: Option<f64>,
    pub dps12m: Option<f64>,
    pub sector_yield_pct: Option<f64>,
    pub payouts: &'a [Payout],
    pub dividends_through: Option<&'a str>,
    pub annual_eps: &'a [EpsYear],
    pub low: Option<f64>,
    pub high: Option<f64>,
    pub yr1_pct: Option<f64>,
}

/// A stock in four plain answers: is it expensive, does it pay, is it earning more, where is the price.
/// Returns { expensive, pays, earning, price }.
pub fn explain_stock(x: &StockInput) -> Value {
    let peers = plain_sector(x.sector).unwrap_or_else(|| "companies in its industry".to_string()).to_lowercase();
    let re = Regex::new(r"(?i)\s+(Company\s+)?(Limited|Ltd\.?)$").unwrap();
    let short = re.replace(x.name, "").to_string();

    // Is it expensive?
    let pe = match (x.price, x.eps) {
        (Some(p), Some(e)) if e > 0.0 => Some(p / e),
        _ => None,
    };
    let diff = match (pe, x.sector_pe) {
        (Some(p), Some(s)) if s > 0.0 => Some((p / s - 1.0) * 100.0),
        _ => None,
    };
    let expensive_answer = match (pe, diff) {
        (None, _) => {
            if x.eps.is_some_and(|e| e <= 0.0) {
                "Can't say on profit: it made a loss over the last 12 months.".to_string()
            } else {
                "Can't say: we hold no profit figures for it.".to_string()
            }
        }
        (Some(pe), None) => format!("You pay Rs {} for each Rs 1 of yearly profit.", fixed(pe, 2)),
        (Some(_), Some(d)) => if d >= 35.0 {
            format!("Much pricier than other {}.", peers)
        } else if d >= 10.0 {
            format!("A little pricier than other {}.", peers)
        } else if d > -10.0 {
            format!("About the same as other {}.", peers)
        } else if d > -35.0 {
            format!("A little cheaper than other {}.", peers)
        } else {
            format!("Much cheaper than other {}.", peers)
        },
    };
    let expensive = json!({
        "question": "Is it expensive?",
        "answer": expensive_answer,
        "pe": pe.map(r2),
        "sector_pe": x.sector_pe.map(r2),
        "diff_pct": diff.map(|d| jsr(d) as i64),
        "note": match pe {
            None => "Price for each Rs 1 of yearly profit (P/E) needs a profit to divide by.".to_string(),
            Some(_) => format!(
                "Rupees you pay for each Rs 1 of yearly profit (P/E, last 12 months).{}",
                match diff {
                    Some(d) => format!(" {} is about {}% {} its industry.", short, jsr(d).abs() as i64, if d >= 0.0 { "above" } else { "below" }),
                    None => String::new(),
                }
            ),
        },
    });

    // Does it pay me?
    let y = match (x.dps12m, x.price) {
        (Some(d), Some(p)) if p != 0.0 => Some(d / p * 100.0),
        _ => None,
    };
    let y_pos = y.is_some_and(|v| v > 0.0);
    let pays_answer = if y_pos {
        format!("Yes: about Rs {} a year for every Rs 100 you own.", fixed(y.unwrap(), 2))
    } else {
        "No cash dividend in our records for the last 12 months.".to_string()
    };
    let note_parts: Vec<String> = vec![
        if y_pos {
            format!("Rs {} per share over the last 12 months, a {}% yield at today's price.", js_str(x.dps12m.unwrap()), fixed(y.unwrap(), 1))
        } else {
            String::new()
        },
        match x.sector_yield_pct {
            Some(s) => format!("Typical {}: {}%.", peers.strip_prefix("other ").unwrap_or(&peers), fixed(s, 1)),
            None => String::new(),
        },
        if y.is_some_and(|v| v > 25.0) { "That is unusually high and likely includes a one-off payout.".to_string() } else { String::new() },
        match x.dividends_through {
            Some(t) if !t.is_empty() => format!("Dividend records run to {}; newer payouts are missing.", t),
            _ => String::new(),
        },
    ];
    let pays = json!({
        "question": "Does it pay me?",
        "answer": pays_answer,
        "dps_12m": x.dps12m,
        "yield_pct": y.map(r2),
        "sector_yield_pct": x.sector_yield_pct.map(r2),
        "payouts": x.payouts.iter().map(|p| json!({"ex_date": p.ex_date, "dps": p.dps})).collect::<Vec<_>>(),
        "note": note_parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "),
    });

    // Is it earning more?
    let eps: &[EpsYear] = &x.annual_eps[x.annual_eps.len().saturating_sub(4)..];
    let mut earning_answer = "Not enough yearly results on record to say.".to_string();
    let last = eps.last();
    let prev = if eps.len() >= 2 { Some(&eps[eps.len() - 2]) } else { None };
    if let Some(l) = last
        && l.eps < 0.0
    {
        earning_answer = "It made a loss last year.".to_string();
    } else if let (Some(l), Some(pv)) = (last, prev)
        && pv.eps > 0.0
    {
        let g = (l.eps / pv.eps - 1.0) * 100.0;
        let mut m = 0usize;
        for i in 0..eps.len() - 1 {
            if eps[i].eps > eps[m].eps {
                m = i;
            }
        }
        let head = if g >= 5.0 {
            format!("Up {}% last year", jsr(g) as i64)
        } else if g <= -5.0 {
            format!("Down {}% last year", jsr(g.abs()) as i64)
        } else {
            "About the same as the year before".to_string()
        };
        let tail = if eps[m].eps > l.eps && m != eps.len() - 2 { format!(", but still below {}.", eps[m].label) } else { ".".to_string() };
        earning_answer = head + &tail;
    }
    let earning = json!({
        "question": "Is it earning more?",
        "answer": earning_answer,
        "eps": eps.iter().map(|e| json!({"label": e.label, "eps": e.eps})).collect::<Vec<_>>(),
        "note": "Profit per share each financial year, in rupees.",
    });

    // Where's the price?
    let pos = match (x.price, x.low, x.high) {
        (Some(p), Some(l), Some(h)) if h > l => Some((p - l) / (h - l) * 100.0),
        _ => None,
    };
    let price_answer = match pos {
        None => "Not enough history for a one-year range.",
        Some(p) if p >= 66.0 => "Closer to its 1-year high than its low.",
        Some(p) if p <= 33.0 => "Closer to its 1-year low than its high.",
        _ => "About midway between its 1-year low and high.",
    };
    let price = json!({
        "question": "Where's the price?",
        "answer": price_answer,
        "low": x.low,
        "high": x.high,
        "price": x.price,
        "position_pct": pos.map(|p| jsr(p) as i64),
        "note": format!(
            "Price range over the last 12 months.{}",
            match x.yr1_pct {
                Some(v) => format!(" Over the past year the price is {} {}%.", if v >= 0.0 { "up" } else { "down" }, fixed(v.abs(), 1)),
                None => String::new(),
            }
        ),
    });

    json!({ "expensive": expensive, "pays": pays, "earning": earning, "price": price })
}

/// One line on why a company shows up in a screen: what it pays, what it costs, where its price sits.
pub fn why_row(dividend_yield: Option<f64>, pe: Option<f64>, pe_status: Option<&str>, pos_52w_pct: Option<f64>, flags: &[String]) -> String {
    let a = match dividend_yield {
        None => "No dividend on record",
        Some(y) if y <= 0.0 => "No dividend on record",
        Some(y) if y >= 10.0 => "Pays a lot in dividends",
        _ => "Pays a dividend",
    };
    let b = match pe {
        None => if pe_status == Some("loss") { "made a loss, so no P/E".to_string() } else { "no profit figures for a P/E".to_string() },
        Some(v) if v <= 0.0 => if pe_status == Some("loss") { "made a loss, so no P/E".to_string() } else { "no profit figures for a P/E".to_string() },
        Some(v) if v > 100.0 => "profit too small for P/E to mean much".to_string(),
        Some(v) if v < 6.0 => "very cheap for its profit".to_string(),
        Some(v) if v < 10.0 => "cheaper than 10\u{d7} its profit".to_string(),
        Some(v) => format!("priced at {}\u{d7} its profit", jsr(v) as i64),
    };
    let c = match pos_52w_pct {
        None => "",
        Some(v) if v <= 25.0 => " Near its 1-year low.",
        Some(v) if v >= 75.0 => " Near its 1-year high.",
        _ => "",
    };
    let d = if flags.iter().any(|f| f.starts_with("yield")) { " The yield likely includes a one-off payout." } else { "" };
    format!("{}; {}.{}{}", a, b, c, d)
}

// ---------- duel ----------

#[derive(Default)]
pub struct Annual {
    pub period: Option<String>,
    pub label: Option<String>,
    pub period_label: Option<String>,
    pub eps: Option<f64>,
}

pub struct DuelSide {
    pub symbol: String,
    pub name: Option<String>,
    pub sector_name: Option<String>,
    pub metrics: HashMap<String, Option<f64>>,
    pub annuals: Vec<Annual>,
}

struct Round {
    key: &'static str,
    group: &'static str,
    label: &'static str,
    explain: &'static str,
    a: Option<f64>,
    b: Option<f64>,
    unit: &'static str,
    winner: Option<&'static str>,
}

/// Two companies head to head, measure by measure, with the better side named and a one-line summary.
/// A count of wins is a summary, not a verdict.
pub fn duel(a_side: &DuelSide, b_side: &DuelSide) -> Value {
    let m = |s: &DuelSide, k: &str| s.metrics.get(k).copied().flatten().filter(|v| v.is_finite());
    // key, group, label, explain, unit, better (lower, higher or none)
    const SPEC: &[(&str, &str, &str, &str, &str, Option<&str>)] = &[
        ("pe", "price", "P/E: price for Rs 1 of profit", "Lower means you pay less for the same profit.", "x", Some("lower")),
        ("mid_cycle_pe", "price", "P/E on average profit", "Against a typical year, fairer for cyclical companies.", "x", Some("lower")),
        ("net_margin", "profit", "Profit kept per Rs 100 of income", "How much of each sale ends up as profit.", "%", Some("higher")),
        ("eps_growth", "profit", "Profit growth last year", "Profit per share against the year before.", "%", Some("higher")),
        ("year_change_pct", "past", "Price, last 12 months", "Dividends not included.", "%", Some("higher")),
        ("cagr_5y", "past", "Price growth a year, 5 years", "Average yearly rise of the price.", "%", Some("higher")),
        ("dividend_yield_pct", "dividends", "Dividend as % of price", "Paid over the last 12 months.", "%", Some("higher")),
        ("payout_ratio_pct", "dividends", "Share of profit paid out", "Not scored: more is not simply better.", "%", None),
        ("free_float_pct", "risk", "Shares available to trade", "More is usually easier to buy and sell.", "%", Some("higher")),
        ("volatility_20d_pct", "risk", "How much the price swings", "Lower is calmer. Calm is not the same as safe.", "%", Some("lower")),
        ("dividend_years_paid_5y", "risk", "Dividend track record", "Years paid, of the years on record.", "n", Some("higher")),
    ];
    let rounds: Vec<Round> = SPEC
        .iter()
        .map(|&(key, group, label, explain, unit, better)| {
            let a = m(a_side, key);
            let b = m(b_side, key);
            let mut winner = None;
            if let (Some(better), Some(av), Some(bv)) = (better, a, b) {
                // A P/E of zero or below means a loss: it cannot win "cheaper".
                let valid = |v: f64| if key.contains("pe") { v > 0.0 } else { true };
                winner = if !valid(av) && !valid(bv) {
                    None
                } else if !valid(av) {
                    Some("b")
                } else if !valid(bv) {
                    Some("a")
                } else if (av - bv).abs() <= av.abs().max(bv.abs()) * 0.02 {
                    Some("tie")
                } else if if better == "lower" { av < bv } else { av > bv } {
                    Some("a")
                } else {
                    Some("b")
                };
            }
            Round { key, group, label, explain, a: a.map(r2), b: b.map(r2), unit, winner }
        })
        .collect();
    let count = |w: &str| rounds.iter().filter(|r| r.winner == Some(w)).count();
    let (wa, wb, ties) = (count("a"), count("b"), count("tie"));

    let phrase = |g: &str| match g {
        "price" => "is cheaper",
        "dividends" => "pays more",
        "profit" => "earns better",
        "past" => "has held its price up better",
        _ => "swings less",
    };
    let group_winner = |g: &str| {
        let a = rounds.iter().filter(|r| r.group == g && r.winner == Some("a")).count();
        let b = rounds.iter().filter(|r| r.group == g && r.winner == Some("b")).count();
        if a > b { Some("a") } else if b > a { Some("b") } else { None }
    };
    let (mut wins_a, mut wins_b): (Vec<&str>, Vec<&str>) = (vec![], vec![]);
    for g in ["price", "dividends", "profit", "past", "risk"] {
        match group_winner(g) {
            Some("a") => wins_a.push(phrase(g)),
            Some("b") => wins_b.push(phrase(g)),
            _ => {}
        }
    }
    let join = |xs: &[&str]| match xs.len() {
        0 => String::new(),
        1 => xs[0].to_string(),
        n => format!("{} and {}", xs[..n - 1].join(", "), xs[n - 1]),
    };
    let mut parts: Vec<String> = vec![];
    if !wins_b.is_empty() {
        parts.push(format!("{} {}.", b_side.symbol, join(&wins_b)));
    }
    if !wins_a.is_empty() {
        parts.push(format!("{} {}.", a_side.symbol, join(&wins_a)));
    }
    if ties > 0 {
        parts.push(format!("{} tie{}.", ties, if ties == 1 { "" } else { "s" }));
    }
    parts.push("A count of wins is a summary, not a verdict.".to_string());

    let years_of = |s: &DuelSide| -> BTreeMap<String, f64> {
        let mut map = BTreeMap::new();
        for r in s.annuals.iter().filter(|r| r.eps.is_some()) {
            let k = r.period.clone().or_else(|| r.label.clone()).or_else(|| r.period_label.clone()).unwrap_or_else(|| "undefined".to_string());
            map.insert(k, r.eps.unwrap());
        }
        map
    };
    let ea = years_of(a_side);
    let eb = years_of(b_side);
    let all: BTreeSet<&String> = ea.keys().chain(eb.keys()).collect();
    let all: Vec<&String> = all.into_iter().collect();
    let years = &all[all.len().saturating_sub(4)..];

    json!({
        "a": {"symbol": a_side.symbol, "name": a_side.name, "sector_name": a_side.sector_name, "wins": wa},
        "b": {"symbol": b_side.symbol, "name": b_side.name, "sector_name": b_side.sector_name, "wins": wb},
        "ties": ties,
        "in_short": parts.join(" "),
        "rounds": rounds.iter().map(|r| json!({
            "key": r.key, "group": r.group, "label": r.label, "explain": r.explain,
            "a": r.a, "b": r.b, "unit": r.unit, "winner": r.winner,
        })).collect::<Vec<_>>(),
        "eps_by_year": years.iter().map(|y| json!({"year": y, "a": ea.get(*y), "b": eb.get(*y)})).collect::<Vec<_>>(),
    })
}

// ---------- market wrap ----------

pub struct WrapBar {
    pub symbol: String,
    pub close: f64,
    pub volume: Option<f64>,
}

pub struct WrapMeta {
    pub name: Option<String>,
    pub sector: Option<String>,
    pub kse100: bool,
    pub equity: bool,
}

pub struct WrapIndex {
    pub value: f64,
    pub change: Option<f64>,
}

/// Rights, preference and convertible lines: not ordinary shares, whatever the listing says.
pub fn is_ordinary_share(symbol: &str, kind: Option<&str>) -> bool {
    if let Some(k) = kind {
        let k = k.to_lowercase();
        if k != "ordinary" && k != "etf" {
            return false;
        }
    }
    static NON_ORDINARY_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"(?i)(R[1-9]|CPS|PRS)$").unwrap());
    !NON_ORDINARY_RE.is_match(symbol)
}

/// PSX's daily limit is the larger of 10% or Rs 1; a bigger move is a corporate action (XD, XB, XR), not trading.
const LIMIT_PCT: f64 = 10.5;
/// Movers must have traded at least this much in rupees.
const MIN_VALUE: f64 = 1_000_000.0;

fn pts(n: f64) -> String {
    locale(n.abs(), 0, 0)
}
fn lvl(n: f64) -> String {
    locale(n, 2, 2)
}

/// "Friday 4 December 2026" (en-GB, UTC). Returns the input unchanged when it is not a date.
pub fn long_date(d: &str) -> String {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
        .map(|x| x.format("%A %-d %B %Y").to_string())
        .unwrap_or_else(|_| d.to_string())
}

struct Row {
    symbol: String,
    name: Option<String>,
    sector: Option<String>,
    kse100: bool,
    previous_close: f64,
    close: f64,
    change: f64,
    change_pct: f64,
    volume: f64,
    value: f64,
}

fn median(xs: &[f64]) -> f64 {
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let m = s.len() / 2;
    if s.len() % 2 == 1 { s[m] } else { (s[m - 1] + s[m]) / 2.0 }
}

/// What a stock overview is written from: figures the stock page already carries, gathered in one place.
#[derive(Default)]
pub struct OverviewIn {
    pub symbol: String,
    pub name: Option<String>,
    pub sector: Option<String>,
    pub kse100: bool,
    pub shariah: bool,
    pub market_cap_rs: Option<f64>,
    pub sector_rank: Option<(usize, usize)>,
    pub pe: Option<f64>,
    pub sector_pe: Option<f64>,
    /// Percent, e.g. 4.3 for 4.3%.
    pub yield_pct: Option<f64>,
    pub sector_yield_pct: Option<f64>,
    pub years_paid: Option<u32>,
    pub from_high_pct: Option<f64>,
    pub from_low_pct: Option<f64>,
    pub value_traded_20d: Option<f64>,
}

fn rs_size(v: f64) -> String {
    if v >= 1e12 {
        format!("Rs {} trillion", fixed(v / 1e12, 2))
    } else if v >= 1e9 {
        format!("Rs {} billion", fixed(v / 1e9, if v >= 1e11 { 0 } else { 1 }))
    } else if v >= 1e6 {
        format!("Rs {} million", fixed(v / 1e6, if v >= 1e7 { 0 } else { 1 }))
    } else {
        format!("Rs {} thousand", fixed((v / 1e3).max(1.0), 0))
    }
}

fn ordinal(n: usize) -> String {
    let suf = match (n % 10, n % 100) {
        (1, x) if x != 11 => "st",
        (2, x) if x != 12 => "nd",
        (3, x) if x != 13 => "rd",
        _ => "th",
    };
    format!("{n}{suf}")
}

/// A stock in plain words: what it is, how it is valued next to its sector, its dividend record, where the price sits
/// and how easily it trades. Readings of the figures, never advice; a line is left out when its figures are missing.
pub fn stock_overview(o: &OverviewIn) -> Vec<String> {
    let mut out = vec![];
    let who = match o.name.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => format!("{n} ({})", o.symbol),
        None => o.symbol.clone(),
    };
    let sector = o.sector.as_deref().filter(|s| !s.is_empty()).map(|s| {
        s.to_lowercase()
    });
    let mut first = match &sector {
        Some(sec) => format!("{who} is listed on the Pakistan Stock Exchange in the {sec} sector."),
        None => format!("{who} is listed on the Pakistan Stock Exchange."),
    };
    let members: Vec<&str> = [(o.kse100, "the KSE-100 index"), (o.shariah, "the KMI All Share index of Shariah compliant companies")].iter().filter(|x| x.0).map(|x| x.1).collect();
    if !members.is_empty() {
        first.push_str(&format!(" It is a member of {}.", members.join(" and ")));
    }
    if let Some(cap) = o.market_cap_rs.filter(|c| *c > 0.0) {
        first.push_str(&format!(" The market values the whole company at about {}", rs_size(cap)));
        match o.sector_rank {
            Some((1, n)) if n > 1 => first.push_str(&format!(", the largest of the {n} companies in its sector.")),
            Some((r, n)) if n > 1 => first.push_str(&format!(", the {} largest of {n} in its sector.", ordinal(r))),
            _ => first.push('.'),
        }
    }
    out.push(first);

    match (o.pe.filter(|p| *p > 0.0), o.sector_pe.filter(|p| *p > 0.0)) {
        (Some(pe), Some(spe)) => {
            let gap = (pe - spe) / spe * 100.0;
            out.push(if gap.abs() < 15.0 {
                format!("Its P/E of {} is close to the sector median of {}, so the market prices its profit much like the rest of the sector.", fixed(pe, 1), fixed(spe, 1))
            } else if gap < 0.0 {
                format!("Its P/E of {} is below the sector median of {}: investors pay less for each rupee of its profit than for the typical company in the sector. A low P/E can be a bargain, or a sign the market expects profit to fall.", fixed(pe, 1), fixed(spe, 1))
            } else {
                format!("Its P/E of {} is above the sector median of {}: investors pay more for each rupee of its profit than for the typical company in the sector, usually because they expect profit to grow or see it as safer.", fixed(pe, 1), fixed(spe, 1))
            });
        }
        (Some(pe), None) => out.push(format!("Its P/E is {}: you pay about Rs {} for each Rs 1 of yearly profit.", fixed(pe, 1), fixed(pe, 1))),
        (None, _) if o.pe.is_some() => out.push("It made a loss over the last 12 months, so it has no meaningful P/E.".to_string()),
        _ => {}
    }

    match (o.yield_pct.filter(|y| *y > 0.0), o.years_paid) {
        (Some(y), years) => {
            let mut l = format!("Over the last 12 months it paid dividends worth {}% of today's price", fixed(y, 1));
            match o.sector_yield_pct.filter(|s| *s > 0.0) {
                Some(sy) if y >= sy * 1.15 => l.push_str(&format!(", more than the sector median of {}%", fixed(sy, 1))),
                Some(sy) if y <= sy * 0.85 => l.push_str(&format!(", less than the sector median of {}%", fixed(sy, 1))),
                Some(sy) => l.push_str(&format!(", close to the sector median of {}%", fixed(sy, 1))),
                None => {}
            }
            l.push('.');
            if let Some(n) = years.filter(|n| *n >= 2) {
                l.push_str(&format!(" Our records show a payout in {n} of the financial years we hold."));
            }
            out.push(l);
        }
        // Zero means no payout; a missing figure means we do not know, and then nothing is said.
        (None, _) if o.yield_pct.is_some() => out.push("It has not paid a dividend in the last 12 months, so any return would have to come from the share price.".to_string()),
        (None, _) => {}
    }

    if let (Some(h), Some(l)) = (o.from_high_pct, o.from_low_pct) {
        let h = h.abs();
        out.push(if h <= 5.0 {
            format!("The price is within {}% of its 52 week high, near the top of its range for the year.", fixed(h.max(1.0), 0))
        } else if l <= 5.0 {
            format!("The price is within {}% of its 52 week low, near the bottom of its range for the year.", fixed(l.max(1.0), 0))
        } else {
            format!("The price is {}% below its 52 week high and {}% above its 52 week low.", fixed(h, 0), fixed(l, 0))
        });
    }

    if let Some(v) = o.value_traded_20d.filter(|v| *v >= 0.0) {
        out.push(if v >= 100e6 {
            format!("On a typical day about {} of its shares change hands, so buying or selling at the quoted price is usually easy.", rs_size(v))
        } else if v >= 5e6 {
            format!("On a typical day about {} of its shares change hands: enough for most individual investors, though large orders can move the price.", rs_size(v))
        } else {
            format!("On a typical day only about {} of its shares change hands. Thin trading means the price can jump on small orders, and selling quickly may mean accepting a lower price.", rs_size(v))
        });
    }
    out
}

/// Rupee value traded in ordinary shares on one session: close times volume, the same basis as the wrap's value.
pub fn session_value(bars: &[WrapBar], meta: &HashMap<String, WrapMeta>) -> f64 {
    bars.iter().filter(|b| meta.get(&b.symbol).is_some_and(|m| m.equity)).map(|b| b.close * b.volume.unwrap_or(0.0)).sum()
}

/// How busy a session was next to the ones before it: today's value against the median of `recent` (newest first).
pub fn activity_line(today: f64, recent: &[f64]) -> Option<String> {
    let recent: Vec<f64> = recent.iter().copied().filter(|v| *v > 0.0).collect();
    if recent.len() < 5 || today <= 0.0 {
        return None;
    }
    let med = median(&recent);
    let diff = (today - med) / med * 100.0;
    let bn = |v: f64| if v >= 1e9 { format!("Rs {} billion", fixed(v / 1e9, 2)) } else { format!("Rs {} million", fixed(v / 1e6, 0)) };
    let n = recent.len();
    Some(if diff.abs() < 10.0 {
        format!("Trading was about as busy as usual: {} changed hands, close to the median of {} over the previous {} sessions.", bn(today), bn(med), n)
    } else if diff > 0.0 {
        format!("Trading was busier than usual: {} changed hands, {}% above the median of {} over the previous {} sessions. Moves made on heavy trading carry more weight than moves made on thin trading.", bn(today), fixed(diff, 0), bn(med), n)
    } else {
        format!("Trading was quieter than usual: {} changed hands, {}% below the median of {} over the previous {} sessions. Moves on thin trading can reverse more easily, because fewer investors took part.", bn(today), fixed(diff.abs(), 0), bn(med), n)
    })
}

/// The daily market wrap: one session told in plain words from its bars.
pub fn build_wrap(
    date: &str,
    previous_date: &str,
    bars: &[WrapBar],
    previous_bars: &[WrapBar],
    meta: &HashMap<String, WrapMeta>,
    kse100: Option<&WrapIndex>,
) -> Value {
    let prev: HashMap<&str, f64> = previous_bars.iter().map(|b| (b.symbol.as_str(), b.close)).collect();
    // Shares only: government debt, rights and preference lines trade on the same board.
    let rows: Vec<Row> = bars
        .iter()
        .filter(|b| meta.get(&b.symbol).is_some_and(|m| m.equity))
        .filter(|b| prev.get(b.symbol.as_str()).is_some_and(|p| *p > 0.0) && b.close > 0.0)
        .map(|b| {
            let pc = prev[b.symbol.as_str()];
            let m = meta.get(&b.symbol);
            let vol = b.volume.unwrap_or(0.0);
            Row {
                symbol: b.symbol.clone(),
                name: m.and_then(|m| m.name.clone()),
                sector: m.and_then(|m| m.sector.clone()),
                kse100: m.map(|m| m.kse100).unwrap_or(false),
                previous_close: pc,
                close: b.close,
                change: r2(b.close - pc),
                change_pct: r2((b.close - pc) / pc * 100.0),
                volume: vol,
                value: jsr(b.close * vol),
            }
        })
        .collect();

    let beyond_limit = |r: &Row| r.change.abs() > (r.previous_close * LIMIT_PCT / 100.0).max(1.01);
    let adjusted: Vec<&Row> = rows.iter().filter(|r| beyond_limit(r)).collect();
    let traded: Vec<&Row> = rows.iter().filter(|r| !beyond_limit(r)).collect();
    let up = traded.iter().filter(|r| r.change > 0.0).count();
    let down = traded.iter().filter(|r| r.change < 0.0).count();
    let volume: f64 = rows.iter().map(|r| r.volume).sum();
    let value: f64 = rows.iter().map(|r| r.value).sum();
    let liquid: Vec<&Row> = traded.iter().copied().filter(|r| r.value >= MIN_VALUE).collect();
    let pick = |r: &&Row| json!({"symbol": r.symbol, "name": r.name, "close": r.close, "change_pct": r.change_pct, "volume": r.volume});
    let mut gain: Vec<&Row> = liquid.iter().copied().filter(|r| r.change > 0.0).collect();
    gain.sort_by(|a, b| b.change_pct.partial_cmp(&a.change_pct).unwrap_or(std::cmp::Ordering::Equal));
    gain.truncate(10);
    let mut lose: Vec<&Row> = liquid.iter().copied().filter(|r| r.change < 0.0).collect();
    lose.sort_by(|a, b| a.change_pct.partial_cmp(&b.change_pct).unwrap_or(std::cmp::Ordering::Equal));
    lose.truncate(10);
    let mut act: Vec<&Row> = rows.iter().collect();
    act.sort_by(|a, b| b.volume.partial_cmp(&a.volume).unwrap_or(std::cmp::Ordering::Equal));
    act.truncate(10);

    // Sector tone: median move of sectors with at least three traded shares.
    let mut by_sector: Vec<(String, Vec<f64>)> = vec![];
    for r in &traded {
        if let Some(s) = r.sector.as_ref().filter(|s| !s.is_empty()) {
            match by_sector.iter_mut().find(|(n, _)| n == s) {
                Some((_, v)) => v.push(r.change_pct),
                None => by_sector.push((s.clone(), vec![r.change_pct])),
            }
        }
    }
    let mut sectors: Vec<(String, f64, usize)> = by_sector
        .iter()
        .filter(|(_, xs)| xs.len() >= 3)
        .map(|(n, xs)| (n.clone(), r2(median(xs)), xs.len()))
        .collect();
    sectors.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // How liquid KSE-100 members moved: a count, never a claim about index points.
    let members: Vec<&&Row> = traded.iter().filter(|r| r.kse100 && r.value >= MIN_VALUE).collect();
    let members_up = members.iter().filter(|r| r.change > 0.0).count();
    let members_down = members.iter().filter(|r| r.change < 0.0).count();

    let idx = kse100;
    let idx_chg = idx.and_then(|i| i.change);
    let idx_pct = match (idx, idx_chg) {
        (Some(i), Some(c)) if i.value - c != 0.0 => Some(r2(c / (i.value - c) * 100.0)),
        _ => None,
    };
    let day = long_date(date);
    let day_short = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map(|x| x.format("%-d %B %Y").to_string())
        .unwrap_or_else(|_| date.to_string());

    let headline = if let (Some(i), Some(c)) = (idx, idx_chg) {
        if c == 0.0 {
            format!("KSE-100 is flat at {} on {}", lvl(i.value), day_short)
        } else {
            let pct_txt = match idx_pct {
                Some(p) => format!("{}{}%", if p > 0.0 { "+" } else { "" }, fixed(p, 2)),
                None => String::new(),
            };
            format!("KSE-100 {} {} points ({}) to {} on {}", if c > 0.0 { "gains" } else { "falls" }, pts(c), pct_txt, lvl(i.value), day_short)
        }
    } else if up > down {
        format!("PSX on {}: {} shares rise, {} fall", day_short, up, down)
    } else if down > up {
        format!("PSX on {}: {} shares fall, {} rise", day_short, down, up)
    } else {
        format!("PSX on {}: as many shares rise as fall", day_short)
    };

    let mut summary: Vec<String> = vec![];
    if let (Some(i), Some(c)) = (idx, idx_chg) {
        let moved = if c == 0.0 {
            "unchanged".to_string()
        } else {
            format!(
                "{} {} points{}",
                if c > 0.0 { "up" } else { "down" },
                pts(c),
                idx_pct.map(|p| format!(" ({}%)", fixed(p.abs(), 2))).unwrap_or_default()
            )
        };
        summary.push(format!("The KSE-100 index closed at {} on {}, {} from the previous session.", lvl(i.value), day, moved));
    }
    summary.push(format!(
        "{} shares traded: {} rose, {} fell and {} were unchanged.{}",
        traded.len(),
        up,
        down,
        traded.len() - up - down,
        if members.is_empty() { String::new() } else { format!(" Among liquid KSE-100 members, {} rose and {} fell.", members_up, members_down) }
    ));
    summary.push(format!(
        "Volume was {} shares, worth about Rs {} at closing prices.",
        locale_num(volume),
        if value >= 1e9 { format!("{} billion", fixed(value / 1e9, 2)) } else { format!("{} million", fixed(value / 1e6, 0)) }
    ));
    let nm = |r: &Row| r.name.as_ref().filter(|n| !n.is_empty()).map(|n| format!(" ({})", n)).unwrap_or_default();
    if let Some(g) = gain.first() {
        summary.push(format!("{}{} gained the most among actively traded shares, up {}% to Rs {}.", g.symbol, nm(g), fixed(g.change_pct, 2), lvl(g.close)));
    }
    if let Some(l) = lose.first() {
        summary.push(format!("{}{} fell the most, down {}% to Rs {}.", l.symbol, nm(l), fixed(l.change_pct.abs(), 2), lvl(l.close)));
    }
    if let Some(a) = act.first() {
        summary.push(format!("{} was the most traded share with {} shares changing hands.", a.symbol, locale_num(a.volume)));
    }
    if sectors.len() >= 2 {
        let best = &sectors[0];
        let worst = &sectors[sectors.len() - 1];
        let sgn = |v: f64| if v > 0.0 { "+" } else { "" };
        summary.push(format!(
            "By sector, {} did best (median {}{}%) and {} worst (median {}{}%).",
            best.0, sgn(best.1), fixed(best.1, 2), worst.0, sgn(worst.1), fixed(worst.1, 2)
        ));
    }

    // What the session tells us, beyond the counts: each line is a reading of the numbers above, never a forecast.
    let mut analysis: Vec<String> = vec![];
    if up + down > 0 {
        let (hi, lo) = (up.max(down) as f64, up.min(down).max(1) as f64);
        let ratio = hi / lo;
        analysis.push(if ratio >= 1.5 && up > down {
            format!("The rise was broad: for every share that fell, about {} rose. When gains spread this widely, buying was not limited to a handful of large companies.", fixed(ratio, 1))
        } else if ratio >= 1.5 {
            format!("The selling was broad: for every share that rose, about {} fell. When losses spread this widely, the weakness was not limited to a handful of large companies.", fixed(ratio, 1))
        } else {
            format!("Breadth was mixed, with {} up and {} down. Neither buyers nor sellers had the whole market on their side, so the day was decided share by share.", if up == 1 { "1 share".to_string() } else { format!("{up} shares") }, down)
        });
    }
    if let Some(c) = idx_chg.filter(|c| *c != 0.0) {
        if c > 0.0 && down > up {
            analysis.push("The KSE-100 rose even though more shares fell than rose. The index weights companies by size, so a few large companies carried it while most of the market slipped.".to_string());
        } else if c < 0.0 && up > down {
            analysis.push("The KSE-100 fell even though more shares rose than fell. The index weights companies by size, so weakness in a few large companies outweighed gains across the rest of the market.".to_string());
        }
    }
    let near_limit = |r: &&Row| r.change.abs() >= (r.previous_close * 10.0 / 100.0).max(1.0) - 0.011;
    let at_upper = traded.iter().filter(|r| r.change > 0.0 && near_limit(r)).count();
    let at_lower = traded.iter().filter(|r| r.change < 0.0 && near_limit(r)).count();
    if at_upper + at_lower > 0 {
        let n = |k: usize| if k == 1 { "1 share".to_string() } else { format!("{k} shares") };
        analysis.push(format!(
            "{} closed at the daily upper limit and {} at the lower limit. PSX stops a share from moving more than 10% (or Rs 1 for cheap shares) in a session, so a share that closes at its limit had more buyers or sellers waiting than the rule allowed to trade.",
            n(at_upper), if at_lower == 0 { "none".to_string() } else { n(at_lower) }
        ));
    }
    if sectors.len() >= 4 {
        let pos = sectors.iter().filter(|s| s.1 > 0.0).count();
        let neg = sectors.iter().filter(|s| s.1 < 0.0).count();
        analysis.push(format!(
            "Of {} sectors with at least three traded shares, {} had a positive median move and {} a negative one. {}",
            sectors.len(), pos, neg,
            if pos * 3 >= sectors.len() * 2 { "Most industries moved up together, which points to a market wide mood rather than news about one industry." }
            else if neg * 3 >= sectors.len() * 2 { "Most industries moved down together, which points to a market wide mood rather than news about one industry." }
            else { "Industries went their own ways, so the reasons for the day's moves were more likely specific to each sector." }
        ));
    }
    if let Some(a) = act.first().filter(|_| volume > 0.0) {
        let share = a.volume / volume * 100.0;
        if share >= 8.0 {
            analysis.push(format!(
                "{} alone was {}% of all shares traded.{} Volume counts shares, not money, so the value traded is the better guide to how busy the market really was.",
                a.symbol, fixed(share, 1),
                if a.close < 10.0 { format!(" At Rs {} a share it is cheap, and cheap shares trade in very large numbers.", lvl(a.close)) } else { String::new() }
            ));
        }
    }
    if !adjusted.is_empty() {
        analysis.push(format!(
            "{} moved by more than the daily limit allows, which happens when a share goes ex dividend, ex bonus or ex rights. Those moves come from the company's action, not from trading, so they are left out of the counts above.",
            if adjusted.len() == 1 { "1 share".to_string() } else { format!("{} shares", adjusted.len()) }
        ));
    }

    json!({
        "date": date,
        "previous_date": previous_date,
        "headline": headline,
        "summary": summary,
        "analysis": analysis,
        "kse100": idx.map(|i| json!({"value": i.value, "change": i.change, "change_pct": idx_pct})),
        "breadth": {
            "traded": traded.len(), "up": up, "down": down, "unchanged": traded.len() - up - down,
            "kse100_up": members_up, "kse100_down": members_down,
        },
        "volume": volume,
        "value_rs": value,
        "gainers": gain.iter().map(pick).collect::<Vec<_>>(),
        "losers": lose.iter().map(pick).collect::<Vec<_>>(),
        "most_active": act.iter().map(pick).collect::<Vec<_>>(),
        "sectors": sectors.iter().map(|s| json!({"name": s.0, "median_change_pct": s.1, "count": s.2})).collect::<Vec<_>>(),
        // Moves past the daily limit: corporate actions (ex-dividend, bonus, rights), left out of movers and breadth.
        "adjusted": adjusted.iter().map(|r| json!({
            "symbol": r.symbol, "name": r.name, "previous_close": r.previous_close,
            "close": r.close, "change_pct": r.change_pct,
        })).collect::<Vec<_>>(),
        "rules": {
            "movers": format!("Gainers and losers traded at least Rs {} in the session.", locale_num(MIN_VALUE)),
            "limit": format!("Moves beyond {}% (or Rs 1 for cheap shares) exceed PSX's daily limit, so they come from a corporate action and are listed under adjusted, not counted as trading.", js_str(LIMIT_PCT)),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per100_sums_to_100() {
        let v = per100(&[p("a", "a", 1.0), p("b", "b", 1.0), p("c", "c", 1.0)]);
        let ns: Vec<i64> = v.as_array().unwrap().iter().map(|x| x["n"].as_i64().unwrap()).collect();
        assert_eq!(ns, vec![34, 33, 33]);
        let z = per100(&[p("a", "a", 0.0)]);
        assert_eq!(z[0]["n"], 0);
    }

    #[test]
    fn locale_formats() {
        assert_eq!(locale(1234567.891, 2, 2), "1,234,567.89");
        assert_eq!(locale_num(1000.0), "1,000");
        assert_eq!(locale_num(0.5), "0.5");
        assert_eq!(fixed(-0.001, 2), "0.00");
        assert_eq!(long_date("2026-12-04"), "Friday 4 December 2026");
        assert_eq!(title_case("OIL & GAS"), "Oil & Gas");
    }

    #[test]
    fn market_sentence() {
        let tone = vec![
            SectorTone { sector: "CEMENT".into(), median_change_pct: Some(1.2), company_count: Some(5) },
            SectorTone { sector: "COMMERCIAL BANKS".into(), median_change_pct: Some(-0.5), company_count: Some(9) },
        ];
        let v = explain_market(&MarketInput {
            kse: Some(KseIn { value: Some(120000.4), change_pct: Some(-0.5) }),
            advancing: 100,
            declining: 300,
            unchanged: 50,
            untraded: 50,
            sector_tone: &tone,
        });
        assert_eq!(v["headline"], "Prices slipped.");
        assert_eq!(
            v["sentence"],
            "The KSE-100 fell 0.50% to 120,000. Most companies that traded lost value: 300 down, 100 up. Cement had the best day; banks the worst."
        );
        assert_eq!(v["mood"]["score"], 25);
        assert_eq!(v["mood"]["label"], "Selling hard");
    }

    #[test]
    fn stock_answers() {
        let eps = vec![EpsYear { label: "FY24".into(), eps: 10.0 }, EpsYear { label: "FY25".into(), eps: 12.0 }];
        let v = explain_stock(&StockInput {
            name: "Foo Company Limited",
            sector: Some("CEMENT"),
            price: Some(100.0),
            eps: Some(10.0),
            sector_pe: Some(8.0),
            dps12m: Some(5.0),
            sector_yield_pct: None,
            payouts: &[],
            dividends_through: None,
            annual_eps: &eps,
            low: Some(80.0),
            high: Some(120.0),
            yr1_pct: Some(12.34),
        });
        assert_eq!(v["expensive"]["answer"], "A little pricier than other cement.");
        assert_eq!(v["expensive"]["diff_pct"], 25);
        assert_eq!(v["pays"]["answer"], "Yes: about Rs 5.00 a year for every Rs 100 you own.");
        assert_eq!(v["earning"]["answer"], "Up 20% last year.");
        assert_eq!(v["price"]["position_pct"], 50);
        assert!(v["expensive"]["note"].as_str().unwrap().contains("Foo is about 25% above"));
    }

    #[test]
    fn flags_and_why() {
        assert_eq!(value_flags(Some(30.0), Some(0.5)), vec!["yield_over_25pct_check_history", "pe_under_1_check_earnings"]);
        assert_eq!(why_row(Some(12.0), Some(5.0), None, Some(10.0), &[]), "Pays a lot in dividends; very cheap for its profit. Near its 1-year low.");
    }

    #[test]
    fn wrap_basic() {
        let mut meta = HashMap::new();
        for s in ["AAA", "BBB", "CCC"] {
            meta.insert(s.to_string(), WrapMeta { name: None, sector: Some("CEMENT".into()), kse100: true, equity: true });
        }
        let prev: Vec<WrapBar> = ["AAA", "BBB", "CCC"].iter().map(|s| WrapBar { symbol: s.to_string(), close: 100.0, volume: Some(1e6) }).collect();
        let cur = vec![
            WrapBar { symbol: "AAA".into(), close: 105.0, volume: Some(1e6) },
            WrapBar { symbol: "BBB".into(), close: 95.0, volume: Some(2e6) },
            WrapBar { symbol: "CCC".into(), close: 100.0, volume: Some(1e6) },
        ];
        let idx = WrapIndex { value: 100000.0, change: Some(-600.0) };
        let w = build_wrap("2026-12-04", "2026-12-03", &cur, &prev, &meta, Some(&idx));
        assert_eq!(w["breadth"]["up"], 1);
        assert_eq!(w["breadth"]["down"], 1);
        assert_eq!(w["headline"], "KSE-100 falls 600 points (-0.60%) to 100,000.00 on 4 December 2026");
        assert_eq!(w["gainers"][0]["symbol"], "AAA");
        assert!(is_ordinary_share("ABC", Some("ordinary")));
        assert!(!is_ordinary_share("ABCR1", None));
        let a: Vec<&str> = w["analysis"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        assert!(a[0].starts_with("Breadth was mixed, with 1 share up and 1 down."), "{}", a[0]);
        assert!(a.iter().all(|l| !l.contains("daily upper limit")));
        assert!(a.iter().all(|l| !l.contains('\u{2014}')));
    }

    #[test]
    fn overview_reads_the_figures() {
        let o = OverviewIn {
            symbol: "OGDC".into(), name: Some("Oil & Gas Development Company".into()), sector: Some("OIL & GAS EXPLORATION COMPANIES".into()),
            kse100: true, shariah: true, market_cap_rs: Some(1.263e12), sector_rank: Some((1, 6)), pe: Some(4.81), sector_pe: Some(6.4),
            yield_pct: Some(4.26), sector_yield_pct: Some(5.5), years_paid: Some(2), from_high_pct: Some(-16.6), from_low_pct: Some(13.9), value_traded_20d: Some(3.8e8),
        };
        let v = stock_overview(&o);
        assert_eq!(v[0], "Oil & Gas Development Company (OGDC) is listed on the Pakistan Stock Exchange in the oil & gas exploration companies sector. It is a member of the KSE-100 index and the KMI All Share index of Shariah compliant companies. The market values the whole company at about Rs 1.26 trillion, the largest of the 6 companies in its sector.");
        assert!(v[1].starts_with("Its P/E of 4.8 is below the sector median of 6.4"));
        assert!(v[2].starts_with("Over the last 12 months it paid dividends worth 4.3% of today's price, less than the sector median of 5.5%."));
        assert_eq!(v[3], "The price is 17% below its 52 week high and 14% above its 52 week low.");
        assert!(v[4].starts_with("On a typical day about Rs 380 million"));
        assert!(v.iter().all(|l| !l.contains('\u{2014}')));
        let bare = stock_overview(&OverviewIn { symbol: "ZZZ".into(), ..Default::default() });
        assert_eq!(bare[0], "ZZZ is listed on the Pakistan Stock Exchange.");
        assert_eq!(bare.len(), 1, "no dividend line when the yield is unknown");
        assert_eq!(rs_size(380_000.0), "Rs 380 thousand");
        assert_eq!(rs_size(4_260_000.0), "Rs 4.3 million");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(23), "23rd");
    }

    #[test]
    fn activity_compares_with_the_median() {
        assert_eq!(activity_line(1e9, &[1e9; 3]), None);
        assert!(activity_line(1.5e10, &[1e10; 20]).unwrap().starts_with("Trading was busier than usual: Rs 15.00 billion changed hands, 50% above the median of Rs 10.00 billion over the previous 20 sessions."));
        assert!(activity_line(1.02e10, &[1e10; 20]).unwrap().starts_with("Trading was about as busy as usual"));
        assert!(activity_line(5e9, &[1e10; 20]).unwrap().starts_with("Trading was quieter than usual: Rs 5.00 billion changed hands, 50% below"));
    }
}
