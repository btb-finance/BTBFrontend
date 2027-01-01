//! `build_bundle`: an ordered list of build actions on one chain as one dry run and one sign link. Each action is built by
//! its own builder on top of the state the earlier ones leave (rpcpool::after), so every builder works here unchanged and a
//! step can use what an earlier one brings in ("$1.WETH", "$3.tokenId", "$net.USDC").
//!
//! The link keeps the list of actions, not only the calldata: the sign page builds it again from live balances right before
//! the signature, and after a stop halfway it builds only what is left.

use crate::outcome::{self, Line, COIN};
use crate::rpcpool::{after, Ahead};
use crate::sim::{Moved, Step};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::sync::Arc;

tokio::task_local! { static PART: (); }

/// Whether a builder runs for a bundle: it then makes no link of its own.
pub fn is_part() -> bool {
    PART.try_with(|_| ()).is_ok()
}

/// Build actions that can be part of a bundle. Left out: orders that settle off chain (sell_many), launches (they upload
/// their picture on every build), and Solana.
const BUILDERS: &[(&str, &str)] = &[
    ("swap", "build_swap"), ("add_liquidity", "build_add_liquidity"), ("manage_position", "build_manage_position"), ("lend", "build_lend"), ("borrow", "build_borrow"),
    ("repay", "build_repay"), ("withdraw", "build_withdraw"), ("vault_deposit", "build_vault_deposit"), ("vault_withdraw", "build_vault_withdraw"), ("merkl_claim", "build_merkl_claim"),
    ("launch_claim", "build_launch_claim"), ("aero_claim", "build_aero_claim"), ("aero_allocate", "build_aero_allocate"), ("btb", "build_btb"), ("btb_pair_seed", "build_btb_pair_seed"),
    ("send", "build_send"), ("tx", "build_tx"), ("bridge", "build_bridge"), ("pendle", "build_pendle"), ("morpho_loan", "build_morpho_loan"),
];
/// Actions only a bundle has.
const OWN: [&str; 4] = ["balance", "sell_all", "add_to_position", "send_all"];
const RECIPES: [&str; 11] = ["rebalance", "exit", "compound", "increase", "zap_and_stake", "claim_and_send", "split", "loop_open", "loop_close", "pt_loop_open", "pt_loop_close"];
pub(crate) const RANGE: [&str; 6] = ["rangePct", "minPrice", "maxPrice", "rangeTicks", "oneSide", "slippageBps"];
pub(crate) const MAX_ACTIONS: usize = 12;
/// The number `reference` gives for "$plan.USDC": what the plan steps before this one leave.
pub(crate) const PLAN: usize = usize::MAX;
/// What a price may do to a withdrawal between this build and the signature, when the wallet cannot cover the difference.
const DRIFT_BPS: i128 = 50;

type Res<T> = Result<T, String>;

/// What one action brought in and paid, as later ones may count on it.
#[derive(Default, Clone, Debug)]
struct Done {
    net: IndexMap<String, i128>,
    nft: Option<(String, u128)>,
}

impl Done {
    fn add(&mut self, o: &Done) {
        for (t, v) in &o.net { *self.net.entry(t.clone()).or_default() += v; }
        if o.nft.is_some() { self.nft = o.nft.clone(); }
    }
}

struct World<'a> {
    ctx: &'a Ctx<'a>,
    chain: i64,
    wallet: String,
    done: Vec<Done>,
    /// What the person put in from the wallet (zap): counts as available. By plan step (as `from` below) and pot.
    funds: IndexMap<(usize, String), IndexMap<String, i128>>,
    /// The pot each action belongs to ("" for none). An action only sees money of its own pot.
    pots: Vec<String>,
    /// What each action moved in the dry run, where `done` holds the least that is sure.
    real: Vec<IndexMap<String, i128>>,
    /// The first action of the plan step being built: "$net", sell_all, balance and send_all count from there on, so one step
    /// never uses up what another one brought in. 0 when the list is not a plan.
    from: usize,
    ahead: Vec<Value>,
    /// The block everything is read at.
    at: String,
    now: usize,
}

