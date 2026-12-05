//! PSX Lens portfolios: ledger math (apply transactions, summarize), ledger operations on Postgres, and valuation
//! against the in-memory quotes. Ported from convex/lib/portfolio.ts, lib/portfolio_ops.ts and the portfolio parts of me.ts.
//! The "explain" block of the summary (plain-words text) is not ported yet and is null.

use super::{d, fail, new_portfolio_id, new_txn_id, now_iso, Fail};
use crate::psx::store;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};

pub const MAX_PORTFOLIOS: usize = 20;
pub const MAX_NAME: usize = 40;
pub const DEFAULT_NAME: &str = "Default";
pub const MAX_BULK: usize = 200;
pub const TXN_TYPES: &[&str] = &["buy", "sell", "dividend", "bonus", "split", "fee", "deposit", "withdrawal"];

pub fn parse_txn_type(s: &str) -> Option<&'static str> {
    TXN_TYPES.iter().copied().find(|t| *t == s)
}

/// Uppercase A-Z0-9, 1 to 20 characters.
pub fn normalize_symbol(raw: &str) -> Option<String> {
    let s = raw.trim().to_uppercase();
    (!s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())).then_some(s)
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct Txn {
    pub id: String,
    pub portfolio_id: String,
    pub symbol: String,
    pub txn_type: String,
    pub quantity: f64,
    pub price: f64,
    pub fees: f64,
    pub ts: String,
    pub client_ref: Option<String>,
}

