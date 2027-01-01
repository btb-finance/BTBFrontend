//! Lending on Sui: what Suilend and NAVI have in common. `suilend.rs` and `navi.rs` read their own contracts and add
//! their own calls; the numbers, the checks before a transaction and the answer are the same here.

use crate::pools::num;
use crate::sui::bcs::Ptb;
use crate::sui::{finish, prices, purse, Coin, Obj, Purse, SUI, SUI_KEEP};
use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Project {
    Suilend,
    Navi,
}
pub const PROJECTS: [Project; 2] = [Project::Suilend, Project::Navi];

impl Project {
    pub fn slug(self) -> &'static str {
        match self { Project::Suilend => "suilend", Project::Navi => "navi" }
    }
    /// Its name in the lending lists, as DefiLlama writes it too.
    pub fn rates_slug(self) -> &'static str {
        match self { Project::Suilend => "suilend", Project::Navi => "navi-lending" }
    }
    pub fn name(self) -> &'static str {
        match self { Project::Suilend => "Suilend", Project::Navi => "NAVI" }
    }
    pub fn app(self) -> &'static str {
        match self { Project::Suilend => "https://suilend.fi/dashboard", Project::Navi => "https://app.naviprotocol.io/market" }
    }
    pub fn parse(s: &str) -> Option<Project> {
        let s: String = s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        PROJECTS.into_iter().find(|p| p.slug() == s || (*p == Project::Navi && (s == "naviprotocol" || s == "navilending")))
    }
}

/// One coin of a lending project. Amounts are whole coins, rates are percent a year with compounding.
#[derive(Clone, Debug)]
pub struct Market {
    pub index: u64,
    pub coin: Coin,
    pub price: Option<f64>,
    /// What the project's own contract says the coin is worth. Staked SUI counts as plain SUI there, a few percent less
    /// than it sells for.
    pub own: Option<f64>,
    pub supply_apy: f64,
    pub supply_reward: f64,
    pub borrow_apy: f64,
    pub borrow_reward: f64,
    pub supplied: f64,
    pub borrowed: f64,
    /// What can be borrowed now, under the project's limits.
    pub available: f64,
    /// What still fits under the deposit limit.
    pub room: f64,
    /// The loan's share of this collateral: the most to borrow, and where it is sold off.
    pub ltv: f64,
    pub liq: f64,
    /// A loan of this coin counts this many times.
    pub weight: f64,
    /// Open for new deposits, and for new loans.
    pub open: bool,
    pub lends: bool,
    /// The Pyth prices its contract looks at.
    pub feeds: Vec<String>,
    /// One coin of the project's own share token in whole coins (Suilend).
    pub share: f64,
    /// The object that holds this coin (NAVI).
    pub pool: Option<String>,
    /// Interest grows a debt by this index (Suilend), or a balance (NAVI: supply, borrow).
    pub indexes: (f64, f64),
}

/// What a wallet has in one project: (market's index, amount in the coin's smallest unit).
#[derive(Clone, Debug, Default)]
pub struct Account {
    pub deposits: Vec<(u64, u64)>,
    pub debts: Vec<(u64, u64)>,
    /// Suilend: the account object, and the wallet's right to it.
    pub id: Option<String>,
    pub cap: Option<Obj>,
    /// Suilend: other accounts of the same wallet.
    pub others: usize,
}

impl Account {
    pub fn deposit(&self, i: u64) -> u64 {
        self.deposits.iter().find(|d| d.0 == i).map_or(0, |d| d.1)
    }
    pub fn debt(&self, i: u64) -> u64 {
        self.debts.iter().find(|d| d.0 == i).map_or(0, |d| d.1)
    }
}

pub fn whole(raw: u64, dec: u32) -> f64 {
    raw as f64 / 10f64.powi(dec as i32)
}
/// An amount in the smallest unit as text, exact.
pub fn text(raw: u64, dec: u32) -> String {
    let d = dec as usize;
    let s = format!("{raw:0>w$}", w = d + 1);
    let (a, b) = s.split_at(s.len() - d);
    let b = b.trim_end_matches('0');
    if b.is_empty() { a.to_string() } else { format!("{a}.{b}") }
}
/// "1.5" in the smallest unit. Digits the coin does not have are refused rather than dropped.
pub fn raw(s: &str, dec: u32) -> Option<u64> {
    let (a, b) = s.trim().split_once('.').unwrap_or((s.trim(), ""));
    let b = b.trim_end_matches('0');
    if a.is_empty() || !a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()) || b.len() > dec as usize {
        return None;
    }
    format!("{a}{b:0<w$}", w = dec as usize).parse().ok()
}

