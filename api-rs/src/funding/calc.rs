//! One pair in money: position sizes, fees, what it made at the rates really paid and at the rate now (told apart), when
//! the fees are back, and roughly where each side is liquidated. Arithmetic only.

use super::{bad, days_text, f_arg, r2, r4, yes, FundingRow, Pair, Past, ToolError, SPOT_BPS, WINDOWS};
use serde_json::{json, Map, Value};

#[derive(Debug, PartialEq, Clone)]
pub struct Ask { pub amount: f64, pub leverage: f64, pub days: f64, pub maker: bool }

impl Ask {
    pub fn from(a: &Map<String, Value>) -> Result<Ask, ToolError> {
        // A word where a number belongs is an error, not the usual value.
        let n = |k: &str, usual: Option<f64>, lo: f64, hi: f64| match (a.get(k).filter(|v| !v.is_null() && *v != ""), f_arg(a, k)) {
            (None, _) => usual.ok_or_else(|| bad(format!("{k} is required."))),
            (_, Some(x)) if (lo..=hi).contains(&x) => Ok(x),
            _ => Err(bad(format!("{k} must be a number from {lo} to {hi}."))),
        };
        let maker = match a.get("orderType").and_then(|v| v.as_str()).unwrap_or("taker") { "taker" | "" => yes(a, "maker"), "maker" => true, x => return Err(bad(format!("orderType must be taker or maker, not {x}."))) };
        Ok(Ask { amount: n("amountUsd", None, 1.0, 1e9)?, leverage: n("leverage", Some(1.0), 1.0, 100.0)?, days: n("days", Some(30.0), 1.0, 365.0)?, maker })
    }
    /// The position on each side. Two contracts: half of the money is margin on each. With the coin itself: the coin is
    /// paid in full and only the short is leveraged, so amount = size + size / leverage.
    pub fn per_side(&self, spot: bool) -> f64 { if spot { self.amount * self.leverage / (self.leverage + 1.0) } else { self.amount / 2.0 * self.leverage } }
}

/// The margin an exchange wants to be left, as assumed where it does not tell.
const MARGIN: f64 = 1.0;

/// Where the margin that is left equals what the exchange wants: one side alone, isolated margin, fees and funding left out.
/// Long: P = E (1 - 1/L) / (1 - m). Short: P = E (1 + 1/L) / (1 + m). None: a long without leverage has no such price.
pub fn liquidation(entry: f64, leverage: f64, margin_pct: f64, long: bool) -> Option<f64> {
    let (m, k) = (margin_pct / 100.0, 1.0 / leverage);
    if long { (k < 1.0).then(|| entry * (1.0 - k) / (1.0 - m)) } else { Some(entry * (1.0 + k) / (1.0 + m)) }
}

/// Digits that say something, for prices from 0.000004 to 90,000.
fn price(x: f64) -> f64 {
    if x <= 0.0 || !x.is_finite() { return x; }
    let k = 10f64.powi(5 - x.log10().floor() as i32);
    (x * k).round() / k
}

fn side(r: &FundingRow, size: f64, ask: &Ask, long: bool) -> Result<Value, ToolError> {
    let margin = r.maintenance_margin_pct.filter(|m| *m > 0.0 && *m < 50.0);
    let m = margin.unwrap_or(MARGIN);
    if ask.leverage > 1.0 && 100.0 / ask.leverage <= m { return Err(bad(format!("{} would close a position with {}x leverage at once: it wants at least {m}% margin to be left. Use less leverage.", r.venue, ask.leverage))); }
    let fee = if ask.maker { r.maker_fee_bps } else { r.taker_fee_bps };
    let liq = r.mark_price.and_then(|e| liquidation(e, ask.leverage, m, long));
    Ok(json!({
        "venue": r.venue, "side": if long { "long" } else { "short" }, "sizeUsd": r2(size), "marginUsd": r2(size / ask.leverage),
        "coins": r.mark_price.map(|p| price(size / p)), "entryPriceUsd": r.mark_price.map(price), "feePct": r4(fee / 100.0), "feesUsd": r2(size * fee / 1e4 * 2.0),
        "liquidationPriceUsd": liq.map(price), "liquidationMovePct": liq.zip(r.mark_price).map(|(l, e)| r2((l / e - 1.0) * 100.0)),
        "liquidationInWords": match (long, liq, r.mark_price) { (_, _, None) => "The exchange does not tell its price, so this is not known".to_string(), (true, None, _) => "Without leverage a long is not liquidated by the price".into(), (_, Some(l), Some(e)) => format!("About {:.0}% {} the price now", ((l / e - 1.0) * 100.0).abs(), if l > e { "above" } else { "below" }), _ => String::new() },
        "maintenanceMarginPct": r4(m), "maintenanceMarginIs": if margin.is_some() { "told by the exchange for small positions" } else { "assumed, the exchange does not tell it" },
    }))
}