impl Txn {
    pub fn json(&self) -> Value {
        json!({ "id": self.id, "portfolio_id": self.portfolio_id, "symbol": self.symbol, "txn_type": self.txn_type, "quantity": self.quantity, "price": self.price, "fees": self.fees, "timestamp": self.ts, "client_ref": self.client_ref })
    }
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct PortfolioRow {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub created_at: String,
    pub updated_at: String,
}

impl PortfolioRow {
    pub fn json(&self, transactions: Option<usize>) -> Value {
        let mut v = json!({ "id": self.id, "name": self.name, "created_at": self.created_at, "updated_at": self.updated_at });
        if let Some(n) = transactions {
            v["transactions"] = json!(n);
        }
        v
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Holding {
    pub symbol: String,
    pub quantity: f64,
    pub average_cost: f64,
    pub cost_basis: f64,
    pub realized_pnl: f64,
    pub dividend_income: f64,
}

/// Replays a ledger in time order into holdings. Errors are readable ("cannot sell 10 of OGDC (held 5)").
pub fn apply_transactions(txns: &[Txn]) -> Result<Vec<Holding>, String> {
    let mut order: Vec<&Txn> = txns.iter().collect();
    order.sort_by(|a, b| a.ts.cmp(&b.ts));
    let mut map: BTreeMap<String, Holding> = BTreeMap::new();
    for t in order {
        match t.txn_type.as_str() {
            "buy" => {
                let h = map.entry(t.symbol.clone()).or_insert_with(|| Holding { symbol: t.symbol.clone(), ..Default::default() });
                h.cost_basis += t.quantity * t.price + t.fees;
                h.quantity += t.quantity;
                h.average_cost = if h.quantity > 0.0 { h.cost_basis / h.quantity } else { 0.0 };
            }
            "sell" => {
                let h = map.get_mut(&t.symbol).ok_or_else(|| format!("no position in {}", t.symbol))?;
                if t.quantity > h.quantity + 1e-9 {
                    return Err(format!("cannot sell {} of {} (held {})", t.quantity, t.symbol, h.quantity));
                }
                let avg = h.average_cost;
                h.realized_pnl += (t.price - avg) * t.quantity - t.fees;
                h.quantity -= t.quantity;
                h.cost_basis = avg * h.quantity;
                if h.quantity <= 1e-9 {
                    h.quantity = 0.0;
                    h.cost_basis = 0.0;
                    h.average_cost = 0.0;
                }
            }
            "bonus" => {
                let h = map.get_mut(&t.symbol).ok_or_else(|| format!("no position in {} to receive bonus shares", t.symbol))?;
                if t.quantity <= 0.0 {
                    return Err("bonus share count must be above zero".into());
                }
                h.quantity += t.quantity;
                h.average_cost = if h.quantity > 0.0 { h.cost_basis / h.quantity } else { 0.0 };
            }
            "split" => {
                let h = map.get_mut(&t.symbol).ok_or_else(|| format!("no position in {} to split", t.symbol))?;
                if t.quantity.is_nan() || t.quantity <= 0.0 {
                    return Err("split ratio must be above zero".into());
                }
                h.quantity *= t.quantity;
                h.average_cost = if h.quantity > 0.0 { h.cost_basis / h.quantity } else { 0.0 };
            }
            "dividend" => {
                let h = map.entry(t.symbol.clone()).or_insert_with(|| Holding { symbol: t.symbol.clone(), ..Default::default() });
                let amount = if t.price > 0.0 && h.quantity > 0.0 && t.quantity == 0.0 { h.quantity * t.price } else { t.quantity * t.price };
                h.dividend_income += amount;
            }
            _ => {} // fee, deposit, withdrawal: no position effect
        }
    }
    Ok(map.into_values().filter(|h| h.quantity > 0.0 || h.dividend_income > 0.0 || h.realized_pnl.abs() > 0.0).collect())
}

/// What `summarize` knows about a symbol beyond the ledger.
#[derive(Clone, Debug, Default)]
pub struct QuoteInfo {
    pub price: Option<f64>,
    pub previous_close: Option<f64>,
    pub name: Option<String>,
    pub sector: Option<String>,
    pub sector_name: Option<String>,
    pub session_date: Option<String>,
    pub as_of: Option<String>,
    /// (per share, ex date, source) when the quote's session is ex-dividend and the cash is known.
    pub ex_dividend: Option<(f64, String, String)>,
}

/// An instant (ISO) as a Karachi calendar date (UTC+5).
pub fn pkt_date(iso: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    Some((t.with_timezone(&chrono::Utc) + chrono::TimeDelta::hours(5)).format("%Y-%m-%d").to_string())
}

pub fn karachi_today() -> String {
    (chrono::Utc::now() + chrono::TimeDelta::hours(5)).format("%Y-%m-%d").to_string()
}

#[derive(Default)]
struct Flow {
    open_qty: f64,
    bought: f64,
    sold: f64,
    touched: bool,
}

const SESSION_CLOSE_UTC: &str = "11:30";

fn after_close(ts: &str, session: &str) -> bool {
    let time = ts.get(11..16).unwrap_or("");
    let date_only = time.is_empty() || ts.get(11..19) == Some("00:00:00");
    if date_only {
        return false;
    }
    let day = ts.get(..10).unwrap_or("");
    day > session || (day == session && time >= SESSION_CLOSE_UTC)
}

fn session_flows(txns: &[Txn], quotes: &HashMap<String, QuoteInfo>) -> HashMap<String, Flow> {
    let mut before: HashMap<String, Vec<Txn>> = HashMap::new();
    let mut out: HashMap<String, Flow> = HashMap::new();
    for t in txns {
        let Some(session) = quotes.get(&t.symbol).and_then(|q| q.session_date.as_deref()) else { continue };
        let f = out.entry(t.symbol.clone()).or_default();
        if t.ts.get(..10).unwrap_or("") < session || after_close(&t.ts, session) {
            before.entry(t.symbol.clone()).or_default().push(t.clone());
        } else if t.txn_type == "buy" {
            f.bought += t.quantity * t.price + t.fees;
            f.touched = true;
        } else if t.txn_type == "sell" {
            f.sold += t.quantity * t.price - t.fees;
            f.touched = true;
        }
    }
    for (symbol, list) in before {
        let q = apply_transactions(&list).unwrap_or_default().into_iter().find(|h| h.symbol == symbol).map(|h| h.quantity).unwrap_or(0.0);
        if let Some(f) = out.get_mut(&symbol) {
            f.open_qty = q;
        }
    }
    out
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// The portfolio summary document (holdings with prices, allocation, P&L). `today` is the Karachi date.
pub fn summarize(id: &str, name: &str, holdings: &[Holding], quotes: &HashMap<String, QuoteInfo>, txns: &[Txn], today: &str) -> Value {
    let flows = session_flows(txns, quotes);
    let mut views: Vec<(f64, f64, Value)> = vec![]; // (sort key, market value or 0, json)
    let (mut dividends_due, mut market_value, mut cost_basis, mut unrealized, mut realized, mut dividends) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let mut sector_map: BTreeMap<String, f64> = BTreeMap::new();
    let (mut day_pnl, mut day_base, mut any_day) = (0.0f64, 0.0f64, false);
    let mut alloc_rows: Vec<(String, f64)> = vec![];

    for h in holdings {
        let info = quotes.get(&h.symbol);
        let price = info.and_then(|i| i.price);
        let previous = info.and_then(|i| i.previous_close);
        let sector = info.and_then(|i| i.sector.clone());
        let mv = price.map(|p| p * h.quantity);
        let flow = flows.get(&h.symbol);
        let mut day_change: Option<f64> = None;
        let mut day_start = 0.0;
        if let (Some(p), Some(prev)) = (price, previous) {
            if let Some(f) = flow.filter(|f| f.touched) {
                day_start = prev * f.open_qty + f.bought;
                day_change = Some(p * h.quantity + f.sold - day_start);
            } else if h.quantity > 0.0 {
                day_start = prev * h.quantity;
                day_change = Some((p - prev) * h.quantity);
            }
        }
        if let Some(dc) = day_change {
            day_pnl += dc;
            day_base += day_start;
            any_day = true;
        }
        let upnl = mv.map(|m| m - h.cost_basis);
        if let Some(m) = mv {
            market_value += m;
            *sector_map.entry(sector.clone().unwrap_or_else(|| "unknown".into())).or_insert(0.0) += m;
        }
        cost_basis += h.cost_basis;
        if let Some(u) = upnl {
            unrealized += u;
        }
        realized += h.realized_pnl;
        dividends += h.dividend_income;
        let session = info.and_then(|i| i.session_date.clone());
        let mut due = Value::Null;
        if let Some((per_share, ex_date, source)) = info.and_then(|i| i.ex_dividend.clone()).filter(|x| x.0 > 0.0) {
            let held_in = flow.map(|f| f.open_qty).unwrap_or(h.quantity);
            let recorded = txns.iter().any(|t| t.symbol == h.symbol && t.txn_type == "dividend" && t.ts.get(..10).unwrap_or("") >= ex_date.as_str());
            if held_in > 0.0 && !recorded {
                let amount = round2(per_share * held_in);
                dividends_due += amount;
                due = json!({ "per_share": per_share, "shares": held_in, "amount": amount, "ex_date": ex_date, "source": source });
            }
        }
        let upnl_v = upnl.unwrap_or(0.0);
        let total = upnl_v + h.realized_pnl + h.dividend_income;
        let view = json!({
            "dividend_due": due,
            "symbol": h.symbol,
            "name": info.and_then(|i| i.name.clone()),
            "price_as_of": info.and_then(|i| i.as_of.clone()),
            "price_session": session,
            "price_is_today": session.as_deref().map(|s| s == today),
            "quantity": h.quantity,
            "average_cost": h.average_cost,
            "cost_basis": h.cost_basis,
            "price": price,
            "previous_close": previous,
            "day_change": day_change,
            "day_change_pct": day_change.filter(|_| day_start > 0.0).map(|dc| dc / day_start * 100.0),
            "market_value": mv,
            "unrealized_pnl": upnl,
            "unrealized_pct": upnl.filter(|_| h.cost_basis > 0.0).map(|u| u / h.cost_basis * 100.0),
            "total_pnl": total,
            "total_pnl_pct": (h.cost_basis > 0.0).then(|| total / h.cost_basis * 100.0),
            "sector": sector,
            "sector_name": info.and_then(|i| i.sector_name.clone()),
            "realized_pnl": h.realized_pnl,
            "dividend_income": h.dividend_income,
        });
        if let Some(m) = mv {
            alloc_rows.push((h.symbol.clone(), m));
        }
        views.push((mv.unwrap_or(-1.0), mv.unwrap_or(0.0), view));
    }

    let mut allocation: Vec<(String, f64, f64)> = alloc_rows.into_iter().map(|(n, v)| (n, v, if market_value > 0.0 { v / market_value } else { 0.0 })).collect();
    allocation.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    let alloc_json: Vec<Value> = allocation.iter().map(|(n, v, w)| json!({ "name": n, "value": v, "weight": w })).collect();
    let sector_json: Vec<Value> = sector_map.iter().map(|(n, v)| json!({ "name": n, "value": v, "weight": if market_value > 0.0 { v / market_value } else { 0.0 } })).collect();
    views.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let holdings_json: Vec<Value> = views.into_iter().map(|v| v.2).collect();
    let dues = round2(dividends_due);
    json!({
        "portfolio_id": id,
        "name": name,
        "market_value": market_value,
        "cost_basis": cost_basis,
        "unrealized_pnl": unrealized,
        "realized_pnl": realized,
        "return_pct": (cost_basis > 0.0).then(|| ((market_value + realized + dividends) / cost_basis - 1.0) * 100.0),
        "dividend_income": dividends,
        "current_yield": (market_value > 0.0).then(|| dividends / market_value),
        "yield_on_cost": (cost_basis > 0.0).then(|| dividends / cost_basis),
        "total_pnl": unrealized + realized + dividends,
        "dividends_due": dues,
        "total_pnl_with_dividends_due": unrealized + realized + dividends + dividends_due,
        "day_pnl": any_day.then_some(day_pnl),
        "day_pnl_pct": (any_day && day_base > 0.0).then(|| day_pnl / day_base * 100.0),
        "explain": Value::Null,
        "holdings": holdings_json,
        "allocation": alloc_json,
        "sector_allocation": sector_json,
    })
}

fn is_cash_type(t: &str) -> bool {
    matches!(t.to_lowercase().as_str(), "interim" | "final" | "cash")
}

/// Cash dividend per share over the 365 days to `as_of` (metrics.ts::trailingDps).
pub fn trailing_dps(symbol: &str, as_of: &str) -> Option<f64> {
    let start = crate::psx::calendar::add_days(as_of, -365);
    let mut sum = 0.0;
    for dv in store::prefix("dividends", &format!("{symbol}|")) {
        if !is_cash_type(dv["dividend_type"].as_str().unwrap_or("")) {
            continue;
        }
        let when = ["ex_date", "book_closure_from", "announced_date"].iter().find_map(|k| dv[*k].as_str());
        let (Some(when), Some(dps)) = (when, dv["dps"].as_f64()) else { continue };
        if when > start.as_str() && when <= as_of {
            sum += dps;
        }
    }
    (sum > 0.0).then_some(sum)
}

/// A quote's price facts from the in-memory store, with the ex-dividend cash when the session is ex.
pub fn quote_info(symbol: &str) -> QuoteInfo {
    let q = store::get("quotes", symbol);
    let c = store::get("companies", symbol);
    let f = |k: &str| q.as_ref().and_then(|q| q[k].as_f64());
    let price = f("price");
    let ldcp = f("ldcp");
    let timestamp = q.as_ref().and_then(|q| q["timestamp"].as_str()).map(str::to_string);
    let session = timestamp.as_deref().and_then(pkt_date);
    let mut ex = None;
    if let (Some(q), Some(session)) = (q.as_ref(), session.as_deref()) {
        if q["marker"].as_str().map(|m| m.eq_ignore_ascii_case("XD")).unwrap_or(false) {
            let recorded = store::prefix("dividends", &format!("{symbol}|")).into_iter().find_map(|dv| {
                let cash = is_cash_type(dv["dividend_type"].as_str().unwrap_or(""));
                (cash && dv["ex_date"].as_str() == Some(session)).then(|| dv["dps"].as_f64()).flatten().filter(|d| *d > 0.0)
            });
            if let Some(dps) = recorded {
                ex = Some((dps, session.to_string(), "dividend_records".to_string()));
            } else {
                let prev = store::prefix("daily_prices", &format!("{symbol}|")).into_iter().rev().find(|b| b["trade_date"].as_str().map(|d| d < session).unwrap_or(false)).and_then(|b| b["close"].as_f64());
                if let (Some(prev), Some(ldcp)) = (prev, ldcp) {
                    let diff = prev - ldcp;
                    if prev > 0.0 && ldcp > 0.0 && diff > 0.0 && diff <= prev * 0.3 {
                        ex = Some((round2(diff), session.to_string(), "implied_from_price".to_string()));
                    }
                }
            }
        }
    }
    QuoteInfo {
        price,
        previous_close: ldcp.or_else(|| price.zip(f("change")).map(|(p, c)| p - c)),
        name: c.as_ref().and_then(|c| c["name"].as_str()).map(str::to_string),
        sector: c.as_ref().and_then(|c| c["sector_id"].as_str()).map(str::to_string),
        sector_name: c.as_ref().and_then(|c| c["sector_name"].as_str()).map(str::to_string),
        session_date: session,
        as_of: timestamp,
        ex_dividend: ex,
    }
}

// ---------------------------------------------------------------- database --

pub async fn mine(db: &PgPool, user_id: &str) -> Result<Vec<PortfolioRow>, Fail> {
    sqlx::query_as::<_, PortfolioRow>("SELECT id, user_id, name, created_at, updated_at FROM psx_portfolios WHERE user_id = $1 ORDER BY created_at, id").bind(user_id).fetch_all(db).await.map_err(d)
}

/// The caller's first portfolio, created if they have none.
pub async fn owned_portfolio(db: &PgPool, user_id: &str) -> Result<PortfolioRow, Fail> {
    if let Some(p) = mine(db, user_id).await?.into_iter().next() {
        return Ok(p);
    }
    let t = now_iso();
    let p = PortfolioRow { id: new_portfolio_id(), user_id: user_id.to_string(), name: DEFAULT_NAME.into(), created_at: t.clone(), updated_at: t };
    insert_portfolio(db, &p).await?;
    Ok(p)
}

pub async fn insert_portfolio(db: &PgPool, p: &PortfolioRow) -> Result<(), Fail> {
    sqlx::query("INSERT INTO psx_portfolios (id, user_id, name, created_at, updated_at) VALUES ($1, $2, $3, $4, $5)").bind(&p.id).bind(&p.user_id).bind(&p.name).bind(&p.created_at).bind(&p.updated_at).execute(db).await.map_err(d)?;
    Ok(())
}

/// The portfolio a call acts on: `portfolio_id` when the caller owns it, else their first. Another user's id is not found.
pub async fn pick_portfolio(db: &PgPool, user_id: &str, portfolio_id: Option<&str>) -> Result<PortfolioRow, Fail> {
    let Some(pid) = portfolio_id.filter(|s| !s.is_empty()) else { return owned_portfolio(db, user_id).await };
    let p = sqlx::query_as::<_, PortfolioRow>("SELECT id, user_id, name, created_at, updated_at FROM psx_portfolios WHERE id = $1").bind(pid).fetch_optional(db).await.map_err(d)?;
    match p {
        Some(p) if p.user_id == user_id => Ok(p),
        _ => Err(fail("DATA_NOT_FOUND", format!("portfolio {pid} not found"))),
    }
}

/// For API writes: with several portfolios the caller must name one.
pub async fn pick_portfolio_for_write(db: &PgPool, user_id: &str, portfolio_id: Option<&str>) -> Result<PortfolioRow, Fail> {
    if portfolio_id.map(str::is_empty).unwrap_or(true) {
        let rows = mine(db, user_id).await?;
        if rows.len() > 1 {
            let list: Vec<String> = rows.iter().map(|r| format!("{}: {}", r.name, r.id)).collect();
            return Err(fail("INVALID_REQUEST", format!("this account has {} portfolios ({}); pass portfolio_id to say which one", rows.len(), list.join(", "))));
        }
    }
    pick_portfolio(db, user_id, portfolio_id).await
}

pub async fn ledger_of(db: &PgPool, portfolio_id: &str) -> Result<Vec<Txn>, Fail> {
    sqlx::query_as::<_, Txn>("SELECT id, portfolio_id, symbol, txn_type, quantity, price, fees, ts, client_ref FROM psx_portfolio_transactions WHERE portfolio_id = $1 ORDER BY ts, id").bind(portfolio_id).fetch_all(db).await.map_err(d)
}

async fn insert_txn(db: &PgPool, t: &Txn) -> Result<(), Fail> {
    sqlx::query("INSERT INTO psx_portfolio_transactions (id, portfolio_id, symbol, txn_type, quantity, price, fees, ts, client_ref) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
        .bind(&t.id).bind(&t.portfolio_id).bind(&t.symbol).bind(&t.txn_type).bind(t.quantity).bind(t.price).bind(t.fees).bind(&t.ts).bind(&t.client_ref)
        .execute(db).await.map_err(d)?;
    Ok(())
}

async fn touch_portfolio(db: &PgPool, id: &str) -> Result<(), Fail> {
    sqlx::query("UPDATE psx_portfolios SET updated_at = $2 WHERE id = $1").bind(id).bind(now_iso()).execute(db).await.map_err(d)?;
    Ok(())
}

/// YYYY-MM-DD to an ISO timestamp at midnight UTC; bad and future dates are refused.
pub fn trade_ts(date: Option<&str>, fallback: &str) -> Result<String, Fail> {
    let Some(date) = date.filter(|s| !s.is_empty()) else { return Ok(fallback.to_string()) };
    let shape_ok = date.len() == 10 && date.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    let parsed = if shape_ok { chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok() } else { None };
    let Some(day) = parsed else { return Err(fail("INVALID_REQUEST", "date must be YYYY-MM-DD")) };
    let at = day.and_hms_opt(0, 0, 0).unwrap().and_utc();
    if at > chrono::Utc::now() {
        return Err(fail("INVALID_REQUEST", "a trade cannot be dated in the future"));
    }
    Ok(at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

pub fn check_ledger(rows: &[Txn]) -> Result<(), String> {
    apply_transactions(rows).map(|_| ())
}

fn clean_name(raw: Option<&str>) -> Result<String, Fail> {
    let name = raw.unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(fail("INVALID_REQUEST", "name is required"));
    }
    if name.chars().count() > MAX_NAME {
        return Err(fail("INVALID_REQUEST", format!("name must be at most {MAX_NAME} characters")));
    }
    Ok(name)
}

/// Portfolios with their transaction counts, and the per-account maximum.
pub async fn list_portfolios_op(db: &PgPool, user_id: &str) -> Result<(Vec<Value>, usize), Fail> {
    owned_portfolio(db, user_id).await?;
    let rows = mine(db, user_id).await?;
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let counts: HashMap<String, i64> = sqlx::query_as::<_, (String, i64)>("SELECT portfolio_id, count(*) FROM psx_portfolio_transactions WHERE portfolio_id = ANY($1) GROUP BY portfolio_id").bind(&ids).fetch_all(db).await.map_err(d)?.into_iter().collect();
    Ok((rows.iter().map(|r| r.json(Some(counts.get(&r.id).copied().unwrap_or(0) as usize))).collect(), MAX_PORTFOLIOS))
}

pub async fn create_portfolio_op(db: &PgPool, user_id: &str, raw_name: Option<&str>) -> Result<Value, Fail> {
    let name = clean_name(raw_name)?;
    let rows = mine(db, user_id).await?;
    if rows.len() >= MAX_PORTFOLIOS {
        return Err(fail("INVALID_REQUEST", format!("at most {MAX_PORTFOLIOS} portfolios per account")));
    }
    if rows.iter().any(|m| m.name.to_lowercase() == name.to_lowercase()) {
        return Err(fail("INVALID_REQUEST", format!("a portfolio named \"{name}\" already exists")));
    }
    let t = now_iso();
    let p = PortfolioRow { id: new_portfolio_id(), user_id: user_id.to_string(), name, created_at: t.clone(), updated_at: t };
    insert_portfolio(db, &p).await?;
    Ok(p.json(Some(0)))
}

pub async fn rename_portfolio_op(db: &PgPool, user_id: &str, portfolio_id: &str, raw_name: Option<&str>) -> Result<Value, Fail> {
    let mut p = pick_portfolio(db, user_id, Some(portfolio_id)).await?;
    let name = clean_name(raw_name)?;
    let rows = mine(db, user_id).await?;
    if rows.iter().any(|m| m.id != p.id && m.name.to_lowercase() == name.to_lowercase()) {
        return Err(fail("INVALID_REQUEST", format!("a portfolio named \"{name}\" already exists")));
    }
    p.name = name;
    p.updated_at = now_iso();
    sqlx::query("UPDATE psx_portfolios SET name = $2, updated_at = $3 WHERE id = $1").bind(&p.id).bind(&p.name).bind(&p.updated_at).execute(db).await.map_err(d)?;
    Ok(p.json(None))
}

/// Deletes a portfolio and its ledger. Deleting the last one leaves a fresh empty portfolio.
pub async fn delete_portfolio_op(db: &PgPool, user_id: &str, portfolio_id: &str) -> Result<Value, Fail> {
    let p = pick_portfolio(db, user_id, Some(portfolio_id)).await?;
    let n = sqlx::query("DELETE FROM psx_portfolio_transactions WHERE portfolio_id = $1").bind(&p.id).execute(db).await.map_err(d)?.rows_affected();
    sqlx::query("DELETE FROM psx_portfolios WHERE id = $1").bind(&p.id).execute(db).await.map_err(d)?;
    let next = owned_portfolio(db, user_id).await?;
    Ok(json!({ "deleted": p.id, "transactions_deleted": n, "default_portfolio_id": next.id }))
}

/// A trade by id; without a portfolio id every portfolio the caller owns is searched.
async fn find_txn(db: &PgPool, user_id: &str, portfolio_id: Option<&str>, id: &str) -> Result<(PortfolioRow, Vec<Txn>, Txn), Fail> {
    let portfolios = match portfolio_id.filter(|s| !s.is_empty()) {
        Some(pid) => vec![pick_portfolio(db, user_id, Some(pid)).await?],
        None => mine(db, user_id).await?,
    };
    for p in portfolios {
        let rows = ledger_of(db, &p.id).await?;
        if let Some(row) = rows.iter().find(|r| r.id == id).cloned() {
            return Ok((p, rows, row));
        }
    }
    Err(fail("DATA_NOT_FOUND", format!("transaction {id} not found")))
}

pub struct TxnEdit<'a> {
    pub portfolio_id: Option<&'a str>,
    pub id: &'a str,
    pub quantity: Option<f64>,
    pub price: Option<f64>,
    pub fees: Option<f64>,
    pub date: Option<&'a str>,
}

/// Edits quantity, price, fees or date of one trade, replaying the ledger first so it stays valid.
pub async fn update_transaction_op(db: &PgPool, user_id: &str, a: TxnEdit<'_>) -> Result<Value, Fail> {
    let (p, rows, row) = find_txn(db, user_id, a.portfolio_id, a.id).await?;
    for (k, v) in [("quantity", a.quantity), ("price", a.price), ("fees", a.fees)] {
        if let Some(v) = v {
            if !(v.is_finite() && v >= 0.0) {
                return Err(fail("INVALID_REQUEST", format!("{k} must be a number >= 0")));
            }
        }
    }
    let ts = trade_ts(a.date, &row.ts)?;
    let mut next = row.clone();
    next.quantity = a.quantity.unwrap_or(row.quantity);
    next.price = a.price.unwrap_or(row.price);
    next.fees = a.fees.unwrap_or(row.fees);
    next.ts = ts;
    let book: Vec<Txn> = rows.iter().map(|r| if r.id == row.id { next.clone() } else { r.clone() }).collect();
    check_ledger(&book).map_err(|e| fail("INVALID_REQUEST", e))?;
    sqlx::query("UPDATE psx_portfolio_transactions SET quantity = $2, price = $3, fees = $4, ts = $5 WHERE id = $1").bind(&next.id).bind(next.quantity).bind(next.price).bind(next.fees).bind(&next.ts).execute(db).await.map_err(d)?;
    touch_portfolio(db, &p.id).await?;
    Ok(next.json())
}

/// Removes one trade, unless a later trade depends on it.
pub async fn delete_transaction_op(db: &PgPool, user_id: &str, portfolio_id: Option<&str>, id: &str) -> Result<Value, Fail> {
    let (p, rows, row) = find_txn(db, user_id, portfolio_id, id).await?;
    let rest: Vec<Txn> = rows.into_iter().filter(|r| r.id != row.id).collect();
    check_ledger(&rest).map_err(|e| fail("INVALID_REQUEST", format!("a later trade depends on this one ({e}); edit or delete that one first")))?;
    sqlx::query("DELETE FROM psx_portfolio_transactions WHERE id = $1").bind(&row.id).execute(db).await.map_err(d)?;
    touch_portfolio(db, &p.id).await?;
    Ok(json!({ "deleted": row.id, "portfolio_id": p.id }))
}

/// JS Number(x) for an input value: absent, null or "" is None; unparsable is NaN.
pub fn jnum(v: &Value) -> Option<f64> {
    match v {
        Value::Null => None,
        Value::Number(n) => n.as_f64(),
        Value::String(s) if s.trim().is_empty() => None,
        Value::String(s) => Some(s.trim().parse::<f64>().unwrap_or(f64::NAN)),
        Value::Bool(b) => Some(*b as u8 as f64),
        _ => Some(f64::NAN),
    }
}

/// Records one trade (the API call: needs a symbol we list and a ledger that still applies).
#[allow(clippy::too_many_arguments)]
pub async fn add_transaction_op(db: &PgPool, user_id: &str, portfolio_id: Option<&str>, symbol: &str, kind: &str, quantity: f64, price: Option<f64>, fees: Option<f64>, date: Option<&str>, client_ref: Option<&str>, for_write: bool) -> Result<Value, Fail> {
    let p = if for_write { pick_portfolio_for_write(db, user_id, portfolio_id).await? } else { pick_portfolio(db, user_id, portfolio_id).await? };
    let ts = trade_ts(date, &now_iso())?;
    let client_ref = client_ref.filter(|s| !s.is_empty()).map(|s| s.chars().take(100).collect::<String>());
    let sym = normalize_symbol(symbol).ok_or_else(|| fail("INVALID_SYMBOL", format!("invalid symbol {symbol}")))?;
    if store::get("companies", &sym).is_none() {
        return Err(fail("DATA_NOT_FOUND", format!("company {sym} not found")));
    }
    let kind = parse_txn_type(kind).ok_or_else(|| fail("INVALID_REQUEST", "invalid transaction type"))?;
    if !(quantity.is_finite() && quantity >= 0.0) {
        return Err(fail("INVALID_REQUEST", "quantity must be >= 0"));
    }
    let txn = Txn { id: new_txn_id(), portfolio_id: p.id.clone(), symbol: sym, txn_type: kind.into(), quantity, price: price.unwrap_or(0.0), fees: fees.unwrap_or(0.0), ts, client_ref: client_ref.clone() };
    let mut book = ledger_of(db, &p.id).await?;
    if let Some(r) = client_ref.as_deref() {
        if let Some(dup) = book.iter().find(|t| t.client_ref.as_deref() == Some(r)) {
            return Err(fail("INVALID_REQUEST", format!("client_ref \"{r}\" was already recorded as {}; not recorded again", dup.id)));
        }
    }
    book.push(txn.clone());
    check_ledger(&book).map_err(|e| fail("INVALID_REQUEST", e))?;
    insert_txn(db, &txn).await?;
    Ok(txn.json())
}

/// Records many trades all or nothing. Errors name the row (0-based). `dry_run` validates and writes nothing.
pub async fn record_transactions_op(db: &PgPool, user_id: &str, portfolio_id: Option<&str>, trades: &Value, dry_run: bool) -> Result<Value, Fail> {
    let list = match trades.as_array() {
        Some(l) if !l.is_empty() => l,
        _ => return Err(fail("INVALID_REQUEST", "trades must be a non-empty array")),
    };
    if list.len() > MAX_BULK {
        return Err(fail("INVALID_REQUEST", format!("at most {MAX_BULK} trades per call; split the import")));
    }
    let p = pick_portfolio_for_write(db, user_id, portfolio_id).await?;
    let base = now_iso();
    let existing = ledger_of(db, &p.id).await?;
    let mut seen: std::collections::HashSet<String> = Default::default();
    let mut rows: Vec<Txn> = vec![];
    for (i, t) in list.iter().enumerate() {
        let at = format!("trade {i}");
        let raw_sym = t["symbol"].as_str().unwrap_or("");
        let symbol = normalize_symbol(raw_sym).ok_or_else(|| fail("INVALID_SYMBOL", format!("{at}: invalid symbol {raw_sym}")))?;
        if store::get("companies", &symbol).is_none() {
            return Err(fail("DATA_NOT_FOUND", format!("{at}: company {symbol} not found")));
        }
        let kind_raw = t["type"].as_str().or_else(|| t["action"].as_str()).unwrap_or("");
        let kind = parse_txn_type(kind_raw).ok_or_else(|| fail("INVALID_REQUEST", format!("{at}: type must be buy, sell, dividend, bonus or split")))?;
        let num = |k: &str, dflt: f64| jnum(&t[k]).unwrap_or(dflt);
        let (quantity, price, fees) = (num("quantity", f64::NAN), num("price", 0.0), num("fees", 0.0));
        for (k, v) in [("quantity", quantity), ("price", price), ("fees", fees)] {
            if !(v.is_finite() && v >= 0.0) {
                return Err(fail("INVALID_REQUEST", format!("{at}: {k} must be a number >= 0")));
            }
        }
        let date = t["date"].as_str();
        let ts = trade_ts(date, &base).map_err(|(s, m)| (s, format!("{at}: {m}")))?;
        let cref = match &t["client_ref"] {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            Value::String(s) => Some(s.chars().take(100).collect::<String>()),
            other => Some(other.to_string().chars().take(100).collect::<String>()),
        };
        if let Some(r) = &cref {
            if let Some(dup) = existing.iter().find(|x| x.client_ref.as_deref() == Some(r.as_str())) {
                return Err(fail("INVALID_REQUEST", format!("{at}: client_ref \"{r}\" was already recorded as {}; nothing was recorded", dup.id)));
            }
            if !seen.insert(r.clone()) {
                return Err(fail("INVALID_REQUEST", format!("{at}: client_ref \"{r}\" appears twice in this batch")));
            }
        }
        rows.push(Txn { id: new_txn_id(), portfolio_id: p.id.clone(), symbol, txn_type: kind.into(), quantity, price, fees, ts, client_ref: cref });
    }
    // Undated rows share one timestamp; keep their order so a buy listed before a sell is applied first.
    if let Ok(b) = chrono::DateTime::parse_from_rfc3339(&base) {
        for (i, r) in rows.iter_mut().enumerate() {
            if r.ts == base {
                r.ts = (b + chrono::TimeDelta::milliseconds(i as i64)).with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
            }
        }
    }
    let mut book = existing;
    book.extend(rows.iter().cloned());
    check_ledger(&book).map_err(|e| fail("INVALID_REQUEST", format!("nothing was recorded: {e}")))?;
    let txs: Vec<Value> = rows.iter().map(Txn::json).collect();
    if dry_run {
        return Ok(json!({ "portfolio_id": p.id, "dry_run": true, "would_record": rows.len(), "recorded": 0, "transactions": txs }));
    }
    for r in &rows {
        insert_txn(db, r).await?;
    }
    touch_portfolio(db, &p.id).await?;
    Ok(json!({ "portfolio_id": p.id, "recorded": rows.len(), "transactions": txs }))
}

/// The valued summary of one portfolio.
pub async fn summary_for(db: &PgPool, p: &PortfolioRow) -> Result<Value, Fail> {
    let txns = ledger_of(db, &p.id).await?;
    let holdings = apply_transactions(&txns).map_err(|e| fail("INVALID_REQUEST", e))?;
    let quotes: HashMap<String, QuoteInfo> = holdings.iter().map(|h| (h.symbol.clone(), quote_info(&h.symbol))).collect();
    Ok(summarize(&p.id, &p.name, &holdings, &quotes, &txns, &karachi_today()))
}

fn pct1(x: f64) -> f64 {
    let v = if x <= 1.0 { x * 100.0 } else { x };
    (v * 10.0).round() / 10.0
}

/// Income and diversification read of a summary (me.ts::analyzePortfolio).
pub fn analyze(summary: &Value) -> Value {
    let holdings: Vec<Value> = summary["holdings"].as_array().cloned().unwrap_or_default();
    let allocation: Vec<Value> = summary["allocation"].as_array().cloned().unwrap_or_default();
    let sectors: Vec<Value> = summary["sector_allocation"].as_array().cloned().unwrap_or_default();
    let key = |v: &Value| v["unrealized_pnl"].as_f64().unwrap_or(f64::NEG_INFINITY);
    let mut ranked = holdings.clone();
    ranked.sort_by(|x, y| key(y).partial_cmp(&key(x)).unwrap_or(std::cmp::Ordering::Equal));
    let strong: Vec<Value> = ranked.iter().take(3).cloned().collect();
    let weak: Vec<Value> = ranked.iter().rev().take(3).cloned().collect();
    let w = |v: &Value| v["weight"].as_f64().unwrap_or(0.0);
    let concentration = allocation.iter().map(w).fold(0.0, f64::max);

    let as_of = now_iso()[..10].to_string();
    let mut income: Vec<(String, f64, f64)> = vec![];
    for h in &holdings {
        let (Some(sym), Some(qty)) = (h["symbol"].as_str(), h["quantity"].as_f64()) else { continue };
        if !(qty > 0.0) {
            continue;
        }
        if let Some(dps) = trailing_dps(sym, &as_of).filter(|d| *d > 0.0) {
            income.push((sym.to_string(), dps, (dps * qty).round()));
        }
    }
    let gross: f64 = income.iter().map(|x| x.2).sum();
    income.sort_by(|x, y| y.2.partial_cmp(&x.2).unwrap_or(std::cmp::Ordering::Equal));

    let mut top3 = allocation.clone();
    top3.sort_by(|x, y| w(y).partial_cmp(&w(x)).unwrap_or(std::cmp::Ordering::Equal));
    top3.truncate(3);
    let top3_weight: f64 = top3.iter().map(w).sum();
    let mut by_sector = sectors.clone();
    by_sector.sort_by(|x, y| w(y).partial_cmp(&w(x)).unwrap_or(std::cmp::Ordering::Equal));
    let top_sector = by_sector.first().cloned();
    let mut warnings: Vec<String> = vec![];
    if !allocation.is_empty() && pct1(concentration) >= 30.0 {
        warnings.push(format!("{} is {}% of the portfolio: a fall in one company would hit the whole of it.", top3.first().and_then(|t| t["name"].as_str()).unwrap_or("undefined"), pct1(concentration)));
    }
    if allocation.len() >= 3 && pct1(top3_weight) >= 70.0 {
        let names: Vec<&str> = top3.iter().filter_map(|t| t["name"].as_str()).collect();
        warnings.push(format!("Three holdings ({}) are {}% of the money.", names.join(", "), pct1(top3_weight)));
    }
    if let Some(ts) = &top_sector {
        if !sectors.is_empty() && pct1(w(ts)) >= 50.0 {
            warnings.push(format!("{}% is in one sector ({}).", pct1(w(ts)), ts["name"].as_str().unwrap_or("")));
        }
    }
    json!({
        "data": {
            "summary": summary,
            "concentration": concentration,
            "strong_positions": strong,
            "weak_positions": weak,
            "expected_income_12m": {
                "gross_rs": gross,
                "after_tax_filer_rs": (gross * 0.85).round(),
                "after_tax_non_filer_rs": (gross * 0.7).round(),
                "by_holding": income.iter().map(|(s, dps, rs)| json!({ "symbol": s, "dps_12m": dps, "expected_rs": rs })).collect::<Vec<_>>(),
                "note": "If each company pays what it paid over the last 12 months. Companies can raise, cut or skip dividends. Tax: 15% filer, 30% non-filer.",
            },
            "diversification": {
                "top3_weight_pct": pct1(top3_weight),
                "largest_sector": top_sector.as_ref().map(|t| json!({ "name": t["name"], "weight_pct": pct1(w(t)) })),
                "warnings": warnings,
            },
        },
        "support": { "contact": crate::psx::render::contact_email() },
    })
}

/// Symbols with a positive share count across the person's portfolios.
pub async fn held_symbols(db: &PgPool, user_id: &str) -> Result<Vec<String>, Fail> {
    let rows: Vec<(String, f64)> = sqlx::query_as("SELECT t.symbol, sum(CASE WHEN t.txn_type IN ('buy','bonus') THEN t.quantity WHEN t.txn_type = 'sell' THEN -t.quantity ELSE 0 END)::float8 FROM psx_portfolio_transactions t JOIN psx_portfolios p ON p.id = t.portfolio_id WHERE p.user_id = $1 GROUP BY t.symbol")
        .bind(user_id).fetch_all(db).await.map_err(d)?;
    let mut out: Vec<String> = rows.into_iter().filter(|(_, q)| *q > 0.0).map(|(s, _)| s).collect();
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, sym: &str, kind: &str, q: f64, p: f64, fees: f64, ts: &str) -> Txn {
        Txn { id: id.into(), portfolio_id: "pfl_x".into(), symbol: sym.into(), txn_type: kind.into(), quantity: q, price: p, fees, ts: ts.into(), client_ref: None }
    }

    #[test]
    fn buy_sell_average_cost_and_realized() {
        let book = vec![t("1", "OGDC", "buy", 100.0, 10.0, 10.0, "2026-01-01T00:00:00.000Z"), t("2", "OGDC", "buy", 100.0, 20.0, 0.0, "2026-01-02T00:00:00.000Z"), t("3", "OGDC", "sell", 50.0, 30.0, 5.0, "2026-01-03T00:00:00.000Z")];
        let h = apply_transactions(&book).unwrap();
        assert_eq!(h.len(), 1);
        // cost 1010 + 2000 = 3010 over 200 shares: average 15.05
        assert!((h[0].average_cost - 15.05).abs() < 1e-9);
        assert!((h[0].realized_pnl - ((30.0 - 15.05) * 50.0 - 5.0)).abs() < 1e-9);
        assert_eq!(h[0].quantity, 150.0);
    }

    #[test]
    fn oversell_is_refused_and_bonus_split_keep_cost() {
        let bad = vec![t("1", "A", "buy", 5.0, 1.0, 0.0, "2026-01-01T00:00:00.000Z"), t("2", "A", "sell", 10.0, 1.0, 0.0, "2026-01-02T00:00:00.000Z")];
        assert_eq!(apply_transactions(&bad).unwrap_err(), "cannot sell 10 of A (held 5)");
        let ok = vec![t("1", "A", "buy", 100.0, 10.0, 0.0, "2026-01-01T00:00:00.000Z"), t("2", "A", "bonus", 100.0, 0.0, 0.0, "2026-01-02T00:00:00.000Z"), t("3", "A", "split", 2.0, 0.0, 0.0, "2026-01-03T00:00:00.000Z")];
        let h = apply_transactions(&ok).unwrap();
        assert_eq!(h[0].quantity, 400.0);
        assert_eq!(h[0].cost_basis, 1000.0);
        assert!((h[0].average_cost - 2.5).abs() < 1e-9);
    }

    #[test]
    fn summary_return_math() {
        let book = vec![t("1", "A", "buy", 100.0, 10.0, 0.0, "2026-01-01T00:00:00.000Z"), t("2", "A", "dividend", 0.0, 1.0, 0.0, "2026-02-01T00:00:00.000Z")];
        let h = apply_transactions(&book).unwrap();
        let mut q = HashMap::new();
        q.insert("A".to_string(), QuoteInfo { price: Some(12.0), previous_close: Some(11.0), session_date: Some("2026-03-02".into()), ..Default::default() });
        let s = summarize("pfl_x", "Default", &h, &q, &book, "2026-03-02");
        assert_eq!(s["market_value"], 1200.0);
        assert_eq!(s["unrealized_pnl"], 200.0);
        assert_eq!(s["dividend_income"], 100.0);
        // (1200 + 0 + 100) / 1000 - 1 = 30%
        assert!((s["return_pct"].as_f64().unwrap() - 30.0).abs() < 1e-9);
        assert_eq!(s["day_pnl"], 100.0);
        assert_eq!(s["holdings"][0]["price_is_today"], true);
    }

    #[test]
    fn symbols_dates_and_numbers() {
        assert_eq!(normalize_symbol(" ogdc ").as_deref(), Some("OGDC"));
        assert_eq!(normalize_symbol("bad sym"), None);
        assert!(trade_ts(Some("2999-01-01"), "x").is_err());
        assert!(trade_ts(Some("2026-02-30"), "x").is_err());
        assert_eq!(trade_ts(Some("2026-02-03"), "x").unwrap(), "2026-02-03T00:00:00.000Z");
        assert_eq!(trade_ts(None, "fallback").unwrap(), "fallback");
        assert_eq!(jnum(&json!("5")), Some(5.0));
        assert_eq!(jnum(&json!("")), None);
        assert!(jnum(&json!("x")).unwrap().is_nan());
        assert_eq!(pkt_date("2026-12-04T20:30:00.000Z").as_deref(), Some("2026-12-05"));
    }

    #[test]
    fn after_close_rules() {
        assert!(!after_close("2026-12-04T00:00:00.000Z", "2026-12-04"));
        assert!(after_close("2026-12-04T12:00:00.000Z", "2026-12-04"));
        assert!(!after_close("2026-12-04T09:00:00.000Z", "2026-12-04"));
    }
}