fn cents(x: f64) -> Value {
    num((x * 100.0).round() / 100.0)
}
pub fn apy(rate: f64) -> f64 {
    rate.exp_m1() * 100.0
}

/// A contract's own price, unless nobody has renewed it for three days.
pub fn fresh(price: f64, at_secs: f64, now_secs: f64) -> Option<f64> {
    (price.is_finite() && price > 0.0 && now_secs - at_secs < 3.0 * 86_400.0).then_some(price)
}

/// The markets with the contract's own prices only: no outside price service is asked.
pub async fn read(http: &reqwest::Client, p: Project) -> Result<Vec<Market>, String> {
    match p {
        Project::Suilend => crate::sui::suilend::markets(http).await,
        Project::Navi => crate::sui::navi::markets(http).await,
    }
}

pub async fn markets(http: &reqwest::Client, p: Project) -> Result<Vec<Market>, String> {
    let mut m = read(http, p).await?;
    let px = prices(http, &m.iter().map(|x| x.coin.kind.clone()).collect::<Vec<_>>()).await;
    m.iter_mut().for_each(|x| x.price = px.get(&x.coin.kind).copied());
    Ok(m)
}

pub async fn account(http: &reqwest::Client, p: Project, wallet: &str, m: &[Market]) -> Result<Account, String> {
    match p {
        Project::Suilend => crate::sui::suilend::account(http, wallet, m).await,
        Project::Navi => crate::sui::navi::account(http, wallet, m).await,
    }
}

/// Collateral and debts in dollars. None when a coin in it has no price: such a loan is never judged.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Health {
    pub collateral: f64,
    pub debt: f64,
    /// Where it is sold off: collateral at each coin's limit, and debts at their weight.
    pub limit: f64,
    pub weighted: f64,
    /// The most that may be owed when a new loan is made.
    pub power: f64,
}
impl Health {
    pub fn of(a: &Account, m: &[Market]) -> Option<Health> {
        let mut h = Health::default();
        let at = |i: u64| m.iter().find(|x| x.index == i);
        for (i, v) in &a.deposits {
            let x = at(*i)?;
            // A coin that counts for nothing as collateral needs no price.
            let usd = whole(*v, x.coin.decimals) * if x.liq > 0.0 { x.price? } else { x.price.unwrap_or(0.0) };
            h.collateral += usd;
            h.limit += usd * x.liq;
            h.power += usd * x.ltv;
        }
        for (i, v) in &a.debts {
            let x = at(*i)?;
            let usd = whole(*v, x.coin.decimals) * x.price?;
            h.debt += usd;
            h.weighted += usd * x.weight;
        }
        Some(h)
    }
    /// Under 1 the collateral can be sold. None without a debt.
    pub fn factor(&self) -> Option<f64> {
        (self.weighted > 0.0).then(|| self.limit / self.weighted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Supply,
    Withdraw,
    Borrow,
    Repay,
}

/// One thing to do: an amount of a market's coin; `all` when it is everything there is.
#[derive(Clone, Copy, Debug)]
pub struct Do<'a> {
    pub action: Action,
    pub market: &'a Market,
    pub amount: u64,
    pub all: bool,
}

/// What the projects need to add their calls.
pub struct Job<'a> {
    pub http: &'a reqwest::Client,
    pub wallet: [u8; 32],
    pub markets: &'a [Market],
    pub account: &'a Account,
    pub sui: &'a Purse,
    /// The coin that goes in (a deposit, a repayment), when it is not SUI.
    pub coin: Option<&'a Purse>,
}
impl Job<'_> {
    pub fn purse_of(&self, d: &Do) -> &Purse {
        self.coin.filter(|_| d.market.coin.kind != SUI).unwrap_or(self.sui)
    }
}