/// Money over the days at one daily rate (% of one side), after the fees, and the days until they are back.
pub fn over(size: f64, day_pct: f64, days: f64, fees: f64) -> Value {
    let day = size * day_pct / 100.0;
    let back = (day > 0.0).then(|| r2(fees / day));
    json!({
        "perDayUsd": r2(day), "beforeFeesUsd": r2(day * days), "afterFeesUsd": r2(day * days - fees), "daysUntilFeesAreBack": back,
        "feesBackInWords": match back { None => "Never at this rate".to_string(), Some(d) if d < 1.0 / 24.0 => "In under an hour".into(), Some(d) if d < 1.0 => format!("In about {}", super::many((d * 24.0).ceil() as i64, "hour")), Some(d) => format!("In about {}", super::many(d.ceil() as i64, "day")) },
    })
}

pub fn work_out(ask: &Ask, p: &Pair, past: &Past) -> Result<Value, ToolError> {
    let spot = p.long.is_none();
    let size = ask.per_side(spot);
    let short = side(p.short, size, ask, false)?;
    let long = match p.long {
        Some(l) => side(l, size, ask, true)?,
        None => json!({ "venue": null, "side": "coin", "sizeUsd": r2(size), "marginUsd": r2(size), "coins": p.short.mark_price.map(|x| price(size / x)), "feePct": SPOT_BPS / 100.0, "feesUsd": r2(size * SPOT_BPS / 1e4 * 2.0), "liquidationPriceUsd": null, "liquidationInWords": "The coin itself is not liquidated" }),
    };
    let bps = |r: &FundingRow| if ask.maker { r.maker_fee_bps } else { r.taker_fee_bps };
    let fees = size * (bps(p.short) + p.long.map_or(SPOT_BPS, bps)) / 1e4 * 2.0;
    let mut real = Map::new();
    for ((k, h), w) in WINDOWS.iter().zip(&past.won) {
        real.insert((*k).into(), w.as_ref().map_or(Value::Null, |w| {
            let mut v = over(size, w.pct * 24.0 / *h as f64, ask.days, fees);
            v["measuredOver"] = json!(days_text(*h));
            v["measuredHours"] = json!(r2(w.covered));
            v
        }));
    }
    let where_long = p.long.map_or("your wallet or a spot exchange".to_string(), |l| l.venue.clone());
    let coin = &p.short.symbol;
    let round = |x: f64| if x >= 100.0 { format!("${x:.0}") } else { format!("${x:.2}") };
    let steps = vec![
        if spot { format!("Buy {} of {coin} and keep it. Put {} on {} as margin.", round(size), round(size / ask.leverage), p.short.venue) } else { format!("Put {} on {where_long} and {} on {}.", round(size / ask.leverage), round(size / ask.leverage), p.short.venue) },
        if spot { format!("At the same moment sell {} of {coin} short on {}.", round(size), p.short.venue) } else { format!("At the same moment buy (long) {} of {coin} on {where_long} and sell (short) the same number of coins on {}.", round(size), p.short.venue) },
        "Check both sides every day: the rate, and how far each one is from its liquidation price.".to_string(),
        "Close both sides at the same moment when the rate turns or falls under your costs.".to_string(),
    ];
    Ok(json!({
        "symbol": coin, "amountUsd": ask.amount, "leverage": ask.leverage, "days": ask.days, "orderType": if ask.maker { "maker" } else { "taker" },
        "long": long, "short": short, "feesUsd": r2(fees), "feesPctOfOneSide": r4(fees / size * 100.0),
        "atRatesReallyPaid": real, "atRateNow": over(size, p.spread() / 365.0, ask.days, fees),
        "knownDays": r2(past.known), "steps": steps,
        "assumptions": [
            if spot { "The coin is paid in full; the rest of your money is margin for the short." } else { "Half of your money is margin on each exchange, each side is isolated." },
            "Fees are for opening and closing both sides once, at the rates of a new account.",
            "Liquidation prices are approximate: without fees and funding, for the smallest position size, for contracts settled in dollars.",
            "The same rate every day is an assumption. Nobody knows the next payments.",
        ],
        "note": "atRatesReallyPaid carries on the average of the payments really made in that time; atRateNow carries on the rate of this moment, which may last an hour. A calculation, not advice.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::venues::row;

    fn at(v: &str, rate: f64, hours: f64, price: f64) -> FundingRow { row(v, "INITUSDT", rate, hours, Some(price), String::new()).unwrap() }
    fn args(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }
    fn none() -> Past { Past { won: [None, None, None], known: 0.0, until: None, long: None, short: None } }
    fn n(v: &Value) -> f64 { v.as_f64().unwrap_or(f64::NAN) }

    /// $2,000 at 3x: $1,000 margin and a $3,000 position on each side.
    /// Fees: 3,000 x (0.05% + 0.06%) x 2 = $6.60. Long gets 0.02% and short 0.01% every 8 hours: 3,000 x 0.03% x 3 = $2.70 a day.
    #[test]
    fn by_hand_two_contracts() {
        let (l, s) = (at("Gate", -0.0002, 8.0, 100.0), at("KuCoin", 0.0001, 8.0, 101.0));
        let ask = Ask::from(&args(json!({ "amountUsd": 2000, "leverage": 3, "days": 10 }))).ok().unwrap();
        let v = work_out(&ask, &Pair { long: Some(&l), short: &s }, &none()).ok().unwrap();
        assert_eq!((n(&v["long"]["sizeUsd"]), n(&v["short"]["marginUsd"]), n(&v["feesUsd"])), (3000.0, 1000.0, 6.6));
        assert_eq!((n(&v["long"]["feesUsd"]), n(&v["short"]["feesUsd"])), (3.0, 3.6));
        let now = &v["atRateNow"];
        assert_eq!((n(&now["perDayUsd"]), n(&now["beforeFeesUsd"]), n(&now["afterFeesUsd"])), (2.7, 27.0, 20.4));
        assert_eq!(n(&now["daysUntilFeesAreBack"]), 2.44);
        // Nothing known of the past is null, never the rate now.
        assert!(v["atRatesReallyPaid"].as_object().unwrap().values().all(Value::is_null));
        // 1% assumed: long 100 x (2/3) / 0.99 = 67.3401, short 101 x (4/3) / 1.01 = 133.333.
        assert_eq!((n(&v["long"]["liquidationPriceUsd"]), n(&v["short"]["liquidationPriceUsd"])), (67.3401, 133.333));
        assert!(v["long"]["maintenanceMarginIs"].as_str().unwrap().contains("assumed"));
        assert_eq!(v["long"]["liquidationInWords"], "About 33% below the price now");
    }

    #[test]
    fn maker_orders_pay_maker_fees() {
        let (l, s) = (at("Gate", 0.0, 8.0, 1.0), at("KuCoin", 0.0001, 8.0, 1.0));
        let ask = Ask::from(&args(json!({ "amountUsd": "1000", "orderType": "maker" }))).ok().unwrap();
        // 500 x (0.02% + 0.02%) x 2 = $0.40
        assert_eq!(n(&work_out(&ask, &Pair { long: Some(&l), short: &s }, &none()).ok().unwrap()["feesUsd"]), 0.4);
    }

    /// Both sides pay: the long pays 0.01%, the short pays 0.02%, every 8 hours. $500 a side loses 45 cents a day.
    #[test]
    fn by_hand_both_sides_pay() {
        let (l, s) = (at("Gate", 0.0001, 8.0, 1.0), at("KuCoin", -0.0002, 8.0, 1.0));
        let v = work_out(&Ask { amount: 1000.0, leverage: 1.0, days: 2.0, maker: false }, &Pair { long: Some(&l), short: &s }, &none()).ok().unwrap();
        // Fees 500 x 0.11% x 2 = 1.10; 2 days x -0.45 - 1.10 = -2.00
        assert_eq!((n(&v["atRateNow"]["perDayUsd"]), n(&v["atRateNow"]["afterFeesUsd"])), (-0.45, -2.0));
        assert!(v["atRateNow"]["daysUntilFeesAreBack"].is_null());
        assert_eq!(v["atRateNow"]["feesBackInWords"], "Never at this rate");
        // Leverage 1: the long cannot be liquidated, the short at about twice the price: 1 x 2 / 1.01.
        assert!(v["long"]["liquidationPriceUsd"].is_null());
        assert_eq!(n(&v["short"]["liquidationPriceUsd"]), 1.9802);
    }

    /// The coin itself: $1,500 at 2x is $1,000 of the coin and $500 margin for a short of $1,000.
    #[test]
    fn by_hand_the_coin_and_a_short() {
        let s = at("KuCoin", 0.0005, 4.0, 2.0);
        let v = work_out(&Ask { amount: 1500.0, leverage: 2.0, days: 5.0, maker: false }, &Pair { long: None, short: &s }, &none()).ok().unwrap();
        assert_eq!((n(&v["long"]["sizeUsd"]), n(&v["short"]["sizeUsd"]), n(&v["short"]["marginUsd"]), n(&v["long"]["coins"])), (1000.0, 1000.0, 500.0, 500.0));
        // Fees 1,000 x (0.10% + 0.06%) x 2 = 3.20; 0.05% x 6 a day = $3 a day.
        assert_eq!((n(&v["feesUsd"]), n(&v["atRateNow"]["perDayUsd"]), n(&v["atRateNow"]["afterFeesUsd"])), (3.2, 3.0, 11.8));
    }

    #[test]
    fn the_past_is_told_apart_from_now() {
        let (l, s) = (at("Gate", -0.01, 8.0, 1.0), at("KuCoin", 0.0, 8.0, 1.0));
        let mut past = none();
        let flat = super::super::history::tests::flat(30, 8, 0.01);
        past.won[1] = super::super::history::won(None, Some(&flat), 168, super::super::history::end_of(&[&flat]));
        let v = work_out(&Ask { amount: 2000.0, leverage: 1.0, days: 30.0, maker: false }, &Pair { long: Some(&l), short: &s }, &past).ok().unwrap();
        // The past paid 0.03% a day of $1,000, the rate now 3%.
        assert_eq!((n(&v["atRatesReallyPaid"]["last7d"]["perDayUsd"]), n(&v["atRateNow"]["perDayUsd"])), (0.3, 30.0));
        assert_eq!(v["atRatesReallyPaid"]["last7d"]["measuredOver"], "7 days");
        assert!(v["atRatesReallyPaid"]["last30d"].is_null());
    }

    #[test]
    fn bad_input_is_refused() {
        for bad in [json!({}), json!({ "amountUsd": 0 }), json!({ "amountUsd": -5 }), json!({ "amountUsd": "much" }), json!({ "amountUsd": 100, "leverage": 0.5 }), json!({ "amountUsd": 100, "leverage": 101 }), json!({ "amountUsd": 100, "leverage": "x" }), json!({ "amountUsd": 100, "days": 0 }), json!({ "amountUsd": 100, "days": 400 }), json!({ "amountUsd": 100, "orderType": "magic" }), json!({ "amountUsd": 1e300 })] {
            assert!(Ask::from(&args(bad.clone())).is_err(), "{bad}");
        }
        assert_eq!(Ask::from(&args(json!({ "amountUsd": 100 }))).ok(), Some(Ask { amount: 100.0, leverage: 1.0, days: 30.0, maker: false }));
        // 100x with 1% wanted: it would be closed at once.
        let (l, s) = (at("Gate", 0.0, 8.0, 1.0), at("KuCoin", 0.0, 8.0, 1.0));
        assert!(work_out(&Ask { amount: 100.0, leverage: 100.0, days: 1.0, maker: false }, &Pair { long: Some(&l), short: &s }, &none()).is_err());
    }

    #[test]
    fn liquidation_by_hand() {
        assert_eq!(liquidation(100.0, 1.0, 1.0, true), None);
        assert!((liquidation(100.0, 10.0, 0.5, true).unwrap() - 90.0 / 0.995).abs() < 1e-9);
        assert!((liquidation(100.0, 10.0, 0.5, false).unwrap() - 110.0 / 1.005).abs() < 1e-9);
    }
}