/// One action, built.
#[derive(Default)]
struct Built {
    label: Vec<String>,
    txs: Vec<Value>,
    results: Vec<(&'static str, Value)>,
    warnings: Vec<String>,
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn text(a: &Map<String, Value>, k: &str) -> Option<String> {
    a.get(k).and_then(|v| v.as_str().map(String::from).or_else(|| v.is_number().then(|| v.to_string()))).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn key(t: &str) -> String {
    let t = t.to_lowercase();
    if t.trim_start_matches("0x").chars().all(|c| c == '0') { COIN.into() } else { t }
}

/// "$2.USDC" as (2, "USDC"); "$net.USDC" as (0, "USDC"); "$plan.USDC" as (PLAN, "USDC").
pub(crate) fn reference(s: &str) -> Option<(usize, &str)> {
    let (n, what) = s.strip_prefix('$')?.split_once('.')?;
    let n = if n.eq_ignore_ascii_case("net") { 0 } else if n.eq_ignore_ascii_case("plan") { PLAN } else { n.parse().ok().filter(|n| *n > 0)? };
    (!what.is_empty()).then_some((n, what))
}

/// How much of the pair's surplus to swap so that both sides fit a range. `have` and `want` in base units, `price` in token1
/// per token0 (base units); `want` is any amount pair the range takes. Returns (side to sell, amount).
fn surplus(have: [f64; 2], want: [f64; 2], price: f64) -> Option<(usize, f64)> {
    const KEPT: f64 = 0.988; // 1% fee and a little slippage
    let total = have[0] * price + have[1];
    if !(total > 0.0) { return None; }
    let (side, sell) = if want[1] <= 0.0 {
        (1, have[1])
    } else if want[0] <= 0.0 {
        (0, have[0])
    } else {
        let r = want[1] / want[0];
        let keep = (have[1] + have[0] * price * KEPT) / (r + price * KEPT);
        if have[0] > keep { (0, have[0] - keep) } else { (1, (have[1] - r * have[0]) / (1.0 + KEPT * r / price)) }
    };
    let worth = if side == 0 { sell * price } else { sell };
    (sell >= 1.0 && worth / total > 0.01).then_some((side, sell))
}

impl World<'_> {
    /// Everything earlier steps of the same pot left in the wallet, plus the funds put in for it.
    fn left(&self) -> IndexMap<String, i128> {
        self.between(self.from, usize::MAX, Some(&self.pots[self.now]))
    }

    /// What the actions from `a` up to `b` leave, with the funds put in there: of one pot, or of all of them.
    fn between(&self, a: usize, b: usize, pot: Option<&str>) -> IndexMap<String, i128> {
        let mut m: IndexMap<String, i128> = IndexMap::new();
        let mine = |p: &String| pot.is_none_or(|x| x == p);
        let funds = self.funds.iter().filter(|((s, p), _)| (a..b).contains(s) && mine(p)).map(|(_, f)| f);
        for net in funds.chain(self.done.iter().zip(&self.pots).enumerate().filter(|(i, (_, p))| (a..b).contains(i) && mine(p)).map(|(_, (d, _))| &d.net)) {
            for (t, v) in net { *m.entry(t.clone()).or_default() += v; }
        }
        m.retain(|_, v| *v > 0);
        m
    }

    async fn on_top<F: Future>(&self, f: F) -> F::Output {
        after(Arc::new(Ahead { chain: self.chain, calls: self.ahead.clone(), at: self.at.clone() }), PART.scope((), f)).await
    }

    async fn meta(&self, t: &str) -> (String, u32) {
        if t == COIN { return (crate::swap::native_symbol(self.chain).into(), 18); }
        crate::swap::token_meta(self.ctx.http, self.ctx.tokens, self.chain, t).await.map(|m| (m.0, m.1)).unwrap_or(("?".into(), 18))
    }

    async fn find(&self, among: &IndexMap<String, i128>, what: &str) -> Option<String> {
        let w = key(what);
        if among.contains_key(&w) { return Some(w); }
        let coin = crate::swap::native_symbol(self.chain);
        if (w == "native" || what.eq_ignore_ascii_case(coin)) && among.contains_key(COIN) { return Some(COIN.into()); }
        for t in among.keys() {
            let s = self.meta(t).await.0;
            if s.eq_ignore_ascii_case(what) || what == "PT" && s.starts_with("PT-") { return Some(t.clone()); }
        }
        None
    }

    async fn amount(&self, t: &str, raw: i128) -> String {
        crate::builders::units(raw.max(0) as u128, self.meta(t).await.1)
    }

    async fn resolve(&self, s: &str) -> Res<Option<String>> {
        let Some((n, what)) = reference(s) else { return Ok(None) };
        let (what, raw) = what.strip_suffix(".raw").map_or((what, false), |w| (w, true));
        let all;
        let before = n == 0 || n == PLAN;
        let from = if before {
            all = if n == 0 { self.left() } else { self.between(0, self.from, None) };
            &all
        } else {
            if n > self.now { return Err(format!("{s} points to step {n}, which does not come before this one")); }
            let d = &self.done[n - 1];
            if matches!(what, "tokenId" | "positionManager") {
                let (pm, id) = d.nft.as_ref().ok_or_else(|| format!("{s}: step {n} opens no position"))?;
                return Ok(Some(if what == "tokenId" { id.to_string() } else { pm.clone() }));
            }
            &d.net
        };
        let place = if before { "the steps before leave".to_string() } else { format!("step {n} brings in") };
        let t = self.find(from, what).await.ok_or_else(|| format!("{s}: {place} no {what}"))?;
        let v = from[&t];
        if v <= 0 { return Err(format!("{s}: {place} no {what}")); }
        Ok(Some(if raw { v.to_string() } else { self.amount(&t, v).await }))
    }

    /// References anywhere in the arguments, replaced by their values.
    async fn fill(&self, v: &Value) -> Res<Value> {
        Ok(match v {
            Value::String(s) => self.resolve(s).await?.map_or_else(|| v.clone(), Value::String),
            Value::Array(l) => {
                let mut o = Vec::new();
                for x in l { o.push(Box::pin(self.fill(x)).await?); }
                Value::Array(o)
            }
            Value::Object(m) => {
                let mut o = Map::new();
                for (k, x) in m { o.insert(k.clone(), Box::pin(self.fill(x)).await?); }
                Value::Object(o)
            }
            _ => v.clone(),
        })
    }

    async fn call(&self, tool: &'static str, mut args: Map<String, Value>) -> Res<Value> {
        if !(tool == "build_bridge") { args.insert("chain".into(), json!(self.chain.to_string())); }
        args.insert("wallet".into(), json!(self.wallet));
        let r = self.on_top(Box::pin(crate::tools::call_legacy(tool, &args, self.ctx))).await.map_err(|e| e.0)?;
        if r["chainId"].as_i64() != Some(self.chain) {
            return Err("it is on another chain: a bundle stays on one".into());
        }
        // A builder that already knows why it cannot work says it better than a revert.
        if r["balanceOk"] == false || r["missingTokens"].as_array().is_some_and(|m| !m.is_empty()) {
            return Err(r["simulation"]["reason"].as_str().unwrap_or("the wallet does not hold enough at this point").to_string());
        }
        Ok(r)
    }

    /// Dry runs a builder's transactions on top of the earlier steps, then counts them as done.
    async fn take(&mut self, tool: &'static str, r: Value, b: &mut Built) -> Res<()> {
        let txs: Vec<Value> = r["transactions"].as_array().cloned().unwrap_or_default();
        if txs.is_empty() {
            return Err(r["signLinkWithheld"].as_str().or(r["note"].as_str()).unwrap_or("there is nothing to sign").to_string());
        }
        if let Some(t) = txs.iter().find(|t| unlimited(t["data"].as_str().unwrap_or(""))) {
            return Err(format!("\"{}\" is an unlimited approval; a bundle only takes exact amounts", t["label"].as_str().unwrap_or("approve")));
        }
        let own: Vec<(String, String, u128)> = txs.iter().map(|t| (t["to"].as_str().unwrap_or("").into(), t["data"].as_str().unwrap_or("0x").into(), outcome::u(&t["value"]))).collect();
        let steps: Vec<Step> = own.iter().map(|(t, d, v)| Step { to: t, data: d, value: *v }).collect();
        let (sims, moved) = self.on_top(crate::sim::run(self.ctx.http, self.chain, &self.wallet, &steps)).await.ok_or("the dry run did not answer; try again in a moment")?;
        if let Some((i, bad)) = sims.iter().enumerate().find(|(_, s)| s["status"] != "passed") {
            return Err(format!("\"{}\" would fail: {}", txs[i]["label"].as_str().unwrap_or("a transaction"), bad["reason"].as_str().unwrap_or("no reason given")));
        }
        self.ahead.extend(own.iter().map(|(t, d, v)| {
            let mut c = json!({ "from": self.wallet, "to": t, "data": d });
            if *v > 0 { c["value"] = json!(format!("0x{v:x}")); }
            c
        }));
        let d = self.safe(tool, &r, &moved).await;
        for (t, v) in &moved.net { *self.real[self.now].entry(key(t)).or_default() += v; }
        self.done[self.now].add(&d);
        b.warnings.extend(outcome::texts(&r).into_iter().filter(|w| !b.warnings.contains(w)).collect::<Vec<_>>());
        b.txs.extend(txs);
        b.results.push((tool, r));
        Ok(())
    }

    /// What later steps may count on. A swap: its guaranteed minimum. A withdrawal from a pool: a little less than today's
    /// amounts, as the price moves until it is signed. The full amount where the wallet's own balance covers the difference.
    async fn safe(&self, tool: &str, r: &Value, m: &Moved) -> Done {
        let mut d = Done { net: m.net.iter().map(|(t, v)| (key(t), *v)).collect(), nft: m.nft_in.iter().find(|n| n.2).or(m.nft_in.first()).map(|n| (n.0.clone(), n.1)) };
        for (t, v) in d.net.iter_mut().filter(|(_, v)| **v > 0) {
            let cut = match tool {
                "build_swap" if r["quote"]["amountIn"] != r["quote"]["minReceived"] => r["quote"]["slippageBps"].as_i64().unwrap_or(50) as i128,
                "build_pendle" => r["quote"]["slippageBps"].as_i64().unwrap_or(50) as i128,
                "build_manage_position" if r["receive"].is_object() => {
                    let s = self.meta(t).await.0;
                    if r["receive"].get(&s).is_some() { DRIFT_BPS } else { 0 }
                }
                _ => 0,
            };
            let gap = *v * cut / 10_000;
            if gap == 0 { continue; }
            // With pots in the list the rest of the wallet may be another pot's money: it never covers a difference.
            if self.pots.iter().any(|p| !p.is_empty()) { *v -= gap; continue; }
            let held = self.on_top(async { if t == COIN { Ok(crate::builders::native_balance(self.ctx.http, self.chain, &self.wallet).await) } else { crate::builders::balance_of(self.ctx.http, self.chain, t, &self.wallet).await } }).await.unwrap_or(0);
            if (held as i128) - *v < gap { *v -= gap; }
        }
        d
    }

    async fn swap(&mut self, from: &str, to: &str, raw: i128, a: &Map<String, Value>, b: &mut Built) -> Res<()> {
        let name = |t: &str| if t == COIN { "ETH".to_string() } else { t.to_string() };
        let mut args = obj(json!({ "tokenIn": name(from), "tokenOut": name(to), "amount": self.amount(from, raw).await }));
        if let Some(s) = a.get("slippageBps") { args.insert("slippageBps".into(), s.clone()); }
        Box::pin(self.plain("build_swap", args, b)).await
    }

    /// The pool side a `balance` or a deposit works for: its tokens, ticks and price.
    async fn target(&self, a: &Map<String, Value>) -> Res<([String; 2], [i32; 2], f64)> {
        let http = self.ctx.http;
        if let Some(id) = text(a, "tokenId") {
            let id: u128 = id.parse().map_err(|_| "tokenId must be a number")?;
            let p = self.on_top(crate::positions::manage::place(http, self.chain, &self.wallet, id, text(a, "positionManager").as_deref())).await.map_err(|e| e.0)?;
            return Ok((p.tokens, p.ticks, p.sqrt_price));
        }
        let pool = text(a, "pool").ok_or("pool is required")?;
        let mut sides: Vec<String> = crate::pools::find_pool(&self.ctx.snap.pools, Some(&self.chain.to_string()), &pool).or_else(|| crate::pools::find_pool(&self.ctx.snap.pools, None, &pool)).map(|p| p.tokens().to_vec()).unwrap_or_default();
        if sides.len() != 2 {
            let at = pool.rsplit(':').next().unwrap_or(&pool).to_string();
            let sel = |s: &str| crate::launchpads::unhex(&crate::launchpads::selector(s));
            let r = crate::positions::mc(http, self.chain, &[(at.clone(), sel("token0()")), (at, sel("token1()"))]).await;
            sides = r.iter().flatten().filter(|x| x.len() >= 32).map(|x| format!("0x{}", x[12..32].iter().map(|y| format!("{y:02x}")).collect::<String>())).collect();
        }
        if sides.len() != 2 { return Err("BTB could not read this pool's two tokens".into()); }
        let mut last = String::new();
        // A range on one side of the price only takes that side's token: ask with the other one then.
        for t in &sides {
            let mut args = self.deposit_args(a, &pool);
            args.insert("token".into(), json!(t));
            args.insert("amount".into(), json!("1"));
            args.insert("wallet".into(), json!(self.wallet));
            args.insert("chain".into(), json!(self.chain.to_string()));
            match self.on_top(Box::pin(crate::tools::call_legacy("build_add_liquidity", &args, self.ctx))).await {
                Ok(r) => {
                    let toks: Vec<String> = r["deposit"].as_object().into_iter().flatten().filter_map(|(_, v)| v["address"].as_str().map(String::from)).collect();
                    let (Some(p), Some(lo), Some(hi), [t0, t1]) = (r["price1Per0"].as_f64(), r["range"]["tickLower"].as_i64(), r["range"]["tickUpper"].as_i64(), &toks[..]) else { return Err("BTB could not read this pool's price".into()) };
                    let (d0, d1) = (self.meta(&key(t0)).await.1, self.meta(&key(t1)).await.1);
                    return Ok(([t0.clone(), t1.clone()], [lo as i32, hi as i32], (p * 10f64.powi(d1 as i32 - d0 as i32)).sqrt() * 2f64.powi(96)));
                }
                Err(e) => last = e.0,
            }
        }
        Err(last)
    }

    fn deposit_args(&self, a: &Map<String, Value>, pool: &str) -> Map<String, Value> {
        let mut m: Map<String, Value> = RANGE.iter().filter_map(|k| a.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        m.insert("pool".into(), json!(pool));
        m
    }

    /// Swaps what is there into the two tokens of a range, in the share it takes.
    async fn balance(&mut self, a: &Map<String, Value>, b: &mut Built) -> Res<()> {
        let (tokens, ticks, sqrt) = self.target(a).await?;
        let t = [key(&tokens[0]), key(&tokens[1])];
        let price = (sqrt / 2f64.powi(96)).powi(2);
        let want = share(sqrt, ticks);
        let extras: Vec<(String, i128)> = self.left().into_iter().filter(|(k, _)| !t.contains(k)).collect();
        let px = crate::portfolio::prices(self.ctx.http, &extras.iter().map(|(k, _)| (self.chain, k.clone())).collect::<Vec<_>>()).await;
        for (from, raw) in extras {
            let (sym, dec) = self.meta(&from).await;
            if outcome::of(self.ctx.http, self.chain, &from, &sym).await.is_some() { continue; }
            if px.get(&(self.chain, from.clone())).is_some_and(|p| p * raw as f64 / 10f64.powi(dec as i32) < 0.05) { continue; }
            // With the pair's tokens there as well: all of it into the side that is short, and one more swap evens it out.
            let now = self.left();
            let have = [0, 1].map(|i| now.get(&t[i]).copied().unwrap_or(0) as f64);
            let part = if have[0] * price + have[1] > 0.0 && want[0] > 0.0 && want[1] > 0.0 { if have[0] * want[1] < have[1] * want[0] { 1.0 } else { 0.0 } } else { want[0] * price / (want[0] * price + want[1]) };
            let first = if part > 0.98 { raw } else if part < 0.02 { 0 } else { (raw as f64 * part) as i128 };
            for (to, x) in [(&t[0], first), (&t[1], raw - first)] {
                if x > 0 && let Err(e) = self.swap(&from, to, x, a, b).await {
                    if self.funds.get(&(self.from, self.pots[self.now].clone())).is_some_and(|f| f.contains_key(&from)) { return Err(e); }
                    b.warnings.push(format!("{sym} could not be sold and stays in the wallet."));
                }
            }
        }
        let left = self.left();
        let have = [0, 1].map(|i| left.get(&t[i]).copied().unwrap_or(0) as f64);
        if let Some((side, sell)) = surplus(have, want, price) {
            // Never a unit more than there is: a float rounds up now and then.
            self.swap(&t[side], &t[1 - side], (sell as i128).min(left.get(&t[side]).copied().unwrap_or(0)), a, b).await?;
        }
        Ok(())
    }

    /// Sells everything the earlier steps brought in for one token.
    async fn sell_all(&mut self, a: &Map<String, Value>, b: &mut Built) -> Res<()> {
        let want = text(a, "tokenOut").ok_or("tokenOut is required")?;
        let to = crate::swap::resolve_token(self.ctx.http, self.ctx.tokens, &want, &self.chain.to_string()).await.map_err(|e| e.0)?;
        let to = if crate::builders::is_addr(&to) { key(&to) } else { COIN.to_string() };
        for (from, raw) in self.left() {
            if from == to { continue; }
            let sym = self.meta(&from).await.0;
            // A debt or a deposit is not a token to sell.
            if outcome::of(self.ctx.http, self.chain, &from, &sym).await.is_some() { continue; }
            if let Err(e) = self.swap(&from, &to, raw, a, b).await {
                b.warnings.push(format!("{sym} could not be sold and stays in the wallet ({}).", e.chars().take(120).collect::<String>()));
            }
        }
        Ok(())
    }

    /// The most the wallet can put in from what the earlier steps left, a hair less so rounding never asks for more.
    async fn have(&self, tokens: &[String; 2], v4_bps: i128) -> [u128; 2] {
        let left = self.left();
        [0, 1].map(|i| (left.get(&key(&tokens[i])).copied().unwrap_or(0).max(0) * (100_000 - 1 - v4_bps * 10) / 100_000) as u128)
    }

    async fn action(&mut self, name: &str, args: &Map<String, Value>) -> Res<Built> {
        let mut b = Built::default();
        match name {
            "balance" => self.balance(args, &mut b).await?,
            "sell_all" => self.sell_all(args, &mut b).await?,
            "send_all" => {
                let to = text(args, "to").ok_or("to is required")?;
                for (t, raw) in self.left() {
                    let sym = self.meta(&t).await.0;
                    // A debt or a deposit is not a token to send.
                    if outcome::of(self.ctx.http, self.chain, &t, &sym).await.is_some() { continue; }
                    let token = if t == COIN { "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee" } else { t.as_str() };
                    self.plain("build_send", obj(json!({ "token": token, "amount": self.amount(&t, raw).await, "to": to })), &mut b).await?;
                }
                if b.txs.is_empty() { return Err("the steps before bring in nothing to send".into()); }
            }
            "add_to_position" => {
                let a = obj(self.fill(&Value::Object(args.clone())).await?);
                let id: u128 = text(&a, "tokenId").and_then(|x| x.parse().ok()).ok_or("tokenId is required")?;
                let pm = text(&a, "positionManager");
                let place = self.on_top(crate::positions::manage::place(self.ctx.http, self.chain, &self.wallet, id, pm.as_deref())).await.map_err(|e| e.0)?;
                let have = self.have(&place.tokens, 0).await;
                let bps = a.get("slippageBps").and_then(|v| v.as_u64()).unwrap_or(if self.chain == 4663 { 500 } else { 50 }).clamp(1, 3000) as u32;
                let r = self.on_top(crate::positions::manage::build_increase(self.ctx.http, self.chain, &self.wallet, id, pm.as_deref(), have, bps)).await.map_err(|e| e.0)?;
                b.label.push(format!("Add to position #{id}"));
                self.take("build_add_liquidity", r, &mut b).await?;
            }
            "add_liquidity" if args.get("amount").and_then(|v| v.as_str()) == Some("$net") => {
                let (tokens, ticks, sqrt) = self.target(args).await?;
                let pool = text(args, "pool").unwrap_or_default();
                let v4 = pool.rsplit(':').next().is_some_and(|p| p.len() == 66);
                let bps = args.get("slippageBps").and_then(|v| v.as_i64()).unwrap_or(if self.chain == 4663 { 500 } else { 50 }) as i128;
                let have = self.have(&tokens, if v4 { bps + 10 } else { 0 }).await;
                let (fit, _) = crate::builders::fit_deposit(sqrt, ticks, have, 50);
                let side = if fit[0] > 0 && fit[0] == have[0] { 0 } else { 1 };
                if fit[side] == 0 { return Err("the earlier steps leave nothing this range can take".into()); }
                let mut m = self.deposit_args(args, &pool);
                m.insert("token".into(), json!(tokens[side]));
                m.insert("amount".into(), json!(self.amount(&key(&tokens[side]), fit[side] as i128).await));
                self.plain("build_add_liquidity", m, &mut b).await?;
            }
            _ if crate::loops::STEPS.contains(&name) => {
                let a = obj(self.fill(&Value::Object(args.clone())).await?);
                let did: Vec<_> = self.done[..self.now].iter().map(|d| &d.net).collect();
                match self.on_top(Box::pin(crate::loops::step(name, &a, &did, self.chain, &self.wallet, self.ctx))).await? {
                    crate::loops::Next::Build(tool, a) => self.plain(tool, a, &mut b).await?,
                    crate::loops::Next::Sign(r, label) => { b.label.push(label); self.take("build_tx", r, &mut b).await?; }
                }
            }
            "pendle" => {
                let mut a = obj(self.fill(&Value::Object(args.clone())).await?);
                a.insert("chain".into(), json!(self.chain.to_string()));
                let p = self.on_top(crate::pendle_build::around(&a, &self.wallet, &self.done[self.now].net, self.ctx)).await.map_err(|e| e.0)?;
                let buy = text(&a, "action").is_none_or(|x| x.eq_ignore_ascii_case("buy"));
                let swapped = p.before.is_some() || self.done[self.now].net.get(&p.leg).is_some_and(|v| *v > 0);
                if let Some(s) = p.before { self.plain("build_swap", s, &mut b).await?; }
                if buy && swapped { a.insert("amount".into(), json!(self.amount(&p.leg, self.done[self.now].net.get(&p.leg).copied().unwrap_or(0)).await)); }
                a.insert("token".into(), json!(p.leg));
                if p.trade { self.plain("build_pendle", a.clone(), &mut b).await?; }
                if let Some(to) = p.after { self.swap(&p.leg, &to, self.done[self.now].net.get(&p.leg).copied().unwrap_or(0), &a, &mut b).await?; }
                let said = crate::pendle_build::with_swap(&mut b.results);
                b.warnings.extend(said.into_iter().filter(|w| !b.warnings.contains(w)).collect::<Vec<_>>());
            }
            _ => {
                let tool = BUILDERS.iter().find(|x| x.0 == name).ok_or_else(|| format!("\"{name}\" is not an action a bundle can take"))?.1;
                let mut a = obj(self.fill(&Value::Object(args.clone())).await?);
                a.remove("pot");
                self.plain(tool, a, &mut b).await?;
            }
        }
        Ok(b)
    }

    async fn plain(&mut self, tool: &'static str, a: Map<String, Value>, b: &mut Built) -> Res<()> {
        // Routes are quoted on today's pools; an earlier step may have taken liquidity out of one (closing the position
        // there). When that makes a swap fail, it is routed once more around the DEXes it used.
        let mut avoid = String::new();
        loop {
            // A list with several swaps can meet the route service's rate limit: a short wait and it answers again.
            let mut r = crate::swap::steady(avoid.clone(), self.call(tool, a.clone())).await;
            for wait in [1500, 4000, 7000] {
                if !r.as_ref().err().is_some_and(|e| e.contains("KyberSwap 429")) { break; }
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                r = crate::swap::steady(avoid.clone(), self.call(tool, a.clone())).await;
            }
            let r = r?;
            let title = r["preview"]["title"].as_str().unwrap_or("Contract call").split(" on KyberSwap").next().unwrap_or("").to_string();
            let used = r["quote"]["route"].as_str().unwrap_or("").split([' ', '/', '·']).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(",");
            match self.take(tool, r, b).await {
                Err(_) if tool == "build_swap" && avoid.is_empty() && !used.is_empty() => avoid = used,
                Err(e) => return Err(e),
                Ok(()) => { b.label.push(title); return Ok(()); }
            }
        }
    }
}

/// The amounts of both tokens a range takes together at a price; only their ratio means anything.
fn share(sqrt: f64, ticks: [i32; 2]) -> [f64; 2] {
    let at = |t: i32| 1.0001f64.powf(t as f64 / 2.0);
    let (lo, hi) = (at(ticks[0]), at(ticks[1]));
    let s = (sqrt / 2f64.powi(96)).clamp(lo, hi);
    [(hi - s) / (s * hi), s - lo]
}

/// An ERC-20 approve or increaseAllowance for more than any real balance, or setApprovalForAll(…, true).
fn unlimited(data: &str) -> bool {
    let d = data.trim_start_matches("0x").to_lowercase();
    let big = |w: Option<&str>| w.is_some_and(|w| w.starts_with(|c| c != '0'));
    match d.get(..8) {
        Some("095ea7b3" | "39509351") => big(d.get(72..73)),
        Some("a22cb465") => d.get(72..136).is_some_and(|w| w.ends_with('1')),
        _ => false,
    }
}

// ---- the list of actions ----

/// Each entry as {"do": name, "args": {...}}. `action` works for `do`; without `args`, the other fields are the arguments.
pub(crate) fn listed(v: &Value) -> Result<Vec<Value>, ToolError> {
    let l = v.as_array().filter(|l| !l.is_empty()).ok_or_else(|| bad("actions must be a list such as [{\"do\":\"swap\",\"args\":{...}}], or give a recipe"))?;
    if l.len() > MAX_ACTIONS {
        return Err(bad(format!("A bundle takes up to {MAX_ACTIONS} actions")));
    }
    let mut out = Vec::new();
    for (i, x) in l.iter().enumerate() {
        let from = if x["do"].is_string() { "do" } else { "action" };
        let name = x[from].as_str().unwrap_or("").trim().trim_start_matches("build_").trim_start_matches("build.").to_string();
        if !BUILDERS.iter().any(|b| b.0 == name) && !OWN.contains(&name.as_str()) && !crate::loops::STEPS.contains(&name.as_str()) {
            return Err(bad(format!("Step {}: \"{name}\" cannot be part of a bundle. Use one of: {}", i + 1, BUILDERS.iter().map(|b| b.0).chain(OWN).collect::<Vec<_>>().join(", "))));
        }
        if name == "bridge" && i + 1 != l.len() {
            return Err(bad("A bridge must be the last action: what arrives on the other chain needs a second link once it is there"));
        }
        let args = match x["args"].as_object() { Some(m) => m.clone(), None => { let mut m = obj(x.clone()); m.remove(from); m } };
        out.push(json!({ "do": name, "args": args }));
    }
    Ok(out)
}

pub(crate) fn yes(a: &Map<String, Value>, k: &str, or: bool) -> bool {
    a.get(k).and_then(|v| v.as_bool().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(or)
}

/// A recipe written out as actions, so the same list can be shown, signed and continued.
pub(crate) async fn recipe(name: &str, a: &Map<String, Value>, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<(String, Vec<Value>), ToolError> {
    let ids: Vec<String> = match a.get("tokenIds").and_then(|v| v.as_array()) { Some(l) => l.iter().filter_map(|x| x.as_str().map(String::from).or_else(|| x.as_u64().map(|n| n.to_string()))).collect(), None => text(a, "tokenId").into_iter().collect() };
    let pm = text(a, "positionManager");
    let mut range: Map<String, Value> = RANGE.iter().filter_map(|k| a.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
    // `positions` names each one with its own contract: numbers alone repeat between DEXes.
    let chosen: Vec<(String, Option<String>)> = match a.get("positions").and_then(|v| v.as_array()) {
        Some(l) => l.iter().filter_map(|x| { let x = x.as_object()?; Some((text(x, "tokenId")?, text(x, "positionManager"))) }).collect(),
        None => ids.iter().map(|i| (i.clone(), pm.clone())).collect(),
    };
    let of = |(id, pm): &(String, Option<String>), act: &str| { let mut m = obj(json!({ "tokenId": id, "action": act })); if let Some(p) = pm { m.insert("positionManager".into(), json!(p)); } m };
    let which = |n: usize| if n == 1 { format!("position #{}", chosen[0].0) } else { format!("{n} positions") };
    let position = |id: &str, act: &str| { let mut m = obj(json!({ "tokenId": id, "action": act })); if let Some(p) = &pm { m.insert("positionManager".into(), json!(p)); } m };
    let manage = |id: &str, act: &str| json!({ "do": "manage_position", "args": position(id, act) });
    let id = || ids.first().cloned().ok_or_else(|| bad("tokenId is required: the position's number, from wallet.positions"));
    let place = |id: String| { let pm = pm.clone(); async move { crate::positions::manage::place(ctx.http, chain, wallet, id.parse().map_err(|_| bad("tokenId must be a number"))?, pm.as_deref()).await } };
    let restake = json!({ "do": "manage_position", "args": { "tokenId": "$PREV.tokenId", "positionManager": "$PREV.positionManager", "action": "stake" } });
    let staked_from = |n: usize| serde_json::from_str::<Value>(&restake.to_string().replace("$PREV", &format!("${n}"))).unwrap();
    let on = crate::portfolio::chain_label(chain).to_lowercase().replace(' ', "");
    match name {
        "pt_loop_open" | "pt_loop_close" => crate::pt_loop::recipe(name, a, chain, wallet, ctx).await,
        "rebalance" => {
            let id = id()?;
            let p = place(id.clone()).await?;
            // No new range given: as wide as the old one, around the price now.
            if !["rangePct", "minPrice", "maxPrice", "rangeTicks"].iter().any(|k| range.contains_key(*k)) {
                let pct = (1.0001f64.powf((p.ticks[1] - p.ticks[0]) as f64 / 2.0) - 1.0) * 100.0;
                range.insert("rangePct".into(), json!((pct * 100.0).round().max(10.0) / 100.0));
            }
            range.insert("pool".into(), json!(format!("{on}:{}", p.pool)));
            let mut l = vec![manage(&id, "close")];
            if yes(a, "swap", true) { l.push(json!({ "do": "balance", "args": range })); }
            range.insert("amount".into(), json!("$net"));
            l.push(json!({ "do": "add_liquidity", "args": range }));
            if yes(a, "restake", p.staked) { l.push(staked_from(l.len())); }
            Ok((format!("Move position #{id} to a new range"), l))
        }
        "exit" => {
            if chosen.is_empty() { id()?; }
            let out = text(a, "tokenOut").ok_or_else(|| bad("tokenOut is required: the one token to end up with"))?;
            let mut l: Vec<Value> = chosen.iter().map(|c| json!({ "do": "manage_position", "args": of(c, "close") })).collect();
            let mut sell = obj(json!({ "tokenOut": out }));
            if let Some(s) = a.get("slippageBps") { sell.insert("slippageBps".into(), s.clone()); }
            l.push(json!({ "do": "sell_all", "args": sell }));
            let to = text(a, "to").or(text(a, "sendTo"));
            if let Some(to) = &to { l.push(json!({ "do": "send", "args": { "token": out, "amount": format!("$net.{out}"), "to": to } })); }
            if l.len() > MAX_ACTIONS { return Err(bad(format!("A bundle takes up to {} positions at once", MAX_ACTIONS - 2))); }
            Ok((format!("Close {} into {out}{}", which(chosen.len()), if to.is_some() { " and send it" } else { "" }), l))
        }
        "claim_and_send" => {
            if chosen.is_empty() { id()?; }
            let to = text(a, "to").or(text(a, "sendTo")).ok_or_else(|| bad("to is required: the address that receives it"))?;
            // By its address: another token of the same name must never be the one that is sent.
            let out = match text(a, "tokenOut") { Some(o) => Some(crate::swap::resolve_token(ctx.http, ctx.tokens, &o, &chain.to_string()).await?), None => None };
            if chosen.len() > MAX_ACTIONS - 2 { return Err(bad(format!("A bundle takes up to {} positions at once", MAX_ACTIONS - 2))); }
            let found = futures::future::join_all(chosen.iter().map(|(i, pm)| async move {
                crate::positions::manage::place(ctx.http, chain, wallet, i.parse().map_err(|_| bad("tokenId must be a number"))?, pm.as_deref()).await
            })).await;
            let mut l = Vec::new();
            for (c, p) in chosen.iter().zip(found) {
                // A staked position earns its gauge's rewards, not the pool's fees.
                let mut m = of(c, if p?.staked { "claim" } else { "collect" });
                if m["action"] == "collect" && out.as_deref().is_some_and(crate::builders::is_native_name) { m.insert("receiveAs".into(), json!("native")); }
                l.push(json!({ "do": "manage_position", "args": m }));
            }
            if let Some(out) = &out {
                let mut sell = obj(json!({ "tokenOut": out }));
                if let Some(s) = a.get("slippageBps") { sell.insert("slippageBps".into(), s.clone()); }
                l.push(json!({ "do": "sell_all", "args": sell }));
                l.push(json!({ "do": "send", "args": { "token": out, "amount": format!("$net.{out}"), "to": to } }));
            } else {
                l.push(json!({ "do": "send_all", "args": { "to": to } }));
            }
            Ok((format!("Claim from {} and send it", which(chosen.len())), l))
        }
        "compound" => {
            let id = id()?;
            let p = place(id.clone()).await?;
            if p.v4 { return Err(ToolError("Compounding a Uniswap V4 position is not built here yet. The recipe \"rebalance\" closes it and opens it again with its fees.".into())); }
            let mut l = vec![manage(&id, if p.staked { "unstake" } else { "collect" })];
            let mut b = position(&id, "");
            b.remove("action");
            if let Some(s) = a.get("slippageBps") { b.insert("slippageBps".into(), s.clone()); }
            l.push(json!({ "do": "balance", "args": b }));
            l.push(json!({ "do": "add_to_position", "args": b }));
            if yes(a, "restake", p.staked) { l.push(manage(&id, "stake")); }
            Ok((format!("Compound position #{id}"), l))
        }
        "increase" => {
            let id = id()?;
            let (Some(token), Some(amount)) = (text(a, "token"), text(a, "amount")) else { return Err(bad("token and amount are required: what to add to the position")) };
            let p = place(id.clone()).await?;
            if p.v4 { return Err(ToolError("Adding to a Uniswap V4 position is not built here yet. A new position in the same range (build_add_liquidity) does the same.".into())); }
            let mut b = position(&id, "");
            b.remove("action");
            if let Some(s) = a.get("slippageBps") { b.insert("slippageBps".into(), s.clone()); }
            let mut first = b.clone();
            first.insert("funds".into(), json!({ "token": token, "amount": amount }));
            // The swap comes before the unstaking: rewards paid out there stay in the wallet.
            let mut l = vec![json!({ "do": "balance", "args": first })];
            if p.staked { l.push(manage(&id, "unstake")); }
            l.push(json!({ "do": "add_to_position", "args": b }));
            if yes(a, "restake", p.staked) { l.push(manage(&id, "stake")); }
            Ok((format!("Add {amount} {} to position #{id}", if crate::builders::is_addr(&token) { "of a token" } else { &token }), l))
        }
        "zap_and_stake" => {
            let (Some(pool), Some(token), Some(amount)) = (text(a, "pool"), text(a, "token"), text(a, "amount")) else { return Err(bad("pool, token and amount are required")) };
            range.insert("pool".into(), json!(pool));
            let mut first = range.clone();
            first.insert("funds".into(), json!({ "token": token, "amount": amount }));
            range.insert("amount".into(), json!("$net"));
            let mut l = vec![json!({ "do": "balance", "args": first }), json!({ "do": "add_liquidity", "args": range })];
            if yes(a, "stake", true) { l.push(staked_from(2)); }
            Ok((format!("Open a position with {amount} {token}{}", if l.len() == 3 { " and stake it" } else { "" }), l))
        }
        "split" => crate::split::recipe(a, chain, wallet, ctx).await,
        _ if crate::loops::RECIPES.contains(&name) => crate::loops::recipe(name, a, chain, wallet, ctx).await,
        _ => Err(bad(format!("recipe must be one of {}", RECIPES.join(", ")))),
    }
}

// ---- building ----

/// The pot of an action: money kept apart from the other actions' ("" for none).
pub(crate) fn pot(x: &Value) -> String {
    x["args"]["pot"].as_str().unwrap_or("").to_string()
}

/// The first token a pot spent more of than it was given and earned: that would be someone else's money.
fn overdrawn(own: &IndexMap<String, i128>, done: &[Done], pots: &[String], p: &str) -> Option<(String, i128)> {
    let mut m = own.clone();
    for (d, _) in done.iter().zip(pots).filter(|x| x.1 == p) {
        for (t, v) in &d.net { *m.entry(t.clone()).or_default() += v; }
    }
    m.into_iter().find(|x| x.1 < 0)
}

/// The first action of the plan step an action belongs to; 0 when the list is not a plan.
pub(crate) fn scope(x: &Value) -> usize {
    x["from"].as_u64().unwrap_or(0) as usize
}

/// Money put in from the wallet itself (`funds` of a balance action), in base units.
async fn funds(l: &[Value], chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<IndexMap<String, i128>, ToolError> {
    let mut out = IndexMap::new();
    for x in l {
        let f = &x["args"]["funds"];
        let (Some(t), Some(n)) = (f["token"].as_str(), f["amount"].as_str().map(String::from).or_else(|| f["amount"].as_f64().map(|n| n.to_string()))) else { continue };
        let a = crate::swap::resolve_token(ctx.http, ctx.tokens, t, &chain.to_string()).await?;
        let native = !crate::builders::is_addr(&a) || key(&a) == COIN;
        let raw = if native { crate::builders::parse_units(&n, 18)? } else {
            let dec = crate::builders::decimals(ctx.http, chain, &a).await?;
            if n.eq_ignore_ascii_case("max") { crate::builders::balance_of(ctx.http, chain, &a, wallet).await? } else if crate::builders::is_decimal(&n) { crate::builders::parse_units(&n, dec)? } else { return Err(bad("amount must be a plain number or \"max\"")) }
        };
        *out.entry(if native { COIN.into() } else { key(&a) }).or_insert(0) += raw as i128;
    }
    Ok(out)
}

/// The block to read everything at: nearly the newest, so every node has it, and not before `floor`.
async fn block(http: &reqwest::Client, chain: i64, floor: u128) -> String {
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] }), std::time::Duration::from_secs(8)).await.unwrap_or_default();
    match outcome::u(&r["result"]) { 0 => "latest".into(), n => format!("0x{:x}", n.saturating_sub(2).max(floor)) }
}

struct Whole {
    /// What each action left, by its number: a batch's receipt cannot tell its actions apart later.
    done: Vec<Done>,
    /// (action number from 0, its label, its transactions)
    parts: Vec<(usize, String, Built)>,
    sims: Vec<Value>,
    lines: Vec<Line>,
    moved: Moved,
    /// What went into a position: (action number, its name, the tokens).
    added: Vec<(usize, String, Vec<Line>)>,
    /// Symbol and decimals of every token an action moved.
    names: IndexMap<String, (String, u32)>,
    /// The lender tokens among them.
    of: std::collections::HashMap<String, outcome::Of>,
    /// What each action moved in the dry run, and dollars per whole token where a price is known.
    real: Vec<IndexMap<String, i128>>,
    px: IndexMap<String, f64>,
    /// What a loop leaves on the lending market (src/loops.rs); null for every other list.
    after: Value,
}

impl Whole {
    /// The one token an action moved for real, as text: "0.25 USDC".
    fn moved_by(&self, i: usize, out: bool) -> Option<String> {
        let (t, v) = self.done.get(i)?.net.iter().find(|(t, v)| (**v < 0) == out && **v != 0 && !self.of.contains_key(*t))?;
        let (s, d) = self.names.get(t)?;
        Some(format!("{} {s}", outcome::say(v.unsigned_abs() as f64 / 10f64.powi(*d as i32))))
    }

    /// Token names kept with the plan: symbol, decimals, and for a lender's token what it stands for.
    fn names_json(&self) -> Map<String, Value> {
        self.names.iter().map(|(t, (s, d))| (t.clone(), json!([s, d, self.of.get(t).map(|o| if o.debt { "debt" } else { "deposit" })]))).collect()
    }

    /// A loan is told by its actions, as totals would count its bookkeeping: "Repay your 0.25 USDC loan in full and withdraw
    /// 0.000804 WETH from Aave." None for a list with other actions.
    fn loan(&self, actions: &[Value]) -> Option<String> {
        let did: Vec<crate::loops::Did> = actions.iter().enumerate().map(|(i, x)| crate::loops::Did {
            name: x["do"].as_str().unwrap_or("").into(), all: x["args"]["amount"].as_str().is_none_or(|a| a == "max"),
            moved: self.done.get(i).into_iter().flat_map(|d| &d.net).filter_map(|(t, v)| { let (s, d) = self.names.get(t)?; Some((s.clone(), *v as f64 / 10f64.powi(*d as i32), self.of.get(t).cloned())) }).collect(),
        }).collect();
        if let Some(t) = crate::loops::say(&did) { return Some(t); }
        let mut say: Vec<String> = vec![];
        for (i, x) in actions.iter().enumerate() {
            match x["do"].as_str()? {
                "swap" | "balance" | "sell_all" => {}
                "repay" => {
                    let all = x["args"]["amount"].as_str().is_none_or(|a| a == "max");
                    let v = self.moved_by(i, true)?;
                    say.push(if all { format!("repay your {v} loan in full") } else { format!("repay {v} of your loan") });
                }
                "withdraw" => say.push(format!("withdraw {} from Aave", self.moved_by(i, false)?)),
                "borrow" => say.push(format!("borrow {} from Aave", self.moved_by(i, false)?)),
                "lend" => say.push(format!("supply {} to Aave", self.moved_by(i, true)?)),
                _ => return None,
            }
        }
        let last = say.pop()?;
        let t = if say.is_empty() { last } else { format!("{} and {last}", say.join(", ")) };
        let t = format!("{}{}.", t[..1].to_uppercase(), &t[1..]);
        (t.split_whitespace().count() <= 20).then_some(t)
    }

    /// The totals without what is only left over from rounding: under 1% of what went through the wallet.
    fn felt(&self) -> Vec<Line> {
        self.lines.iter().filter(|x| {
            let through: f64 = self.done.iter().filter_map(|d| d.net.get(&x.token)).map(|v| v.unsigned_abs() as f64).sum::<f64>() / 10f64.powi(x.decimals as i32);
            x.amount.abs() >= through * 0.01
        }).cloned().collect()
    }
    /// "0.00073 WETH" for each token that went into a position.
    fn added_text(l: &[Line]) -> String {
        l.iter().map(|x| format!("{} {}", outcome::say(x.amount), x.symbol)).collect::<Vec<_>>().join(" and ")
    }
}

/// Builds the actions from `start` on, then dry runs every transaction once more in one go.
async fn run(l: &[Value], start: usize, before: Vec<Done>, floor: u128, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<Whole, ToolError> {
    let pots: Vec<String> = l.iter().map(pot).collect();
    let mut w = World { ctx, chain, wallet: wallet.to_lowercase(), done: before, funds: IndexMap::new(), pots, real: vec![IndexMap::new(); l.len()], from: 0, ahead: vec![], at: block(ctx.http, chain, floor).await, now: 0 };
    w.done.resize(l.len(), Done::default());
    let mut parts: Vec<(usize, String, Built)> = Vec::new();
    for (i, x) in l.iter().enumerate() {
        // The money each plan step puts in from the wallet, known once the steps before it are.
        if scope(x) == i || i == 0 {
            (w.from, w.now) = (scope(x), i);
            let mut own: Vec<Value> = l.iter().filter(|y| scope(y) == w.from).cloned().collect();
            if i > 0 {
                for y in own.iter_mut().filter(|y| y["args"]["funds"].is_object()) { y["args"]["funds"] = w.fill(&y["args"]["funds"]).await.map_err(|e| ToolError(format!("Step {} cannot be built, so no link was made: {e}", i + 1)))?; }
            }
            let names: indexmap::IndexSet<String> = own.iter().map(pot).collect();
            for p in names {
                let mine: Vec<Value> = own.iter().filter(|y| pot(y) == p).cloned().collect();
                let f = w.on_top(funds(&mine, chain, wallet, ctx)).await?;
                w.funds.insert((w.from, p), f);
            }
        }
        if i < start { continue; }
        w.now = i;
        let name = x["do"].as_str().unwrap_or("");
        let b = w.action(name, x["args"].as_object().unwrap_or(&Map::new())).await.map_err(|e| ToolError(format!("Step {} ({}) cannot be built, so no link was made: {e}", i + 1, name.replace('_', " "))))?;
        let label = if b.label.is_empty() { "Nothing to swap".to_string() } else { tidy(&b.label.join(", then ")) };
        parts.push((i, label, b));
    }
    for ((_, p), put) in w.funds.iter().filter(|x| !x.0.1.is_empty()) {
        if let Some((t, v)) = overdrawn(put, &w.done, &w.pots, p) {
            return Err(ToolError(format!("Part {p} would use {} {} more than its own share, so no link was made.", w.amount(&t, -v).await, w.meta(&t).await.0)));
        }
    }
    let own: Vec<(String, String, u128)> = parts.iter().flat_map(|p| &p.2.txs).map(|t| (t["to"].as_str().unwrap_or("").into(), t["data"].as_str().unwrap_or("0x").into(), outcome::u(&t["value"]))).collect();
    if own.is_empty() {
        return Err(ToolError("There is nothing to sign.".into()));
    }
    let steps: Vec<Step> = own.iter().map(|(t, d, v)| Step { to: t, data: d, value: *v }).collect();
    let after = if crate::loops::is_loop(l) {
        let results: Vec<&Value> = parts.iter().flat_map(|p| &p.2.results).map(|x| &x.1).collect();
        let before = crate::loops::health(l, chain, &w.wallet, ctx).await;
        w.on_top(Box::pin(crate::loops::end(l, &results, before, chain, &w.wallet, ctx))).await?
    } else { Value::Null };
    w.ahead.clear();
    let (sims, moved) = w.on_top(crate::sim::run(ctx.http, chain, wallet, &steps)).await.ok_or_else(|| ToolError("The dry run of the whole list did not answer, so no link was made. Try again in a moment.".into()))?;
    if let Some(at) = sims.iter().position(|s| s["status"] != "passed") {
        let mut n = 0;
        let part = parts.iter().find(|p| { n += p.2.txs.len(); at < n }).map(|p| (p.0 + 1, p.1.clone())).unwrap_or_default();
        return Err(ToolError(format!("Step {} ({}) fails when the whole list runs in order, so no link was made: {}", part.0, part.1, sims[at]["reason"].as_str().unwrap_or("no reason given"))));
    }
    let lines = outcome::lines(ctx.http, ctx.tokens, chain, wallet, &moved).await;
    let mut names: IndexMap<String, (String, u32)> = IndexMap::new();
    for t in w.done.iter().flat_map(|d| d.net.keys()) {
        if !names.contains_key(t) { names.insert(t.clone(), w.meta(t).await); }
    }
    let wrapped = crate::tokens::wrapped_native(chain).unwrap_or("").to_lowercase();
    let coin = |t: &str| (chain, if t == COIN { wrapped.clone() } else { t.to_string() });
    let px = crate::missed::trial(crate::portfolio::prices(ctx.http, &names.keys().map(|t| coin(t)).collect::<Vec<_>>())).await.0;
    let added = parts.iter().filter_map(|(i, _, b)| {
        let which = match l[*i]["do"].as_str() {
            Some("add_to_position") => format!("position #{}", text(l[*i]["args"].as_object()?, "tokenId")?),
            Some("add_liquidity") if !w.pots[*i].is_empty() => format!("the {} position", b.results.last().and_then(|r| r.1["pair"].as_str()).unwrap_or("new")),
            Some("add_liquidity") => "the new position".to_string(),
            _ => return None,
        };
        let put: Vec<Line> = w.done[*i].net.iter().filter(|(_, v)| **v < 0).filter_map(|(t, v)| {
            let (symbol, decimals) = names.get(t).cloned()?;
            let amount = v.unsigned_abs() as f64 / 10f64.powi(decimals as i32);
            Some(Line { token: t.clone(), symbol, amount, usd: px.get(&coin(t)).map(|p| p * amount), before: None, decimals, of: None })
        }).collect();
        (!put.is_empty()).then_some((*i, which, put))
    }).collect();
    let of = futures::future::join_all(names.iter().map(|(t, (s, _))| async move { Some((t.clone(), outcome::of(ctx.http, chain, t, s).await?)) })).await.into_iter().flatten().collect();
    let px: IndexMap<String, f64> = names.keys().filter_map(|t| Some((t.clone(), *px.get(&coin(t))?))).collect();
    // A deposit at a price far from the market is lost to the first trader who evens it out.
    for (i, _, b) in parts.iter_mut() {
        let Some((_, r)) = b.results.last().filter(|r| r.0 == "build_add_liquidity") else { continue };
        match crate::split::off_market(r, &px) {
            Some(x) if x > 10.0 => return Err(ToolError(format!("The {} pool (step {}) trades {} away from the market price. A deposit there would lose money at once, so no link was made. Leave this pool out.", r["pair"].as_str().unwrap_or("?"), *i + 1, format_args!("{x:.0}%")))),
            Some(x) if x > 3.0 && !b.warnings.iter().any(|w| w.contains("away from the market price")) => b.warnings.push(format!("The {} pool trades {x:.1}% away from the market price, which can cost you part of the deposit.", r["pair"].as_str().unwrap_or("?"))),
            _ => {}
        }
    }
    Ok(Whole { done: w.done, parts, sims, lines, moved, added, names, of, real: w.real, px, after })
}

/// Whether an action needs the number of a position an earlier one opens. Others open positions all the time, so that number
/// is only sure once it is on chain: such an action never goes into one transaction with the opening.
fn waits(action: &Value) -> bool {
    let t = action["args"].to_string();
    t.split('$').skip(1).any(|r| r.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(".tokenId"))
}

/// Transactions as sign link steps, each knowing which action it belongs to.
fn steps_of(w: &Whole, actions: &[Value]) -> Vec<Value> {
    let mut sims = w.sims.iter();
    w.parts.iter().flat_map(|(i, _, b)| b.txs.iter().map(move |t| (i, t))).map(|(i, t)| {
        let gas = sims.next().and_then(|s| s["gasUsed"].as_u64()).unwrap_or(0);
        json!({ "label": t["label"], "to": t["to"], "data": t["data"], "value": t["value"], "dryRun": "passed", "part": i, "waits": waits(&actions[*i]), "gas": format!("0x{:x}", gas * 13 / 10 + 21_000) })
    }).collect()
}

fn expect(d: &[Done]) -> Value {
    json!(d.iter().map(|d| d.net.iter().map(|(t, v)| (t.clone(), json!(v.to_string()))).collect::<Map<_, _>>()).collect::<Vec<_>>())
}

fn added_json(l: &[(usize, String, Vec<Line>)]) -> Value {
    json!(l.iter().flat_map(|(_, which, l)| l.iter().map(move |x| json!({ "to": which, "token": x.token, "symbol": x.symbol, "amount": x.amount }))).collect::<Vec<_>>())
}

/// The totals the person agreed to, kept to notice when a rebuild gives less, and roughly how many dollars move in all.
fn promise(l: &[Line], sent: &[(f64, String, String)], gross: f64) -> Value {
    json!({ "net": l.iter().filter(|x| x.of.is_none()).map(|x| (x.token.clone(), json!([x.symbol, x.amount, x.usd]))).collect::<Map<_, _>>(), "sent": sent.iter().map(|s| json!([s.1, s.0])).collect::<Vec<_>>(), "gross": gross })
}

/// Dollars all actions bring in together, by the prices of the tokens in the totals.
fn gross(done: &[Done], l: &[Line]) -> f64 {
    let px = |t: &str| l.iter().find(|x| x.token == t && x.amount != 0.0).and_then(|x| Some((x.usd? / x.amount, x.amount)));
    done.iter().flat_map(|d| &d.net).filter(|(_, v)| **v > 0).filter_map(|(t, v)| Some(px(t)?.0 * *v as f64 / 10f64.powi(l.iter().find(|x| x.token == *t)?.decimals as i32))).sum()
}

/// Why the new totals need another look: over 1% less in, or more out, than what was shown. The small rest a bundle leaves
/// moves by more than that on its own, so a change also has to matter next to the money that moves.
fn worse(old: &Value, new: &[Line], sent: &[(f64, String, String)]) -> Option<String> {
    for (i, o) in old["sent"].as_array().into_iter().flatten().enumerate() {
        let (was, is) = (o[1].as_f64().unwrap_or(0.0), sent.get(i).map_or(0.0, |s| s.0));
        if is < was * 0.99 { return Some(format!("The price moved: {} {} will be sent now, not {}.", outcome::say(is), o[0].as_str().unwrap_or("?"), outcome::say(was))); }
    }
    let gross = old["gross"].as_f64().unwrap_or(0.0);
    for (t, o) in old["net"].as_object()? {
        let (sym, was) = (o[0].as_str().unwrap_or("?"), o[1].as_f64().unwrap_or(0.0));
        let is = new.iter().find(|x| x.token == *t).map_or(0.0, |x| x.amount);
        let lost = o[2].as_f64().filter(|_| was != 0.0).map(|usd| (usd / was) * (was - is));
        if is < was - was.abs() * 0.01 && lost.is_none_or(|l| l > 0.02 && l > gross * 0.01) {
            return Some(if was > 0.0 { format!("The price moved: about {} {sym} now, not {}.", outcome::say(is.max(0.0)), outcome::say(was)) } else { format!("The price moved: it now takes {} {sym}, not {}.", outcome::say(is), outcome::say(was)) });
        }
    }
    new.iter().find(|x| x.amount < 0.0 && old["net"].get(&x.token).is_none() && x.usd.is_none_or(|u| u.abs() > 0.02)).map(|x| format!("It now also takes {} {}.", outcome::say(x.amount), x.symbol))
}

/// Whether the list leaves more debt than there was: a loan taken and repaid in it is none.
fn owes(w: &Whole) -> bool {
    // Aave V4 gives no token for a debt, so its loans are told by the steps: borrowed, and not paid back in full after.
    let v4 = w.parts.iter().flat_map(|p| &p.2.results).filter(|(_, r)| r["protocol"] == "Aave V4").fold(false, |open, (t, r)| match t.as_ref() { "build_borrow" => true, "build_repay" => open && r["repay"] != "all", _ => open });
    v4 || w.lines.iter().any(|x| x.of.as_ref().is_some_and(|o| o.debt) && x.amount > 0.0)
}

fn warnings_of(w: &Whole) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for (_, _, b) in &w.parts {
        for (_, r) in &b.results {
            if r["range"]["inRangeNow"] == false { all.push("The new range is not at the current price: it earns nothing until the price moves into it.".into()); }
        }
        all.extend(b.warnings.iter().cloned());
    }
    if let Some(f) = crate::pt_loop::facts(&w.parts.iter().flat_map(|p| &p.2.results).collect::<Vec<_>>()) { all.splice(0..0, crate::pt_loop::loop_warnings(&f)); }
    if !owes(w) { all.retain(|x| !x.starts_with(crate::lend::MUST_REPAY)); }
    // A loop is told as a whole, not once per loan and withdrawal in it.
    if let Some(l) = w.after["warnings"].as_array() {
        all.retain(|x| !x.starts_with(crate::lend::MUST_REPAY) && !x.starts_with("This wallet has borrowed on Aave"));
        all.splice(0..0, l.iter().filter_map(|x| x.as_str().map(String::from)));
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|x| !x.starts_with("Gas (about $0)") && seen.insert(x.clone()));
    all
}

/// One sentence per action, said the same way as when it is built alone.
fn spoken(w: &Whole, chain: &str) -> Vec<String> {
    w.parts.iter().filter(|p| !p.2.txs.is_empty()).map(|(i, label, b)| {
        let clean: String = if b.results.len() == 1 { label.clone() } else { label.replace(", then ", " and ").to_string() };
        let clean = clean.replace('#', "number ");
        let s = format!("{}. {clean}", i + 1);
        if s.split_whitespace().count() > 20 { format!("{}. {} swaps on {chain}", i + 1, b.results.len()) } else { s }
    }).collect()
}

fn headline(title: &str, n: usize, l: &[Line], sent: Option<&(f64, String, String)>, added: &str, chain: &str) -> String {
    let say = |out: bool| { let v: Vec<String> = l.iter().filter(|x| x.of.is_none() && (x.amount < 0.0) == out && x.usd.is_none_or(|u| u.abs() >= 0.05)).take(2).map(|x| format!("{} {}", outcome::say(x.amount), x.symbol)).collect(); v.join(" and ") };
    let (pay, got) = (say(true), say(false));
    let t = title.replace('#', "number ");
    let steps = format!("{n} step{} on {chain}", if n == 1 { "" } else { "s" });
    let end = if let Some((a, s, to)) = sent { format!(": {} {s} goes to the address ending {}.", outcome::say(*a), outcome::last4(to)) } else if !added.is_empty() { format!(": {added} goes into the position.") } else { match (pay.is_empty(), got.is_empty()) {
        (true, true) => ".".to_string(),
        (true, false) => format!(": you get about {got}."),
        (false, true) => format!(", using {pay}."),
        (false, false) => format!(": pay {pay}, get about {got}."),
    } };
    let long = format!("{t}{end}");
    if long.split_whitespace().count() <= 20 && !long.contains("0x") { long } else { format!("{steps}{end}") }
}

/// Amounts in a label at a length people read: "0.193365263801108308 AERO" as "0.1934 AERO".
fn tidy(label: &str) -> String {
    label.split(' ').map(|w| match w.parse::<f64>() { Ok(x) if w.len() > 8 && w.contains('.') => outcome::short(x), _ => w.to_string() }).collect::<Vec<_>>().join(" ")
}

/// The money a bundle sends away: (amount, symbol, full recipient).
fn sent_of(w: &Whole) -> Vec<(f64, String, String)> {
    w.parts.iter().flat_map(|p| &p.2.results).filter(|(t, _)| *t == "build_send").filter_map(|(_, r)| Some((r["amount"].as_str()?.parse().ok()?, r["token"]["symbol"].as_str()?.to_string(), r["recipient"].as_str()?.to_string()))).collect()
}

pub(crate) async fn gas_price(http: &reqwest::Client, chain: i64) -> Option<f64> {
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_gasPrice", "params": [] }), std::time::Duration::from_secs(6)).await.ok()?;
    Some(outcome::u(&r["result"]) as f64)
}

fn preview(title: &str, chain_id: i64, chain: &str, w: &Whole, warnings: &[String], gas_usd: Option<f64>) -> Value {
    let results = || w.parts.iter().flat_map(|p| &p.2.results);
    let mut changes = outcome::changes(&w.felt(), chain, None);
    for (_, which, l) in &w.added {
        for x in l {
            let mut c = json!({ "label": "Added to position", "detail": format!("{} into {which}", x.symbol), "amount": format!("{} {}", outcome::short(x.amount), x.symbol), "tone": "in" });
            if let Some(u) = x.usd { c["usd"] = json!(crate::preview::usd(u)); }
            changes.push(c);
        }
    }
    for (a, sym, to) in sent_of(w) { changes.push(json!({ "label": "You send away", "detail": format!("{sym} to {to}"), "amount": format!("-{} {sym}", outcome::short(a)), "tone": "out" })); }
    let all_opened: Vec<_> = results().filter(|(t, r)| *t == "build_add_liquidity" && r["range"].is_object()).collect();
    let opened = all_opened.last().filter(|_| all_opened.len() == 1);
    if let Some((_, id)) = w.moved.nft_out.first() { changes.push(json!({ "label": "Position", "detail": format!("on {chain}"), "amount": format!("#{id} leaves the wallet"), "tone": "out" })); }
    if let Some((_, r)) = opened {
        changes.push(json!({ "label": "You get", "detail": "A liquidity position", "amount": r["pair"], "tone": "in" }));
    } else {
        for (_, r) in &all_opened { changes.push(json!({ "label": "You get", "detail": format!("A liquidity position on {}", r["dex"].as_str().unwrap_or(chain)), "amount": r["pair"], "tone": "in" })); }
    }
    let mut rows: Vec<Value> = w.parts.iter().map(|(i, l, _)| json!({ "label": format!("Step {}", i + 1), "value": l })).collect();
    if let Some((_, r)) = opened {
        for x in r["preview"]["rows"].as_array().into_iter().flatten() { rows.push(x.clone()); }
    } else {
        for (_, r) in &all_opened { rows.push(json!({ "label": format!("Range {}", r["pair"].as_str().unwrap_or("?")), "value": crate::split::range_text(&r["range"]) })); }
    }
    for (_, r) in results().filter(|(t, _)| *t == "build_borrow" && owes(w) && w.after.is_null()) {
        rows.extend(r["preview"]["rows"].as_array().into_iter().flatten().cloned());
    }
    rows.extend(w.after["rows"].as_array().into_iter().flatten().cloned());
    // One trade shows all its numbers; in a loop only the sum of it means something.
    let looped = crate::pt_loop::facts(&results().collect::<Vec<_>>());
    let fixed: Vec<&Value> = results().filter(|(t, _)| *t == "build_pendle").map(|(_, r)| &r["fixed"]).collect();
    if let Some(f) = &looped { rows.extend(crate::pt_loop::fact_rows(f)); } else if let [f] = fixed[..] { rows.extend(crate::pendle_build::rows(f)); }
    if let Some((_, r)) = results().filter(|(t, _)| *t == "build_morpho_loan").last() { rows.extend(crate::pt_loop::loan_rows(&r["loan"])); }
    for (_, r) in results().filter(|(t, _)| *t == "build_send") {
        rows.push(json!({ "label": "Sent to", "value": r["recipient"] }));
    }
    let swaps = results().filter(|(t, r)| *t == "build_swap" && r["quote"]["btbFeePct"].as_f64().unwrap_or(0.0) > 0.0).count();
    if swaps > 0 { rows.push(json!({ "label": "BTB fee", "value": format!("{}% of each swap, already in the amounts", crate::pools::num_text(crate::swap::BTB_SWAP_FEE_BPS as f64 / 100.0)) })); }
    if let Some(g) = gas_usd { rows.push(json!({ "label": "Network fee", "value": format!("about {} in gas", if g < 0.01 { "$0.01".into() } else { crate::preview::usd(g) }) })); }
    let n: usize = w.parts.iter().map(|p| p.2.txs.len()).sum();
    json!({
        "title": title, "chainId": chain_id, "chain": chain, "changes": changes, "rows": rows,
        "scope": format!("This signs {n} transactions in one list, once. Approvals are for the exact amounts only."),
        "checks": [{ "label": "Dry run of the whole list passed", "state": "ok" }], "warnings": warnings.iter().take(5).collect::<Vec<_>>(),
        "footnote": "Built again from your live balances right before you sign.",
    })
}

pub async fn build(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let wallet = crate::builders::wallet_arg(a)?.to_lowercase();
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    if crate::jup::is_solana(&chain_in) { return Err(bad("A bundle is for EVM chains. Solana actions are signed one by one")); }
    let chain = crate::lite::rpc_chain_id(&chain_in).ok_or_else(|| bad("BTB does not know this chain"))?;
    if a.get("steps").is_some_and(|v| !v.is_null()) { return crate::plan::build(a, chain, &wallet, ctx).await; }
    let (title, actions) = match opt_str(a, "recipe")? {
        Some(r) => recipe(r.trim(), a, chain, &wallet, ctx).await?,
        None => (String::new(), listed(a.get("actions").unwrap_or(&Value::Null))?),
    };
    let title = if title.is_empty() { opt_str(a, "title")?.unwrap_or_default() } else { title };
    linked(title, actions, chain, wallet, ctx).await
}

/// Dollars the 1% swap fee takes in all; None when a swap's worth is not known.
fn fee_usd(w: &Whole) -> Option<f64> {
    w.parts.iter().flat_map(|p| &p.2.results).filter(|(t, _)| *t == "build_swap").map(|(_, r)| {
        let pct = r["quote"]["btbFeePct"].as_f64()?;
        if pct == 0.0 { return Some(0.0); }
        r["quote"]["amountOutUsd"].as_f64().filter(|x| *x > 0.0).map(|x| x * pct / (100.0 - pct))
    }).try_fold(0.0, |a, x| Some(a + x?))
}

/// A checked list of actions, dry run and sealed into one sign link. An empty title is made from the number of steps.
pub(crate) async fn linked(title: String, actions: Vec<Value>, chain: i64, wallet: String, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let w = run(&actions, 0, vec![], 0, chain, &wallet, ctx).await?;
    let label = crate::portfolio::chain_label(chain);
    let count = w.parts.iter().filter(|p| !p.2.txs.is_empty()).count();
    let title = if title.is_empty() { format!("{count} step{} on {label}", if count == 1 { "" } else { "s" }) } else { title };
    let warnings = warnings_of(&w);
    let gas_units: u64 = w.sims.iter().filter_map(|s| s["gasUsed"].as_u64()).sum();
    let coin = (chain, crate::tokens::wrapped_native(chain).unwrap_or("").to_string());
    let keys = [coin.clone()];
    let (gp, px) = futures::join!(gas_price(ctx.http, chain), crate::portfolio::prices(ctx.http, &keys));
    let gas_usd = gp.zip(px.get(&coin)).map(|(g, p)| gas_units as f64 * g / 1e18 * p);
    let steps = steps_of(&w, &actions);
    let n = steps.len();
    let summary = w.loan(&actions).unwrap_or_else(|| headline(if title.contains("0x") { "Run this list" } else { &title }, count, &w.felt(), sent_of(&w).first(), &w.added.iter().map(|x| Whole::added_text(&x.2)).collect::<Vec<_>>().join(" and "), &label));
    let shared = actions.iter().any(|x| !pot(x).is_empty());
    let one_split = shared && actions.iter().all(|x| scope(x) == 0);
    let summary = if one_split { format!("{title} on {label}.") } else { summary };
    // Several transfers: the first one alone would be half the truth.
    let gone = sent_of(&w);
    let summary = if gone.len() > 1 {
        let places: std::collections::HashSet<String> = gone.iter().map(|s| s.2.to_lowercase()).collect();
        let to = if places.len() == 1 { format!("the address ending {}", outcome::last4(&gone[0].2)) } else { format!("{} addresses", places.len()) };
        let what = if gone.len() == 2 { format!("{} {} and {} {} go", outcome::say(gone[0].0), gone[0].1, outcome::say(gone[1].0), gone[1].1) } else { format!("{} transfers go", gone.len()) };
        format!("{count} steps on {label}: {what} to {to}.")
    } else { summary };
    let warning = outcome::warning(&warnings);
    let now = chrono::Utc::now().timestamp_millis();
    let swaps = w.parts.iter().flat_map(|p| &p.2.results).any(|(t, r)| *t == "build_swap" && r["quote"]["btbFeePct"].as_f64().unwrap_or(0.0) > 0.0);
    let fee = swaps.then(|| format!("{}% of each swap, already taken from the amounts{}", crate::pools::num_text(crate::swap::BTB_SWAP_FEE_BPS as f64 / 100.0), w.after["fees"]["btbUsd"].as_f64().map(|x| format!(", about {} in all", crate::preview::usd(x))).unwrap_or_default()));
    // Every address money goes to, each once.
    let mut to: Vec<String> = sent_of(&w).into_iter().map(|s| s.2).collect();
    let mut seen = std::collections::HashSet::new();
    to.retain(|t| seen.insert(t.to_lowercase()));
    let to = (!to.is_empty()).then(|| to.join(", "));
    let extra = json!({ "bundle": actions, "builtAt": now, "promise": promise(&w.lines, &sent_of(&w), gross(&w.done, &w.lines)), "fee": fee, "expect": expect(&w.done), "bridge": w.parts.iter().flat_map(|p| &p.2.results).find(|(t, _)| *t == "build_bridge").map(|(_, r)| crate::builders::bridge_info(r)), "loopRows": w.after["rows"], "names": w.names_json(), "added": added_json(&w.added), "summary": summary, "warning": warning, "warnings": warnings, "sendTo": to, "partLabels": w.parts.iter().map(|p| p.1.clone()).collect::<Vec<_>>() });
    let bridge = actions.last().is_some_and(|x| x["do"] == "bridge");
    let mut r = json!({
        "chainId": chain, "wallet": wallet, "title": title,
        "actions": w.parts.iter().map(|(i, l, b)| json!({ "step": i + 1, "do": actions[*i]["do"], "label": l, "transactions": b.txs.len(), "args": actions[*i]["args"] })).collect::<Vec<_>>(),
        "preview": preview(&title, chain, &label, &w, &warnings, gas_usd),
        "costs": { "networkUsd": gas_usd, "btbFeeUsd": fee_usd(&w), "btbFeePct": if swaps { json!(crate::swap::BTB_SWAP_FEE_BPS as f64 / 100.0) } else { json!(0) } },
        "summary": summary, "summaryLines": spoken(&w, &label), "warning": warning, "warnings": warnings,
        "simulation": { "status": "passed", "note": "The whole list was dry run in order, each transaction on the state the one before leaves." },
        "signing": {
            "oneConfirmation": "Wallets with atomic batches (EIP-5792) sign the whole list once: everything happens, or nothing does.",
            "inOrder": format!("Other wallets confirm {n} transactions one after the other on the same page. If it stops halfway, the page shows what is done and where the money is, and builds the rest again from live balances."),
            "newPosition": steps.iter().any(|s| s["waits"] == true).then_some("Staking a position opened here needs its number, which exists only once it is on chain. Those steps are a second confirmation on the same page, right after the first."),
            "whichOne": "The sign page asks the wallet and says which one it is before the first signature.",
        },
        "transactions": steps.iter().enumerate().map(|(i, s)| json!({ "step": i + 1, "action": s["part"].as_u64().unwrap_or(0) + 1, "label": s["label"], "chainId": chain, "from": wallet, "to": s["to"], "data": s["data"], "value": s["value"], "gas": s["gas"] })).collect::<Vec<_>>(),
        "notes": ["Later steps use the least the earlier ones are sure to bring in, so a small rest can stay in the wallet.", "Give the person the sign link, not these transactions: the page builds the list again from live balances right before signing.", "Nothing was signed or sent. Not financial advice."],
    });
    if shared {
        let built: Vec<(usize, &Value)> = w.parts.iter().filter_map(|(i, _, b)| Some((*i, b.results.last().filter(|x| x.0 == "build_add_liquidity").map(|x| &x.1)?))).collect();
        // A plan can hold several splits: each is told on its own.
        let at: indexmap::IndexSet<usize> = actions.iter().filter(|x| !pot(x).is_empty()).map(scope).collect();
        let mut all: Vec<Value> = at.iter().map(|s| { let mut o = crate::split::report(&actions, *s, &w.real, &w.names, &w.px, &built); o["firstAction"] = json!(s + 1); o }).collect();
        if all.len() == 1 { r["split"] = all.remove(0); } else { r["splits"] = json!(all); }
    }
    if w.after.is_object() { r["loop"] = w.after.clone(); if let Some(o) = r["loop"].as_object_mut() { o.remove("rows"); o.remove("warnings"); } }
    let fixed: Vec<&Value> = w.parts.iter().flat_map(|p| &p.2.results).filter(|(t, _)| *t == "build_pendle").map(|(_, r)| &r["fixed"]).collect();
    if !fixed.is_empty() { r["pendle"] = json!(fixed); }
    if let Some(f) = crate::pt_loop::facts(&w.parts.iter().flat_map(|p| &p.2.results).collect::<Vec<_>>()) { r["loop"] = f; }
    if let Some((_, m)) = w.parts.iter().flat_map(|p| &p.2.results).filter(|(t, _)| *t == "build_morpho_loan").last() { r["loan"] = m["loan"].clone(); }
    if bridge { r["afterwards"] = json!("The bridge is the last step. Once the money arrives (tx.bridge_status), continue on the other chain with a second link."); }
    let (url, _) = crate::signlink::seal_plan(&title, chain, &wallet, steps, extra).ok_or_else(|| ToolError("The list passed its dry run, but BTB cannot make a sign link right now. Try again in a few minutes.".into()))?;
    crate::signlink::put_link(&mut r, &url);
    Ok(r)
}

// ---- continuing ----

/// What a confirmed transaction did to the wallet; None while it is not confirmed or when it failed.
pub async fn receipt(http: &reqwest::Client, chain: i64, wallet: &str, hash: &str, coin: bool) -> Option<(Moved, u128)> {
    let ask = |m: &str, p: Value| { let b = json!({ "jsonrpc": "2.0", "id": 1, "method": m, "params": p }); async move { crate::rpcpool::post(http, chain, &b, std::time::Duration::from_secs(12)).await.ok().map(|v| v["result"].clone()).filter(|v| !v.is_null()) } };
    let r = ask("eth_getTransactionReceipt", json!([hash])).await?;
    if r["status"] != "0x1" { return None; }
    let mut m = Moved::default();
    m.read(&r["logs"], wallet);
    // The coin leaves no log: its change is the balance's, over that block, without the fee.
    if coin {
        let n = outcome::u(&r["blockNumber"]);
        let at = |n: u128| ask("eth_getBalance", json!([wallet, format!("0x{n:x}")]));
        let (a, b) = futures::join!(at(n.saturating_sub(1)), at(n));
        let paid = if r["from"].as_str().is_some_and(|f| f.eq_ignore_ascii_case(wallet)) { outcome::u(&r["gasUsed"]) * outcome::u(&r["effectiveGasPrice"]) + outcome::u(&r["l1Fee"]) } else { 0 };
        let d = outcome::u(&b?) as i128 - outcome::u(&a?) as i128 + paid as i128;
        if d != 0 { m.net.insert(COIN.into(), d); }
    }
    m.net.retain(|_, v| *v != 0);
    Some((m, outcome::u(&r["blockNumber"])))
}

/// What these confirmed transactions did to the wallet's coin, in wei, without their fees. The coin leaves no log when a
/// swap pays it out, so it is the balance's change over each block they are in: a block is read once, however many of them it
/// holds. None when no node still has those balances.
pub async fn coin_change(http: &reqwest::Client, chain: i64, wallet: &str, hashes: &[String]) -> Option<i128> {
    let ask = |m: &str, p: Value| { let b = json!({ "jsonrpc": "2.0", "id": 1, "method": m, "params": p }); async move { crate::rpcpool::post(http, chain, &b, std::time::Duration::from_secs(8)).await.ok().map(|v| v["result"].clone()).filter(|v| !v.is_null()) } };
    let receipts = futures::future::join_all(hashes.iter().map(|h| ask("eth_getTransactionReceipt", json!([h])))).await;
    let mut fees: std::collections::BTreeMap<u128, u128> = Default::default();
    let mut paid = 0u128;
    for r in receipts {
        let r = r?;
        let own = r["from"].as_str().is_some_and(|f| f.eq_ignore_ascii_case(wallet));
        let fee = if own { outcome::u(&r["gasUsed"]) * outcome::u(&r["effectiveGasPrice"]) + outcome::u(&r["l1Fee"]) } else { 0 };
        *fees.entry(outcome::u(&r["blockNumber"])).or_default() += fee;
        paid += fee;
    }
    let ask = &ask;
    let per = futures::future::join_all(fees.iter().map(|(n, fee)| async move {
        let at = |n: u128| ask("eth_getBalance", json!([wallet, format!("0x{n:x}")]));
        let (a, b) = futures::join!(at(n.saturating_sub(1)), at(*n));
        Some(outcome::u(&b?) as i128 - outcome::u(&a?) as i128 + *fee as i128)
    })).await;
    let sum: i128 = per.into_iter().sum::<Option<i128>>()?;
    // Some chains take small extra fees that no receipt names: those are not money that moved.
    Some(if sum.unsigned_abs() * 20 < paid { 0 } else { sum })
}

/// Said while a signed step has no result yet: nothing may be built on it, or it could run twice.
const STILL: &str = "A step is still confirming. Wait a moment, then continue.";

/// Where a plan stands: how many of its first steps are confirmed.
pub fn confirmed(status: &Value) -> usize {
    status["steps"].as_array().into_iter().flatten().take_while(|s| s["status"] == "confirmed").count()
}

/// The action to build next, given each step's action and how many steps are confirmed.
fn resume_at(parts: &[usize], done: usize) -> usize {
    if done == 0 { return 0; }
    let last = parts[done - 1];
    if parts.get(done).is_some_and(|p| *p == last) { last } else { last + 1 }
}

/// Builds what is left of a bundle's link from the chain as it is now, and keeps it as the link's new steps. `changed` says
/// why the person should look again before signing.
pub async fn refresh(token: &str, status: &Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let crate::signlink::Opened::Ok(plan) = crate::signlink::open(token) else { return Err(ToolError("Not a valid sign link.".into())) };
    let Some(actions) = plan["bundle"].as_array().cloned() else { return Err(ToolError("This link has nothing to build again.".into())) };
    if status["steps"].as_array().into_iter().flatten().any(|s| !matches!(s["status"].as_str(), Some("confirmed" | "failed" | "not_signed_yet"))) {
        return Err(ToolError(STILL.into()));
    }
    let steps = plan["steps"].as_array().cloned().unwrap_or_default();
    let done = confirmed(status);
    if done == steps.len() { return Ok(json!({ "done": true, "steps": [] })); }
    if done == 0 && chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0) {
        return Err(ToolError("This link expired. Ask for a new one.".into()));
    }
    // Built a moment ago (the page was opened and signed at once): it is as fresh as a new one would be.
    if done == 0 && chrono::Utc::now().timestamp_millis() - plan["builtAt"].as_i64().unwrap_or(0) < 25_000 {
        return Ok(json!({ "done": false, "from": 0, "changed": null, "steps": page_steps(&steps, 0) }));
    }
    let (chain, wallet) = (plan["chainId"].as_i64().unwrap_or(0), plan["wallet"].as_str().unwrap_or("").to_string());
    let parts: Vec<usize> = steps.iter().map(|s| s["part"].as_u64().unwrap_or(0) as usize).collect();
    let mut before = vec![Done::default(); actions.len()];
    let (mut seen, mut floor) = (std::collections::HashSet::new(), 0);
    // The coin also counts when only a pool pays in it (Uniswap V4): the first build saw it move.
    let coin = plan["names"][COIN].is_array() || actions.iter().any(|x| { let t = x.to_string().to_lowercase(); t.contains("eth\"") || t.contains("native") || t.contains("bnb\"") });
    let hash = |i: usize| status["steps"][i]["hash"].as_str().unwrap_or("").to_string();
    for i in 0..done {
        let h = hash(i);
        if !seen.insert(h.clone()) { continue; }
        let (m, at) = receipt(ctx.http, chain, &wallet, &h, coin).await.ok_or_else(|| ToolError("A confirmed step could not be read back yet. Try again in a moment.".into()))?;
        floor = floor.max(at);
        // The actions one transaction carried. Alone, its receipt says what the action did; together, each keeps the least
        // it was counted on for when it was built.
        let mut inside: Vec<usize> = (0..done).filter(|k| hash(*k) == h).map(|k| parts[k]).collect();
        inside.dedup();
        let mut opened = m.nft_in.iter().filter(|n| n.2).map(|n| (n.0.clone(), n.1));
        for p in &inside {
            let net = if inside.len() == 1 { m.net.iter().map(|(t, v)| (key(t), *v)).collect() } else { plan["expect"][p].as_object().into_iter().flatten().filter_map(|(t, v)| Some((t.clone(), v.as_str()?.parse().ok()?))).collect() };
            before[*p].add(&Done { net, nft: if matches!(actions[*p]["do"].as_str(), Some("add_liquidity" | "tx")) { opened.next() } else { None } });
        }
    }
    let start = resume_at(&parts, done);
    if start >= actions.len() { return Ok(json!({ "done": true, "steps": [] })); }
    let w = run(&actions, start, before, floor, chain, &wallet, ctx).await?;
    let fresh = steps_of(&w, &actions);
    // Once part of it is on chain the totals are of the rest only: nothing to compare with.
    let changed = (done == 0).then(|| worse(&plan["promise"], &w.lines, &sent_of(&w))).flatten();
    let warnings = warnings_of(&w);
    crate::signlink::change(token, |p| {
        let mut all: Vec<Value> = steps[..done].to_vec();
        all.extend(fresh.iter().cloned());
        p["steps"] = json!(all);
        p["expect"] = expect(&w.done);
        for (t, n) in w.names_json() { p["names"][&t] = n; }
        if !w.added.is_empty() { p["added"] = added_json(&w.added); }
        if w.after["rows"].is_array() { p["loopRows"] = w.after["rows"].clone(); }
        p["builtAt"] = json!(chrono::Utc::now().timestamp_millis());
        p["warning"] = json!(outcome::warning(&warnings));
        p["note"] = json!(changed);
        if done == 0 && changed.is_some() { p["promise"] = promise(&w.lines, &sent_of(&w), gross(&w.done, &w.lines)); }
        if let Some(l) = p["reports"].as_array_mut() { l.retain(|r| r["step"].as_u64().is_some_and(|n| n > 0 && n as usize <= done)); }
    });
    // Reports of steps that are now built again belong to the old ones.
    if let (Some(id), Ok(mut m)) = (plan["id"].as_str(), ctx.signed.lock()) && let Some(l) = m.get_mut(&id.to_lowercase()) {
        l.retain(|r| r.0 > 0 && r.0 as usize <= done);
    }
    Ok(json!({ "done": false, "from": done, "steps": page_steps(&fresh, done), "changed": changed }))
}

/// Steps the way the sign page's script takes them. `done`: how many come before these.
fn page_steps(steps: &[Value], done: usize) -> Vec<Value> {
    steps.iter().enumerate().map(|(i, s)| json!({ "n": done + i + 1, "part": s["part"], "waits": s["waits"], "label": s["label"], "to": s["to"], "data": s["data"], "value": s["value"], "gas": s["gas"], "done": false })).collect()
}

pub fn definitions(write: &Value) -> Vec<Value> {
    let does: Vec<&str> = BUILDERS.iter().map(|b| b.0).chain(OWN).collect();
    vec![json!({
        "name": "build_bundle", "title": "Several actions, one sign link (unsigned)",
        "description": "Any ordered list of build actions on one EVM chain as one dry run and one sign link, or a ready-made recipe. Use it whenever a person wants more than one thing done. A step can use an earlier one's result: \"$1.WETH\" is all WETH step 1 brings in, \"$3.tokenId\" the position step 3 opens, \"$net.USDC\" what all earlier steps leave. If any step would fail there is no link, and the answer names the step and why. Wallets with atomic batches sign once, all or nothing; others confirm in order on the same page, and a stop halfway is continued from live balances. Recipes: rebalance (tokenId, a new range, restake), exit (tokenId or tokenIds, tokenOut, optional to), compound (tokenId), increase (tokenId, token, amount: adds money to an open position; a staked one is unstaked and staked again), zap_and_stake (pool, token, amount, a range, stake), claim_and_send (tokenId, tokenIds or positions, to, optional tokenOut: claims fees and rewards and sends them), split (token, amount, pools with sharePct and a range each, stake: one amount across several pools, each using only its own share; the answer lists every pool under split), loop_open (collateral, debt, amount, rounds, ltvPct: lends, then borrows, swaps and lends again each round; the answer's `loop` has the health factor, what is supplied and owed, the liquidation price and all fees: show them first), loop_close (collateral, debt: sells collateral to repay all; `loop.unfinished` says when it needs another signature), pt_loop_open (collateral: a Pendle PT, debt, amount, rounds, ltvPct: buy the PT, use it on Morpho, borrow, buy more), pt_loop_close (collateral, debt). A plan of several recipes and lists goes into steps: one signature for each 12 actions.",
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string", "description": "Chain name or id. Everything happens on this chain; a bridge may come last." },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The wallet that signs." },
            "actions": { "type": "array", "maxItems": MAX_ACTIONS, "description": "In order. Each step's args are those of the same build action, without chain and wallet. Also: balance (swap what is there into a pool's two tokens for a range), sell_all (sell everything the steps brought in for tokenOut), send_all (send all of it to an address), add_to_position, and add_liquidity with amount \"$net\" (put in all that fits). Actions with the same args.pot use only each other's money.",
                "items": { "type": "object", "properties": { "do": { "type": "string", "enum": does }, "args": { "type": "object" } }, "required": ["do"] } },
            "recipe": { "type": "string", "enum": RECIPES, "description": "Instead of actions." },
            "steps": { "type": "array", "maxItems": crate::plan::MAX_STEPS, "description": "Instead of actions: a plan, in order. Each step is {recipe, args} or {actions}, and counts its own \"$1\" and \"$net\". \"$plan.USDC\" is what the steps before it leave. A step that sends money must be last. Over 12 actions the answer names what is left for a second signature (signatures).",
                "items": { "type": "object", "properties": { "recipe": { "type": "string" }, "args": { "type": "object" }, "actions": { "type": "array", "items": { "type": "object" } }, "label": { "type": "string" } } } },
            "positions": { "type": "array", "description": "exit and claim_and_send: several positions, each with its own contract.", "items": { "type": "object", "properties": { "tokenId": { "type": "string" }, "positionManager": { "type": "string" } }, "required": ["tokenId"] } },
            "tokenId": { "type": "string", "description": "Recipes: the position's number, from wallet.positions." },
            "tokenIds": { "type": "array", "items": { "type": "string" }, "description": "exit, claim_and_send: several positions." },
            "positionManager": { "type": "string", "description": "Recipes: the contract the position lives in, when the number alone is not enough." },
            "pool": { "type": "string", "description": "zap_and_stake: the pool key." },
            "pools": crate::split::schema(),
            "token": { "type": "string", "description": "zap_and_stake, increase and split: the token to start from." },
            "amount": { "type": "string", "description": "zap_and_stake, increase, split and loop_open: how much of it, or \"max\"." },
            "tokenOut": { "type": "string", "description": "exit: the token to end up with. claim_and_send: sell all into it first; without it each token is sent as it is." },
            "to": { "type": "string", "description": "exit, claim_and_send: send the result to this full address." },
            "rangePct": { "type": "number", "description": "New range: percent each way. rebalance without a range keeps the old width." },
            "minPrice": { "type": "number" }, "maxPrice": { "type": "number", "description": "New range by price, token1 per token0." },
            "rangeTicks": { "type": "integer" }, "oneSide": { "type": "string", "enum": ["above", "below"] },
            "swap": { "type": "boolean", "description": "rebalance: swap so both sides fit the new range. Default true." },
            "restake": { "type": "boolean", "description": "rebalance, compound: stake afterwards. Default: when it was staked." },
            "stake": { "type": "boolean", "description": "zap_and_stake: default true. split: default false; stakes the positions whose pool has staking." },
            "marketId": { "type": "string", "description": "pt_loop: Morpho's market, when not the largest one for this pair." },
            "slippageBps": { "type": "integer", "minimum": 1, "maximum": 3000 },
            "collateral": { "type": "string", "description": "loop_open and loop_close: the token to lend. pt_loop: the PT or its Pendle market." },
            "debt": { "type": "string", "description": "loop_open and loop_close: the token to borrow. pt_loop: the token to borrow, also what you start with, default USDC." },
            "rounds": { "type": "integer", "minimum": 1, "maximum": 3, "description": "loop_open: how often to borrow, swap and lend, default 1. pt_loop_open: how often to borrow and buy again, default 2." },
            "protocol": { "type": "string", "enum": ["aave", "compound"], "description": "loop_open and loop_close: where. Default: Aave, or Compound when Aave does not allow the pair; a close finds the loop itself." },
            "ltvPct": { "type": "number", "minimum": 1, "maximum": 97, "description": "loop_open: how much to borrow of each supply, in percent of its value. pt_loop_open: the same, default 60." },
            "title": { "type": "string", "description": "Shown on the sign page for a list of your own." }
        }, "required": ["chain", "wallet"] },
        "annotations": write.clone(),
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_read() {
        assert_eq!(reference("$1.WETH"), Some((1, "WETH")));
        assert_eq!(reference("$net.USDC"), Some((0, "USDC")));
        assert_eq!(reference("$12.tokenId"), Some((12, "tokenId")));
        assert_eq!(reference("$plan.0xab"), Some((PLAN, "0xab")));
        for s in ["100", "$net", "$0.X", "$x.Y", "$1.", "USDC"] { assert_eq!(reference(s), None, "{s}"); }
    }

    #[test]
    fn the_list_is_checked_before_anything_is_built() {
        let l = listed(&json!([{ "do": "swap", "args": { "amount": "1" } }, { "action": "build_send", "to": "0x1" }])).ok().unwrap();
        assert_eq!((&l[0]["do"], &l[1]["do"], &l[1]["args"]["to"]), (&json!("swap"), &json!("send"), &json!("0x1")));
        // manage_position has an `action` of its own inside args.
        let l = listed(&json!([{ "do": "manage_position", "args": { "action": "close", "tokenId": "1" } }])).ok().unwrap();
        assert_eq!(l[0]["args"]["action"], "close");
        assert!(listed(&json!([{ "do": "sell_many" }])).err().unwrap().0.contains("Step 1"));
        assert!(listed(&json!([{ "do": "bridge" }, { "do": "swap" }])).err().unwrap().0.contains("last"));
        assert!(listed(&json!([])).is_err() && listed(&json!(vec![json!({ "do": "swap" }); 13])).is_err());
    }

    #[test]
    fn a_surplus_is_swapped_until_both_sides_fit() {
        // A range that takes 1 token0 with 2000 token1, at a price of 2000, holding only token0: half goes.
        let (side, sell) = surplus([1.0e18, 0.0], [1.0, 2000.0], 2000.0).unwrap();
        assert_eq!(side, 0);
        let (left, got) = (1.0e18 - sell, sell * 2000.0 * 0.988);
        assert!((got / left / 2000.0 - 1.0).abs() < 1e-6);
        let (side, sell) = surplus([0.0, 4.0e21], [1.0, 2000.0], 2000.0).unwrap();
        let (got, left) = (sell / 2000.0 * 0.988, 4.0e21 - sell);
        assert!(side == 1 && (left / got / 2000.0 - 1.0).abs() < 1e-6);
        // Already right, or as good as: no swap for a rounding error.
        assert!(surplus([1.0e18, 2.005e21], [1.0, 2000.0], 2000.0).is_none());
        // One sided ranges take one token only.
        assert_eq!(surplus([5.0e18, 7.0e18], [1.0, 0.0], 1.0).unwrap(), (1, 7.0e18));
        assert!(surplus([0.0, 0.0], [1.0, 1.0], 1.0).is_none());
    }

    #[test]
    fn a_pot_cannot_spend_anothers_money() {
        let d = |l: &[(&str, i128)]| Done { net: l.iter().map(|x| (x.0.to_string(), x.1)).collect(), nft: None };
        let (done, pots) = (vec![d(&[("usdc", -50), ("weth", 7)]), d(&[("usdc", -50), ("weth", -7)]), d(&[("usdc", -61)])], vec!["1".to_string(), "1".into(), "2".into()]);
        let put = |n| [("usdc".to_string(), n)].into_iter().collect::<IndexMap<_, _>>();
        assert_eq!(overdrawn(&put(100), &done, &pots, "1"), None);
        assert_eq!(overdrawn(&put(60), &done, &pots, "2"), Some(("usdc".into(), -1)));
        assert_eq!(overdrawn(&put(61), &done, &pots, "2"), None);
    }

    #[test]
    fn the_share_follows_the_range() {
        let q = 2f64.powi(96);
        let [a, b] = share(q, [-100, 100]);
        assert!((a / b - 1.0).abs() < 1e-9);
        assert!(share(q, [100, 200])[1] == 0.0 && share(q, [-200, -100])[0] == 0.0);
    }

    #[test]
    fn only_exact_approvals() {
        let a = |sel: &str, w: &str| format!("0x{sel}{:0>64}{w}", "aa");
        assert!(unlimited(&a("095ea7b3", &"f".repeat(64))));
        assert!(!unlimited(&a("095ea7b3", &format!("{:064x}", 10u128.pow(30)))));
        assert!(unlimited(&a("a22cb465", &format!("{:064x}", 1))) && !unlimited(&a("a22cb465", &format!("{:064x}", 0))));
        assert!(!unlimited("0x"));
    }

    #[test]
    fn it_continues_at_the_right_action() {
        // Steps of actions 0, 0, 2, 3, 3 (action 1 had nothing to sign).
        let p = [0, 0, 2, 3, 3];
        assert_eq!(resume_at(&p, 0), 0);
        assert_eq!(resume_at(&p, 1), 0);
        assert_eq!(resume_at(&p, 2), 1);
        assert_eq!(resume_at(&p, 3), 3);
        assert_eq!(resume_at(&p, 4), 3);
        assert_eq!(confirmed(&json!({ "steps": [{ "status": "confirmed" }, { "status": "failed" }, { "status": "confirmed" }] })), 1);
    }

    #[test]
    fn a_worse_price_is_shown_first() {
        let l = |t: &str, x: f64| Line { token: t.into(), symbol: "USDC".into(), amount: x, usd: Some(x), before: None, decimals: 6, of: None };
        let to = |x: f64| [(x, "USDC".to_string(), "0x1".to_string())];
        let old = promise(&[l("a", 100.0), l("b", -50.0)], &[], 150.0);
        assert_eq!(worse(&old, &[l("a", 99.5), l("b", -50.2)], &[]), None);
        assert!(worse(&old, &[l("a", 95.0), l("b", -50.0)], &[]).unwrap().contains("95 USDC now, not 100"));
        assert!(worse(&old, &[l("a", 100.0), l("b", -60.0)], &[]).unwrap().contains("takes 60"));
        assert!(worse(&old, &[l("a", 100.0), l("b", -50.0), l("c", -5.0)], &[]).is_some());
        // The rest left over from a $1,000 rebalance halves: no reason to stop anyone. Less money sent is one.
        let old = promise(&[l("a", 5.0)], &to(30.0), 1000.0);
        assert_eq!(worse(&old, &[l("a", 2.5)], &to(30.0)), None);
        assert!(worse(&old, &[l("a", 5.0)], &to(29.0)).unwrap().contains("29 USDC will be sent now, not 30"));
        let d = [Done { net: [("a".to_string(), 7_000_000i128), ("x".to_string(), 9)].into_iter().collect(), nft: None }];
        assert!((gross(&d, &[l("a", 5.0)]) - 7.0).abs() < 1e-9);
    }

    /// Against the chain: a real mint on Base is read back as money paid and a position opened.
    /// cargo test real_receipt -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn a_real_receipt_is_read_back() {
        let (hash, wallet) = (std::env::var("TX").unwrap(), std::env::var("WALLET").unwrap());
        let (m, at) = receipt(&reqwest::Client::new(), 8453, &wallet, &hash, true).await.unwrap();
        println!("block {at} net {:?} in {:?} out {:?}", m.net, m.nft_in, m.nft_out);
        assert!(at > 0 && !m.nft_in.is_empty());
    }

    #[test]
    fn a_new_positions_number_is_waited_for() {
        assert!(waits(&json!({ "args": { "tokenId": "$3.tokenId", "action": "stake" } })));
        assert!(!waits(&json!({ "args": { "amount": "$1.WETH", "tokenId": "7" } })) && !waits(&json!({ "args": {} })));
        assert_eq!(tidy("Swap 0.193365263801108308 AERO for USDC"), format!("Swap {} AERO for USDC", outcome::short(0.193365263801108308)));
    }

    #[test]
    fn the_headline_can_be_said() {
        let l = |s: &str, x: f64| Line { token: s.into(), symbol: s.into(), amount: x, usd: Some(x), before: None, decimals: 18, of: None };
        assert_eq!(headline("Close position #7 into USDC and send it", 3, &[l("USDC", 0.04)], Some(&(9.08, "USDC".into(), "0x00000000000000000000000000000000000012aB".into())), "", "Base"), "Close position number 7 into USDC and send it: 9.08 USDC goes to the address ending 12aB.");
        for h in [headline("Move position #123 to a new range", 4, &[l("AERO", 1.0), l("WETH", 0.5)], None, "", "Base"), headline("A very long title that goes on and on for far too many words to be said at once by anyone", 4, &[l("AERO", 1.0)], None, "", "Base"), headline("Add 0.0338 VVV to position #9709729", 3, &[l("VVV", -0.4)], None, "0.00073 WETH", "Base"), headline("Close position #1 into USDC", 2, &[], None, "", "Base")] {
            assert!(h.split_whitespace().count() <= 20 && !h.contains('#') && !h.contains("0x"), "{h}");
        }
    }
}