/// The market a person means: by coin type, or by symbol. Of several with one symbol it is the one that fits the action
/// (`fit`), when only one does: bridged coins often carry the name of the real one.
pub fn pick<'a>(m: &'a [Market], token: &str, p: Project, fit: impl Fn(&Market) -> bool) -> Result<&'a Market, ToolError> {
    let hits: Vec<&Market> = match crate::sui::coin_type(token) {
        Some(k) => m.iter().filter(|x| x.coin.kind == k).collect(),
        None => {
            let all: Vec<&Market> = m.iter().filter(|x| x.coin.symbol.eq_ignore_ascii_case(token.trim())).collect();
            let right: Vec<&Market> = all.iter().filter(|x| fit(x)).copied().collect();
            if right.len() == 1 { right } else { all }
        }
    };
    match hits[..] {
        [x] => Ok(x),
        [] => Err(ToolError(format!("{} has no market for {token} on Sui. It has: {}.", p.name(), m.iter().filter(|x| x.open).map(|x| x.coin.symbol.as_str()).collect::<Vec<_>>().join(", ")))),
        _ => Err(ToolError(format!("{} has more than one {token} on Sui. Give the coin type: {}.", p.name(), hits.iter().map(|x| x.coin.kind.as_str()).collect::<Vec<_>>().join(" or ")))),
    }
}

fn say(e: String) -> ToolError {
    ToolError(e)
}

fn moved(a: &mut Account, d: &Do) {
    let (list, up) = match d.action {
        Action::Supply => (&mut a.deposits, true),
        Action::Withdraw => (&mut a.deposits, false),
        Action::Borrow => (&mut a.debts, true),
        Action::Repay => (&mut a.debts, false),
    };
    match list.iter_mut().find(|x| x.0 == d.market.index) {
        Some(x) => x.1 = if up { x.1.saturating_add(d.amount) } else { x.1.saturating_sub(d.amount) },
        None if up => list.push((d.market.index, d.amount)),
        None => {}
    }
}

/// Whether a project of the rates list can be built on Sui.
pub fn builds(slug: &str) -> bool {
    PROJECTS.iter().any(|p| p.rates_slug() == slug)
}

/// How a row of `borrow_options` is opened: one `build_borrow`, and the same as a step for the page's button.
pub fn borrow_step(row: &Value, give: &str, take: &str) -> Value {
    let p = PROJECTS.into_iter().find(|p| row["protocol"].as_str().and_then(Project::parse) == Some(*p));
    let Some(p) = p else { return Value::Null };
    let a = json!({ "chain": "sui", "protocol": p.rates_slug(), "token": row["borrowAddress"], "amount": take, "supplyToken": row["collateralAddress"], "supplyAmount": give });
    json!({ "tool": "build_borrow", "args": a, "step": { "chain": "sui", "actions": [{ "do": "borrow", "args": a }] } })
}

/// Whether a call names Sui: by the chain, or by the wallet when no chain was given.
pub fn is_for_sui(a: &Map<String, Value>) -> bool {
    match a.get("chain") {
        Some(c) => c.as_str().map_or(c.as_i64() == Some(crate::sui::CHAIN_ID), crate::sui::is_sui),
        None => a.get("wallet").and_then(|w| w.as_str()).is_some_and(crate::sui::is_address),
    }
}

pub fn wallet_arg(a: &Map<String, Value>) -> Result<String, ToolError> {
    let w = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required: the Sui address that signs"))?;
    crate::sui::address(&w).ok_or_else(|| bad("wallet must be a Sui address: 0x and 64 letters or digits. An Ethereum address (40) or a Solana address does not work on Sui"))
}

/// build_lend, build_withdraw, build_borrow and build_repay on Sui.
pub async fn build(http: &reqwest::Client, a: &Map<String, Value>, action: Action) -> Result<Value, ToolError> {
    let wallet = wallet_arg(a)?;
    let p = match opt_str(a, "protocol")? {
        Some(s) => Project::parse(&s).ok_or_else(|| bad("protocol on Sui must be \"suilend\" or \"navi\""))?,
        None => Project::Suilend,
    };
    let token = opt_str(a, "token")?.ok_or_else(|| bad("token is required, e.g. \"USDC\" or a coin type"))?;
    let amount_in = opt_str(a, "amount")?.or_else(|| (action == Action::Repay).then(|| "max".into())).ok_or_else(|| bad("amount is required"))?;
    let all = amount_in.eq_ignore_ascii_case("max");
    let list = markets(http, p).await.map_err(say)?;
    let acct = account(http, p, &wallet, &list).await.map_err(say)?;
    let collateral = |x: &Market| x.open && x.ltv > 0.0;
    let m = pick(&list, &token, p, |x| match action {
        Action::Supply => collateral(x),
        Action::Borrow => x.lends,
        Action::Withdraw => acct.deposit(x.index) > 0,
        Action::Repay => acct.debt(x.index) > 0,
    })?;
    let (sym, dec) = (m.coin.symbol.as_str(), m.coin.decimals);
    let asked = if all { None } else { Some(raw(&amount_in, dec).filter(|x| *x > 0).ok_or_else(|| bad(&format!("amount must be a number above 0 with at most {dec} decimals, or \"max\"")))?) };
    // Collateral that goes in first, in the same transaction.
    let extra = match (opt_str(a, "supplyToken")?, opt_str(a, "supplyAmount")?) {
        (Some(t), Some(x)) if action == Action::Borrow => {
            let c = pick(&list, &t, p, collateral)?;
            Some((c, raw(&x, c.coin.decimals).filter(|x| *x > 0).ok_or_else(|| bad("supplyAmount must be a number above 0"))?))
        }
        (None, None) => None,
        _ if action == Action::Borrow => return Err(bad("supplyToken and supplyAmount go together")),
        _ => None,
    };
    let pays = match action { Action::Supply | Action::Repay => Some(m), Action::Borrow => extra.map(|e| e.0), Action::Withdraw => None };
    let other = async { match pays.filter(|x| x.coin.kind != SUI) { Some(x) => purse(http, &wallet, &x.coin.kind).await.map(Some), None => Ok(None) } };
    let (sui, coin) = futures::join!(purse(http, &wallet, SUI), other);
    let (sui, coin) = (sui.map_err(say)?, coin.map_err(say)?);
    let holds = pays.map(|x| if x.coin.kind == SUI { sui.total } else { coin.as_ref().map_or(0, |c| c.total) });
    let elsewhere = PROJECTS.into_iter().find(|x| *x != p).map_or(String::new(), |o| format!(" For {} give protocol \"{}\".", o.name(), o.slug()));

    let shut = |x: &Market, what: &str| ToolError(format!("{} is not taking new {what} of {} right now.{elsewhere}", p.name(), x.coin.symbol));
    let mut warnings: Vec<String> = Vec::new();
    let mut about: Vec<String> = Vec::new();
    let fits = |x: &Market, v: u64| if whole(v, x.coin.decimals) > x.room { Err(ToolError(format!("{} has room for {} more {} under its deposit limit.", p.name(), crate::preview::short(x.room.max(0.0)), x.coin.symbol))) } else { Ok(()) };
    let mut steps: Vec<Do> = Vec::new();
    match action {
        Action::Supply => {
            if !m.open {
                return Err(shut(m, "deposits"));
            }
            let have = holds.unwrap_or(0);
            let free = if m.coin.kind == SUI { have.saturating_sub(SUI_KEEP) } else { have };
            let v = asked.unwrap_or(free);
            if v == 0 || v > free {
                return Err(ToolError(format!("The wallet holds {} {sym}{}.", text(have, dec), if m.coin.kind == SUI { ", and 0.03 SUI stays for the network fee" } else { "" })));
            }
            fits(m, v)?;
            steps.push(Do { action, market: m, amount: v, all });
        }
        Action::Withdraw => {
            let have = acct.deposit(m.index);
            if have == 0 {
                return Err(ToolError(format!("This wallet has no {sym} lent on {} on Sui.{elsewhere}", p.name())));
            }
            if all && !acct.debts.is_empty() && m.liq > 0.0 {
                return Err(ToolError(format!("This wallet also has a loan on {}, so not everything can be taken out. Repay it first with build_repay, or give an amount: {} {sym} is lent.", p.name(), text(have, dec))));
            }
            let v = asked.unwrap_or(have);
            if v > have {
                return Err(ToolError(format!("This wallet has {} {sym} lent on {}, less than {}.", text(have, dec), p.name(), text(v, dec))));
            }
            steps.push(Do { action, market: m, amount: v, all: all || v == have });
        }
        Action::Borrow => {
            if !m.lends {
                return Err(shut(m, "loans"));
            }
            if let Some((c, v)) = extra {
                if !c.open {
                    return Err(shut(c, "deposits"));
                }
                if c.ltv <= 0.0 {
                    return Err(ToolError(format!("{} does not count as collateral on {}.", c.coin.symbol, p.name())));
                }
                let have = holds.unwrap_or(0);
                if v > if c.coin.kind == SUI { have.saturating_sub(SUI_KEEP) } else { have } {
                    return Err(ToolError(format!("The wallet holds {} {}, not enough for this collateral.", text(have, c.coin.decimals), c.coin.symbol)));
                }
                fits(c, v)?;
                steps.push(Do { action: Action::Supply, market: c, amount: v, all: false });
            }
            let v = asked.ok_or_else(|| bad("amount must be a number: say how much to borrow"))?;
            if whole(v, dec) > m.available {
                return Err(ToolError(format!("{} can lend {} {sym} right now, less than {}.", p.name(), crate::preview::short(m.available), text(v, dec))));
            }
            steps.push(Do { action, market: m, amount: v, all: false });
        }
        Action::Repay => {
            let owe = acct.debt(m.index);
            if owe == 0 {
                return Err(ToolError(format!("This wallet owes no {sym} on {} on Sui.{elsewhere}", p.name())));
            }
            let have = holds.unwrap_or(0);
            let free = if m.coin.kind == SUI { have.saturating_sub(SUI_KEEP) } else { have };
            let all = all || asked.is_some_and(|v| v >= owe);
            // Interest keeps growing until the signature: a little more goes in and what is left comes back.
            let v = if all { owe.saturating_add(owe / 1_000 + 10) } else { asked.unwrap_or(0) };
            if free < if all { owe } else { v } {
                return Err(ToolError(format!("The wallet holds {} {sym}, less than the {} to repay. Repay part of it with amount.", text(have, dec), text(if all { owe } else { v }, dec))));
            }
            steps.push(Do { action, market: m, amount: v.min(free), all });
        }
    }

    // Suilend does not take a coin as collateral and lend it to the same account.
    if p == Project::Suilend {
        let both = |x: &Market, new: bool| if new { acct.debt(x.index) > 0 || (action == Action::Borrow && x.index == m.index) } else { acct.deposit(x.index) > 0 };
        if let Some(x) = steps.iter().find(|d| (d.action == Action::Supply && both(d.market, true)) || (d.action == Action::Borrow && both(d.market, false))) {
            return Err(ToolError(format!("Suilend does not let one account lend and owe the same coin ({}). Use another coin{}", x.market.coin.symbol, elsewhere.replace(" For ", ", or for "))));
        }
    }
    let before = Health::of(&acct, &list);
    let mut then = acct.clone();
    steps.iter().for_each(|d| moved(&mut then, d));
    let after = Health::of(&then, &list);
    if action == Action::Borrow {
        let h = after.ok_or_else(|| ToolError("The price of one of these coins is not known right now, so the loan's safety cannot be checked. Try again later.".into()))?;
        let least = opt_num(a, "minHealthFactor")?.unwrap_or(1.3).max(1.05);
        if h.limit <= 0.0 {
            return Err(ToolError(format!("This wallet has no collateral on {} on Sui. Add supplyToken and supplyAmount (e.g. SUI) to supply some in the same transaction.{elsewhere}", p.name())));
        }
        let f = h.factor().unwrap_or(f64::INFINITY);
        if f < least {
            let room = ((h.limit / least - (h.weighted - whole(steps[steps.len() - 1].amount, dec) * m.price.unwrap_or(0.0) * m.weight)) / m.weight).max(0.0);
            return Err(ToolError(format!("Refused: after this loan the health factor would be {f:.2}, under {least}. At most about {} of {sym} keeps it there. Borrow less or supply more collateral (supplyToken and supplyAmount).", crate::preview::usd(room))));
        }
        if h.weighted > h.power {
            return Err(ToolError(format!("Refused: {} lends at most {} against this collateral, and this would make {}. Borrow less or supply more collateral (supplyToken and supplyAmount).", p.name(), crate::preview::usd(h.power), crate::preview::usd(h.weighted))));
        }
    }
    if action == Action::Withdraw && !acct.debts.is_empty() {
        match after.and_then(|h| h.factor()) {
            Some(f) if f < 1.05 => return Err(ToolError(format!("Refused: after this withdrawal the health factor would be {f:.2}, and under 1 the collateral is sold. Withdraw less or repay first."))),
            Some(f) if f < 1.5 => warnings.push(format!("This wallet has a loan. After this withdrawal its health factor is {f:.2}. Under 1 the collateral can be sold.")),
            Some(_) => {}
            None => return Err(ToolError("The price of one of these coins is not known right now, so the loan's safety cannot be checked. Try again later.".into())),
        }
    }

    let mut t = Ptb::default();
    let job = Job { http, wallet: crate::sui::bcs::addr(&wallet).ok_or_else(|| bad("wallet must be a Sui address"))?, markets: &list, account: &acct, sui: &sui, coin: coin.as_ref() };
    match p {
        Project::Suilend => crate::sui::suilend::add(&job, &mut t, &steps).await,
        Project::Navi => crate::sui::navi::add(&job, &mut t, &steps).await,
    }
    .map_err(say)?;
    let spent = steps.iter().filter(|d| matches!(d.action, Action::Supply | Action::Repay) && d.market.coin.kind == SUI).map(|d| d.amount).sum();
    let built = finish(http, &t, &wallet, &sui, spent).await.map_err(say)?;
    if built.sim.ok {
        proven(&built.sim, &wallet, &steps)?;
    }
    if m.supply_reward > 0.01 && action == Action::Supply {
        about.push(format!("{:.2}% of the rate is a reward paid in another coin. It can stop, and it has to be claimed on {}'s own site.", m.supply_reward, p.name()));
    }
    if action == Action::Borrow {
        warnings.push("A loan must be paid back with interest. If the collateral falls too far in price, it is sold.".into());
    }

    let human = text(steps[steps.len() - 1].amount.min(if action == Action::Repay { acct.debt(m.index) } else { u64::MAX }), dec);
    let title = match action {
        Action::Supply => format!("Lend {human} {sym} on {}", p.name()),
        Action::Withdraw => format!("Withdraw {human} {sym} from {}", p.name()),
        Action::Borrow => match &extra {
            Some((c, v)) => format!("Lend {} {} and borrow {human} {sym} on {}", text(*v, c.coin.decimals), c.coin.symbol, p.name()),
            None => format!("Borrow {human} {sym} on {}", p.name()),
        },
        Action::Repay => format!("Repay {human} {sym} on {}", p.name()),
    };
    let factor = |h: Option<Health>| h.and_then(|h| h.factor()).map(cents);
    let mut r = json!({
        "chain": crate::sui::CHAIN, "chainId": crate::sui::CHAIN_ID, "wallet": wallet, "protocol": p.name(),
        "action": match action { Action::Supply => "lend", Action::Withdraw => "withdraw", Action::Borrow => "borrow", Action::Repay => "repay" },
        "token": { "address": m.coin.kind, "symbol": sym, "decimals": dec }, "amount": human,
        "supplyApyPct": cents(m.supply_apy + m.supply_reward),
        "position": { "lentNow": text(acct.deposit(m.index), dec), "owedNow": text(acct.debt(m.index), dec), "hasDebt": !acct.debts.is_empty(), "healthFactor": factor(before), "healthFactorAfter": factor(after) },
        "warnings": warnings,
        "notes": about.into_iter().chain(["Nothing was signed or sent. Not financial advice.".to_string()]).collect::<Vec<_>>(),
    });
    if action == Action::Borrow {
        let h = after.unwrap_or_default();
        r["borrow"] = json!({ "token": sym, "amount": human, "usd": m.price.map(|x| cents(x * whole(steps[steps.len() - 1].amount, dec))), "apyPct": cents(m.borrow_apy), "rewardPct": cents(m.borrow_reward), "rate": "variable" });
        r["after"] = json!({ "collateralUsd": cents(h.collateral), "debtUsd": cents(h.debt), "healthFactor": factor(after), "collateralDropToLiquidationPct": h.factor().map(|f| num(((1.0 - 1.0 / f) * 1000.0).round() / 10.0)) });
        if let Some((c, v)) = extra {
            r["supply"] = json!({ "token": c.coin.symbol, "amount": text(v, c.coin.decimals) });
        }
        r.as_object_mut().map(|o| o.remove("supplyApyPct"));
    }
    if action == Action::Repay {
        r["debtNow"] = json!(format!("{} {sym}", text(acct.debt(m.index), dec)));
        r["repay"] = json!(if steps[0].all { "all".into() } else { human.clone() });
        r.as_object_mut().map(|o| o.remove("supplyApyPct"));
    }
    r["moves"] = match action {
        Action::Supply | Action::Repay => json!([[sym, format!("-{human}")]]),
        Action::Withdraw => json!([[sym, human]]),
        Action::Borrow => json!(extra.iter().map(|(c, v)| [c.coin.symbol.clone(), format!("-{}", text(*v, c.coin.decimals))]).chain([[sym.to_string(), human.clone()]]).collect::<Vec<_>>()),
    };
    if acct.others > 0 {
        r["notes"].as_array_mut().unwrap().push(json!(format!("This wallet has {} more {} account{} that this does not touch.", acct.others, p.name(), if acct.others == 1 { "" } else { "s" })));
    }
    let tool = match action { Action::Supply => "build_lend", Action::Withdraw => "build_withdraw", Action::Borrow => "build_borrow", Action::Repay => "build_repay" };
    Ok(crate::sui::link::answer(r, built, &title, &wallet, tool, a))
}

/// The dry run must have moved what the answer says, to the last unit but the fee: a contract that takes more, or gives
/// less, is not signed.
fn proven(s: &crate::sui::Sim, wallet: &str, steps: &[Do]) -> Result<(), ToolError> {
    let mut want: std::collections::BTreeMap<&str, (i128, i128)> = Default::default(); // lowest, highest
    for d in steps {
        let v = d.amount as i128;
        let (lo, hi) = match d.action {
            Action::Supply => (-v, -v),
            // Everything out gives a little more than was read (interest), never much less.
            Action::Withdraw => (v - v / 1_000 - 10, v + v / 100 + 10),
            Action::Borrow => (v - v / 1_000 - 10, v),
            Action::Repay => (-v, if d.all { 0 } else { -v + v / 1_000 + 10 }),
        };
        let e = want.entry(&d.market.coin.kind).or_default();
        *e = (e.0 + lo, e.1 + hi);
    }
    for (_, kind, change) in s.changes.iter().filter(|c| c.0 == wallet) {
        let (lo, hi) = want.remove(kind.as_str()).unwrap_or((0, i128::MAX));
        // The fee, and with NAVI's staked SUI a trace of rounding, come on top in SUI.
        let slack = if kind == SUI { s.fee.max(0) as i128 + 1_000 } else { 0 };
        if *change < lo - slack || *change > hi.saturating_add(if kind == SUI { 100_000_000 } else { 0 }) {
            return Err(ToolError(format!("The dry run moved another amount of {kind} than asked, so no sign link was made.")));
        }
    }
    // What should have moved did.
    if let Some((k, _)) = want.iter().find(|(_, (lo, hi))| *lo > 0 || *hi < 0) {
        return Err(ToolError(format!("The dry run did not move {k}, so no sign link was made.")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn market(index: u64, symbol: &str, kind: &str, dec: u32, price: Option<f64>, liq: f64) -> Market {
        Market { index, coin: Coin { kind: kind.into(), symbol: symbol.into(), name: symbol.into(), decimals: dec, icon: None }, price, own: None, supply_apy: 1.0, supply_reward: 0.0, borrow_apy: 2.0, borrow_reward: 0.0, supplied: 1e6, borrowed: 5e5, available: 1e5, room: 1e6, ltv: liq - 0.05, liq, weight: 1.0, open: true, lends: true, feeds: vec![], share: 1.0, pool: None, indexes: (1.0, 1.0) }
    }

    #[test]
    fn amounts_are_exact_or_refused() {
        assert_eq!((raw("1.5", 6), raw("0.000001", 6), raw("7", 0), raw("1.50", 1)), (Some(1_500_000), Some(1), Some(7), Some(15)));
        for bad in ["", ".5", "1.2345678", "-1", "1e3", "1,000", "99999999999999999999", "max", "1.2.3"] {
            assert_eq!(raw(bad, 6), None, "{bad}");
        }
        assert_eq!((text(1_500_000, 6), text(1, 9), text(0, 6), text(7, 0)), ("1.5".into(), "0.000000001".into(), "0".into(), "7".into()));
    }

    #[test]
    fn a_loan_without_a_price_is_not_judged() {
        let m = [market(0, "SUI", SUI, 9, Some(2.0), 0.75), market(7, "USDC", "0x5::usdc::USDC", 6, Some(1.0), 0.8), market(9, "ODD", "0x6::o::O", 6, None, 0.5)];
        let mut a = Account { deposits: vec![(0, 100_000_000_000)], debts: vec![(7, 75_000_000)], ..Default::default() };
        let h = Health::of(&a, &m).unwrap();
        assert_eq!((h.collateral, h.debt, h.factor()), (200.0, 75.0, Some(2.0)));
        a.debts.push((9, 1));
        assert_eq!(Health::of(&a, &m), None);
        a.debts = vec![(3, 1)]; // a market that is not in the list
        assert_eq!(Health::of(&a, &m), None);
        assert_eq!(Health::of(&Account::default(), &m).unwrap().factor(), None);
    }

    #[test]
    fn a_market_is_found_by_type_or_by_a_name_only_one_has() {
        let mut m = vec![market(0, "SUI", SUI, 9, None, 0.7), market(8, "WBTC", "0x5::a::A", 8, None, 0.0), market(32, "wBTC", "0x6::b::B", 8, None, 0.7)];
        assert_eq!(pick(&m, "0x0002::sui::SUI", Project::Navi, |x| x.open).ok().unwrap().index, 0);
        assert!(pick(&m, "wbtc", Project::Navi, |x| x.open).err().unwrap().0.contains("0x5::a::A or 0x6::b::B"));
        m[1].open = false;
        assert_eq!(pick(&m, "wbtc", Project::Navi, |x| x.open).ok().unwrap().index, 32);
        assert!(pick(&m, "PEPE", Project::Navi, |_| true).is_err());
        assert_eq!((Project::parse("NAVI"), Project::parse("Suilend"), Project::parse("aave-v3")), (Some(Project::Navi), Some(Project::Suilend), None));
    }

    #[test]
    fn a_dry_run_that_moves_something_else_is_refused() {
        let m = market(7, "USDC", "0x5::usdc::USDC", 6, Some(1.0), 0.8);
        let me = format!("0x{:0>64}", 1);
        let sim = |c: Vec<(&str, i128)>| crate::sui::Sim { ok: true, fee: 1_000_000, changes: c.into_iter().map(|(k, v)| (me.clone(), k.to_string(), v)).collect(), ..Default::default() };
        let d = |action, all| [Do { action, market: &m, amount: 1_000_000, all }];
        let ok = |s, d: &[Do]| proven(&s, &me, d).is_ok();
        assert!(ok(sim(vec![(SUI, -1_000_000), ("0x5::usdc::USDC", -1_000_000)]), &d(Action::Supply, false)));
        assert!(!ok(sim(vec![(SUI, -1_000_000), ("0x5::usdc::USDC", -1_000_001)]), &d(Action::Supply, false)));
        assert!(!ok(sim(vec![(SUI, -1_000_000)]), &d(Action::Supply, false)));
        assert!(!ok(sim(vec![(SUI, -900_000_000), ("0x5::usdc::USDC", 1_000_000)]), &d(Action::Borrow, false)));
        assert!(!ok(sim(vec![(SUI, -1_000_000), ("0x5::usdc::USDC", 900_000)]), &d(Action::Withdraw, true)));
        assert!(!ok(sim(vec![(SUI, -1_000_000), ("0x5::usdc::USDC", 1_000_000), ("0x7::x::X", -1)]), &d(Action::Borrow, false)));
        assert!(ok(sim(vec![(SUI, -1_000_000), ("0x5::usdc::USDC", -999_000)]), &d(Action::Repay, true)));
    }

    #[test]
    fn sui_is_named_by_chain_or_by_wallet() {
        let m = |v: Value| is_for_sui(v.as_object().unwrap());
        let sui = format!("0x{}", "a".repeat(64));
        assert!(m(json!({ "chain": "Sui" })) && m(json!({ "chain": -2 })) && m(json!({ "wallet": sui })));
        assert!(!m(json!({ "chain": "base", "wallet": sui })) && !m(json!({ "wallet": format!("0x{}", "a".repeat(40)) })) && !m(json!({})));
        for w in ["0x1234567890123456789012345678901234567890", "So11111111111111111111111111111111111111112", ""] {
            assert!(wallet_arg(json!({ "wallet": w }).as_object().unwrap()).is_err());
        }
    }
}
