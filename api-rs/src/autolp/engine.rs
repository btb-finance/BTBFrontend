//! One check of one position, and everything the agent does about it.

use super::plan::{self, Step};
use super::{balance, deliver, outbox, se, Job};
use crate::launchpads::{calldata, keccak, unhex, T};
use crate::positions::{read_exact, One};
use crate::rewards::{now_ms, parse_u, sign_1559, Signer};
use alloy_primitives::{hex, U256};
use futures::future::join_all;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;

/// This many failed transactions in a row pause a job. Failed reads never do: they are the chain's trouble, not the job's.
const MAX_FAILURES: i64 = 6;
const RETRY_MS: i64 = 5 * 60_000;

pub(super) struct Engine {
    pub http: reqwest::Client,
    pub db: &'static PgPool,
    pub agent: Signer,
}

enum View {
    Answer(Vec<u8>),
    Reverted(Vec<u8>, String),
}

enum Sent {
    Done(Vec<Value>),
    /// Refused before or by the chain: the error's name when it has one, else what the node said.
    Refused(Option<&'static str>, String),
}

/// What became of a due position.
enum Next {
    /// (status, note, next check in ms, the next check is free)
    Settle(&'static str, Option<String>, i64, bool),
    /// A read failed: again soon.
    Unread(String),
    /// A transaction failed or was refused.
    Failed(String),
    /// The position could not be found. Believed the second time.
    Gone(&'static str),
    /// Already written down (paused, or stopped).
    Done,
}

/// The chain's own endpoints; in tests a local fork, when one is set.
fn endpoints(chain: i64) -> &'static [&'static str] {
    #[cfg(test)]
    if let Some(url) = crate::rpcpool::test_fork(chain) {
        return Box::leak(Box::new([url]));
    }
    plan::chain(chain).map_or(&[], |c| c.send)
}

fn word(x: U256) -> T {
    plan::num(x)
}
fn addr_at(b: &[u8], i: usize) -> String {
    format!("0x{}", hex::encode(b.get(i * 32 + 12..i * 32 + 32).unwrap_or(&[0; 20])))
}
fn uint_at(b: &[u8], i: usize) -> U256 {
    b.get(i * 32..i * 32 + 32).map(U256::from_be_slice).unwrap_or_default()
}
fn f(x: U256) -> f64 {
    x.to_string().parse().unwrap_or(0.0)
}
fn deadline() -> i64 {
    now_ms() / 1000 + 15 * 60
}
fn topic(a: &str) -> String {
    format!("0x{:0>64}", a.trim_start_matches("0x").to_lowercase())
}
fn transfer_topic() -> String {
    format!("0x{}", hex::encode(keccak(b"Transfer(address,address,uint256)")))
}
fn lower(v: &Value, i: usize) -> Option<String> {
    v["topics"][i].as_str().map(str::to_lowercase)
}

/// What a transaction brought into the wallet of one token, less what it took out.
fn net_in(logs: &[Value], token: &str, wallet: &str) -> U256 {
    let (t, w) = (transfer_topic(), topic(wallet));
    let (mut got, mut gave) = (U256::ZERO, U256::ZERO);
    for l in logs.iter().filter(|l| l["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(token)) && lower(l, 0).as_deref() == Some(&t) && l["topics"].as_array().is_some_and(|x| x.len() == 3)) {
        let v = uint_at(&unhex(l["data"].as_str().unwrap_or("")), 0);
        if lower(l, 2).as_deref() == Some(&w) {
            got += v;
        }
        if lower(l, 1).as_deref() == Some(&w) {
            gave += v;
        }
    }
    got.saturating_sub(gave)
}

/// The position a rebalance minted to the wallet.
fn minted(logs: &[Value], pm: &str, wallet: &str) -> Option<U256> {
    let (t, w, zero) = (transfer_topic(), topic(wallet), topic(plan::ZERO));
    logs.iter()
        .find(|l| l["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(pm)) && lower(l, 0).as_deref() == Some(&t) && lower(l, 1).as_deref() == Some(&zero) && lower(l, 2).as_deref() == Some(&w))
        .and_then(|l| Some(U256::from_be_slice(&unhex(l["topics"][3].as_str()?))))
}

/// One-sided and already right beside the price: moving it would mint it in the same place.
fn beside_price(p: &One) -> bool {
    p.spacing > 0 && if p.tick < p.tick_lower { p.tick_lower - p.tick <= p.spacing } else { p.tick >= p.tick_upper && p.tick - p.tick_upper < p.spacing }
}
fn in_range(p: &One) -> bool {
    p.tick >= p.tick_lower && p.tick < p.tick_upper
}

/// The position as the site draws it before its own live read (packPosition: bigints as {"$b": "..."}).
fn snapshot(j: &Job, p: &One) -> String {
    let b = |x: f64| json!({ "$b": format!("{:.0}", x.max(0.0)) });
    json!({
        "protocol": p.protocol, "id": { "$b": j.token_id }, "chainId": j.chain, "token0": p.token0, "token1": p.token1, "symbol0": p.sym0, "symbol1": p.sym1,
        "decimals0": p.dec0, "decimals1": p.dec1, "fee": p.fee, "tickLower": p.tick_lower, "tickUpper": p.tick_upper, "liquidity": { "$b": p.liquidity.to_string() },
        "sqrtPriceX96": b(p.sqrt_price), "currentTick": p.tick, "amount0": b(p.amount0), "amount1": b(p.amount1), "fees0": b(p.fees0), "fees1": b(p.fees1),
        "inRange": in_range(p), "tickSpacing": p.spacing, "positionManager": j.pm,
    }).to_string()
}

fn with_commas(n: i64) -> String {
    let s = n.to_string();
    s.as_bytes().rchunks(3).rev().map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join(",")
}

#[derive(Debug, PartialEq)]
enum Dear {
    Fine,
    /// Dollars spent so far.
    Tell(f64),
    Pause(f64),
}

/// `said`: what was already done about it (Job::cost_said).
fn dear(spent: f64, next: f64, value: f64, said: i64) -> Dear {
    if spent < value || said >= 2 {
        Dear::Fine
    } else if next >= value * 0.1 {
        Dear::Pause(spent)
    } else if said < 1 {
        Dear::Tell(spent)
    } else {
        Dear::Fine
    }
}

impl Engine {
    // ---- reads ----

    async fn view(&self, chain: i64, to: &str, data: &str) -> Result<View, String> {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "from": self.agent.address, "to": to, "data": data }, "latest"] });
        let v = crate::rpcpool::post(&self.http, chain, &body, Duration::from_secs(12)).await?;
        if let Some(r) = v["result"].as_str() {
            return Ok(View::Answer(unhex(r)));
        }
        let e = &v["error"];
        let msg = e["message"].as_str().unwrap_or("no answer").to_string();
        let data = e["data"].as_str().or(e["data"]["data"].as_str()).and_then(|d| d.find("0x").map(|i| unhex(&d[i..])));
        if data.as_ref().is_some_and(|d| !d.is_empty()) || e["code"] == 3 || msg.to_lowercase().contains("revert") { Ok(View::Reverted(data.unwrap_or_default(), msg)) } else { Err(msg) }
    }

    /// A read of a contract: None when the contract itself refused.
    async fn read(&self, chain: i64, to: &str, sig: &str, args: &[T]) -> Result<Option<Vec<u8>>, String> {
        match self.view(chain, to, &calldata(sig, args)).await? {
            View::Answer(b) if b.len() >= 32 => Ok(Some(b)),
            View::Answer(_) => Err("empty answer".into()),
            View::Reverted(..) => Ok(None),
        }
    }

    async fn version(&self, j: &Job) -> Result<u64, String> {
        Ok(self.read(j.chain, &j.wallet, "VERSION()", &[]).await?.map_or(1, |b| uint_at(&b, 0).saturating_to()))
    }

    /// Whether the wallet has this position staked in `stake`.
    async fn staked_in(&self, j: &Job, stake: &str, holder: &str, id: U256) -> Result<bool, String> {
        if !holder.eq_ignore_ascii_case(stake) {
            return Ok(false);
        }
        if plan::is_farm(j.chain, &j.pm) {
            return Ok(self.read(j.chain, stake, "userPositionInfos(uint256)", &[word(id)]).await?.is_some_and(|b| addr_at(&b, 5) == j.wallet));
        }
        Ok(self.read(j.chain, stake, "stakedContains(address,uint256)", &[T::Addr(j.wallet.clone()), word(id)]).await?.is_some_and(|b| uint_at(&b, 0) == U256::from(1u64)))
    }

    /// Whether a gauge's own voter has killed it: it pays nothing then and keeps the fees. Only a voter that says so counts.
    async fn gauge_dead(&self, chain: i64, gauge: &str) -> bool {
        let Ok(Some(v)) = self.read(chain, gauge, "voter()", &[]).await else { return false };
        matches!(self.read(chain, &addr_at(&v, 0), "isAlive(address)", &[T::Addr(gauge.into())]).await, Ok(Some(b)) if uint_at(&b, 0) == U256::ZERO)
    }

    async fn loose(&self, j: &Job, tokens: &[String]) -> Vec<String> {
        let mut list: Vec<String> = tokens.iter().filter(|t| !t.is_empty()).map(|t| t.to_lowercase()).collect();
        list.sort();
        list.dedup();
        let me = [T::Addr(j.wallet.clone())];
        let held = join_all(list.iter().map(|t| self.read(j.chain, t, "balanceOf(address)", &me))).await;
        list.into_iter().zip(held).filter(|(_, b)| matches!(b, Ok(Some(b)) if uint_at(b, 0) > U256::ZERO)).map(|(t, _)| t).collect()
    }

    // ---- prices ----

    async fn llama(&self, key: &str) -> Option<f64> {
        let v: Value = self.http.get(format!("https://coins.llama.fi/prices/current/{key}")).timeout(Duration::from_secs(10)).send().await.ok()?.json().await.ok()?;
        v["coins"][key]["price"].as_f64().filter(|p| *p > 0.0)
    }

    async fn oracle(&self, chain: i64, a: &str, b: &str) -> Option<String> {
        let r = self.read(chain, plan::REGISTRY, "oracleFor(address,address)", &[T::Addr(a.into()), T::Addr(b.into())]).await.ok()??;
        Some(addr_at(&r, 0)).filter(|o| o != plan::ZERO)
    }

    async fn usd(&self, chain: i64, token: &str) -> Option<f64> {
        let c = plan::chain(chain)?;
        let t = token.to_lowercase();
        if c.stables.contains(&t.as_str()) {
            return Some(1.0);
        }
        if c.weth == t {
            return self.llama("coingecko:ethereum").await;
        }
        if chain == 8453 {
            return self.llama(&format!("base:{t}")).await;
        }
        // From the registry's price pool against WETH, else against a stablecoin.
        for quote in std::iter::once(&c.weth).chain(c.stables) {
            let Some(pool) = self.oracle(chain, &t, quote).await else { continue };
            let t0 = addr_at(&self.read(chain, &pool, "token0()", &[]).await.ok()??, 0);
            let slot = self.read(chain, &pool, "slot0()", &[]).await.ok()??;
            let dec = |b: Option<Vec<u8>>| b.map(|b| uint_at(&b, 0).saturating_to::<u32>() as i32);
            let dt = dec(self.read(chain, &t, "decimals()", &[]).await.ok()?)?;
            let dq = dec(self.read(chain, quote, "decimals()", &[]).await.ok()?)?;
            let quote_usd = if *quote == c.weth { self.llama("coingecko:ethereum").await? } else { 1.0 };
            let sqrt = f(uint_at(&slot, 0)) / 2f64.powi(96);
            let raw = sqrt * sqrt;
            if raw <= 0.0 {
                return None;
            }
            return Some(if t0 == t { raw } else { 1.0 / raw } * 10f64.powi(dt - dq) * quote_usd);
        }
        None
    }

    /// The dollar value of the fees waiting in a position; None when neither side is a stablecoin or ETH.
    async fn fees_usd(&self, chain: i64, p: &One) -> Option<f64> {
        self.worth(chain, p, p.fees0, p.fees1).await
    }

    async fn worth(&self, chain: i64, p: &One, amount0: f64, amount1: f64) -> Option<f64> {
        let c = plan::chain(chain)?;
        let known = |t: &str| c.stables.contains(&t) || c.weth == t;
        let price01 = 1.0001f64.powf(p.tick as f64) * 10f64.powi(p.dec0 as i32 - p.dec1 as i32);
        let u0 = if known(&p.token0) { self.usd(chain, &p.token0).await } else { None };
        let u1 = if known(&p.token1) { self.usd(chain, &p.token1).await } else { None };
        let (u0, u1) = (u0.or(u1.map(|u| u * price01))?, u1.or(u0.filter(|_| price01 > 0.0).map(|u| u / price01))?);
        Some(amount0 / 10f64.powi(p.dec0 as i32) * u0 + amount1 / 10f64.powi(p.dec1 as i32) * u1)
    }

    // ---- transactions ----

    /// Asks one of the chain's own endpoints, which take transactions and see new blocks first.
    async fn direct(&self, url: &str, method: &str, params: &Value) -> Result<Value, String> {
        let v: Value = self.http.post(url).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).timeout(Duration::from_secs(10)).send().await.map_err(|e| e.without_url().to_string())?.json().await.map_err(|e| e.without_url().to_string())?;
        if v["error"].is_object() { Err(v["error"]["message"].as_str().unwrap_or("error").to_string()) } else { Ok(v["result"].clone()) }
    }

    async fn first(&self, chain: i64, method: &str, params: Value) -> Result<Value, String> {
        let mut last = "no endpoint".to_string();
        for url in endpoints(chain) {
            match self.direct(url, method, &params).await {
                Ok(v) if !v.is_null() => return Ok(v),
                Ok(_) => last = format!("{method}: no answer"),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    async fn broadcast(&self, chain: i64, raw: &str) {
        let params = json!([raw]);
        let sent = join_all(endpoints(chain).iter().map(|u| self.direct(u, "eth_sendRawTransaction", &params))).await;
        if sent.iter().all(Result::is_err) {
            tracing::warn!(chain, answers = ?sent, "auto management send (kept, sent again)");
        }
    }

    /// The receipt from whichever endpoint has it. An error only when none answered at all.
    async fn receipt(&self, chain: i64, hash: &str) -> Result<Option<Value>, String> {
        let params = json!([hash]);
        let own = join_all(endpoints(chain).iter().map(|u| self.direct(u, "eth_getTransactionReceipt", &params)));
        let (own, pool) = tokio::join!(own, crate::rewards::rpc(&self.http, chain, "eth_getTransactionReceipt", json!([hash])));
        let all: Vec<_> = own.into_iter().chain([pool]).collect();
        if all.iter().all(Result::is_err) {
            return Err("no node answered for the receipt".into());
        }
        Ok(all.into_iter().flatten().find(|r| r["status"].is_string()))
    }

    /// Dry run, store, send, wait. `after` = it follows another transaction, which a node may not have seen yet, so a
    /// refusal is asked again. An error means nothing is known yet (a stored transaction is followed by the next round).
    async fn transact(&self, j: &Job, kind: &str, to: &str, data: String, meta: Value, after: bool) -> Result<Sent, String> {
        // The owner may have paused it since the check began. Once a position is out of its gauge the rest must finish.
        if !after && !sqlx::query_scalar::<_, bool>("SELECT active FROM al_jobs WHERE id = $1").bind(&j.id).fetch_one(self.db).await.map_err(se)? {
            return Ok(Sent::Refused(None, "paused by the owner".into()));
        }
        let mut tries = if after { 4 } else { 1 };
        loop {
            tries -= 1;
            match self.view(j.chain, to, &data).await? {
                View::Answer(_) => break,
                View::Reverted(..) if tries > 0 => tokio::time::sleep(Duration::from_secs(2)).await,
                View::Reverted(d, m) => return Ok(Sent::Refused(plan::error_name(&d), m.chars().take(160).collect())),
            }
        }
        let call = json!([{ "from": self.agent.address, "to": to, "data": data }]);
        let gas = parse_u(&self.first(j.chain, "eth_estimateGas", call).await?).ok_or("no gas estimate")?.saturating_to::<u64>();
        // The estimate is for one block; a rebalance that lands a block later can need a little more.
        let gas = gas + gas * 3 / 10;
        let block = self.first(j.chain, "eth_getBlockByNumber", json!(["latest", false])).await?;
        let base = parse_u(&block["baseFeePerGas"]).ok_or("no base fee")?;
        let tip = self.first(j.chain, "eth_maxPriorityFeePerGas", json!([])).await.ok().and_then(|v| parse_u(&v)).unwrap_or(U256::from(1_000_000u64));
        let fee = base * U256::from(3u64) + tip;
        let me = &self.agent.address;
        let eth = parse_u(&self.first(j.chain, "eth_getBalance", json!([me, "latest"])).await?).ok_or("no balance")?;
        if eth < fee * U256::from(gas) {
            return Err(format!("The BTB agent is waiting for gas on {}", plan::chain(j.chain).map_or("this chain", |c| c.name)));
        }
        let count = parse_u(&self.first(j.chain, "eth_getTransactionCount", json!([me, "pending"])).await?).ok_or("no nonce")?.saturating_to::<u64>();
        // A node that is behind still answers a used nonce.
        let used: Option<i64> = sqlx::query_scalar("SELECT max(nonce) FROM al_txs WHERE chain = $1 AND state IN ('confirmed', 'reverted')").bind(j.chain).fetch_one(self.db).await.map_err(se)?;
        let nonce = count.max(used.map_or(0, |n| n as u64 + 1));
        let (raw, hash) = sign_1559(j.chain as u64, &self.agent, nonce, tip, fee, gas, to, &unhex(&data))?;
        let id: i64 = sqlx::query_scalar("INSERT INTO al_txs (job_id, chain, kind, nonce, tx_hash, raw_tx, meta, state, created_at, last_sent_at) VALUES ($1,$2,$3,$4,$5,$6,$7,'sent',$8,$8) RETURNING id")
            .bind(&j.id).bind(j.chain).bind(kind).bind(nonce as i64).bind(&hash).bind(&raw).bind(&meta).bind(now_ms()).fetch_one(self.db).await.map_err(se)?;
        self.broadcast(j.chain, &raw).await;
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if let Ok(Some(r)) = self.receipt(j.chain, &hash).await {
                return Ok(if record(self.db, id, &r).await? { Sent::Done(r["logs"].as_array().cloned().unwrap_or_default()) } else { Sent::Refused(None, format!("transaction {hash} reverted")) });
            }
        }
        Err(format!("{kind} {hash} is not confirmed yet"))
    }

    async fn run(&self, j: &Job, kind: &str, adapter: &str, params: Vec<u8>, after: bool) -> Result<Sent, String> {
        self.transact(j, kind, &j.wallet, plan::run(adapter, params), json!({}), after).await
    }

    /// A transaction still on its way from an earlier round. True when the chain is free for the next one.
    async fn follow(&self, chain: i64) -> Result<bool, String> {
        let sent: Option<(i64, i64, String, String, i64, i64)> = sqlx::query_as("SELECT id, nonce, tx_hash, raw_tx, created_at, last_sent_at FROM al_txs WHERE chain = $1 AND state = 'sent' ORDER BY id LIMIT 1").bind(chain).fetch_optional(self.db).await.map_err(se)?;
        let Some((id, nonce, hash, raw, created, last_sent)) = sent else { return Ok(true) };
        if let Some(r) = self.receipt(chain, &hash).await? {
            record(self.db, id, &r).await?;
            return Ok(true);
        }
        let count = parse_u(&self.first(chain, "eth_getTransactionCount", json!([self.agent.address, "latest"])).await?).ok_or("no nonce")?.saturating_to::<u64>() as i64;
        // Its nonce is used, minutes later still without a receipt: another transaction took it. The next check of the
        // position reads the chain, so nothing is lost or done twice.
        if count > nonce && now_ms() - created > 5 * 60_000 {
            sqlx::query("UPDATE al_txs SET state = 'replaced' WHERE id = $1 AND state = 'sent'").bind(id).execute(self.db).await.map_err(se)?;
            return Ok(true);
        }
        if now_ms() - last_sent > 60_000 {
            self.broadcast(chain, &raw).await;
            sqlx::query("UPDATE al_txs SET last_sent_at = $2 WHERE id = $1").bind(id).bind(now_ms()).execute(self.db).await.map_err(se)?;
        }
        Ok(false)
    }

    // ---- the round ----

    pub async fn round(&self, chain: i64) -> Result<(), String> {
        for _ in 0..100 {
            if !self.follow(chain).await? {
                return Ok(());
            }
            // Leased for ten minutes: a server that stops half way leaves it to be picked up again.
            let now = now_ms();
            let due: Option<Job> = sqlx::query_as("UPDATE al_jobs SET next_check_at = $2 + 600000 WHERE id = (SELECT id FROM al_jobs WHERE active AND chain = $1 AND next_check_at <= $2 ORDER BY next_check_at LIMIT 1) RETURNING *")
                .bind(chain).bind(now).fetch_optional(self.db).await.map_err(se)?;
            let Some(mut j) = due else { return Ok(()) };
            let (id, interval) = (j.id.clone(), j.interval_min * 60_000);
            let next = match self.check(&mut j).await {
                Ok(n) => n,
                Err(e) => {
                    super::report(format!("{} #{}: {e}", j.label, j.token_id));
                    Next::Unread(if e.contains("waiting for gas") { "The BTB agent is waiting for gas; retrying.".into() } else { "Could not finish the check; retrying.".into() })
                }
            };
            self.write(&j, &id, interval, next).await?;
        }
        Ok(())
    }

    async fn write(&self, j: &Job, id: &str, interval: i64, next: Next) -> Result<(), String> {
        let now = now_ms();
        let q = match next {
            Next::Done => return Ok(()),
            Next::Settle(status, note, after, free) => sqlx::query("UPDATE al_jobs SET status = $2, note = $3, next_check_at = $4, retry_next = $5, gone = 0, failures = 0, dirty = true, updated_at = $6 WHERE id = $1 AND active")
                .bind(id).bind(status).bind(note).bind(now + after).bind(free).bind(now),
            Next::Unread(note) => sqlx::query("UPDATE al_jobs SET note = $2, next_check_at = $3, dirty = true, updated_at = $4 WHERE id = $1 AND active").bind(id).bind(note).bind(now + RETRY_MS.min(interval)).bind(now),
            Next::Gone(_) if j.gone == 0 => sqlx::query("UPDATE al_jobs SET gone = 1, next_check_at = $2, retry_next = true, updated_at = $3 WHERE id = $1 AND active").bind(id).bind(now + 60_000).bind(now),
            Next::Gone(why) => sqlx::query("UPDATE al_jobs SET active = false, status = 'stopped', note = $2, dirty = true, updated_at = $3 WHERE id = $1 AND active").bind(id).bind(why).bind(now),
            Next::Failed(note) => {
                let paused: Option<bool> = sqlx::query_scalar("UPDATE al_jobs SET failures = failures + 1, note = $2, next_check_at = $3, active = failures + 1 < $4, status = CASE WHEN failures + 1 < $4 THEN status ELSE 'paused' END, dirty = true, updated_at = $5 WHERE id = $1 AND active RETURNING NOT active")
                    .bind(id).bind(note).bind(now + RETRY_MS).bind(MAX_FAILURES).bind(now).fetch_optional(self.db).await.map_err(se)?;
                if paused == Some(true) {
                    self.tell(j, "Auto-rebalance paused", &format!("{}: auto-rebalance paused after repeated failures. Nothing was charged for them.", j.label)).await?;
                }
                return Ok(());
            }
        };
        q.execute(self.db).await.map(|_| ()).map_err(se)
    }

    /// A message for the owner's inbox and devices.
    async fn tell(&self, j: &Job, title: &str, message: &str) -> Result<(), String> {
        let mut c = self.db.acquire().await.map_err(se)?;
        outbox(&mut c, &j.id, &format!("tell:{}:{}", j.id, now_ms()), json!({ "event": { "title": title, "message": message } })).await
    }

    async fn check(&self, j: &mut Job) -> Result<Next, String> {
        let interval = j.interval_min * 60_000;
        let Some(adapter) = plan::adapter_for(j.chain, &j.pm) else { return Ok(Next::Gone("This position is no longer supported.")) };
        let id: U256 = j.token_id.parse().map_err(|_| "bad position id")?;

        // Where is the NFT: in the wallet, or staked by the wallet?
        let mut staked = false;
        let Some(holder) = self.read(j.chain, &j.pm, "ownerOf(uint256)", &[word(id)]).await?.map(|b| addr_at(&b, 0)) else {
            // Burned: rebuilt from the wallet by its owner, or by a transaction this server lost sight of.
            return Ok(match self.replacement(j).await? {
                Some(new) => {
                    let body = json!({ "carry": { "from": j.token_id, "to": new.to_string() } });
                    let mut tx = self.db.begin().await.map_err(se)?;
                    sqlx::query("UPDATE al_jobs SET token_id = $2 WHERE id = $1").bind(&j.id).bind(new.to_string()).execute(&mut *tx).await.map_err(se)?;
                    outbox(&mut tx, &j.id, &format!("carry:{}:{new}", j.id), body).await?;
                    tx.commit().await.map_err(se)?;
                    Next::Settle("watching", None, 5_000, false)
                }
                None => Next::Gone("The position no longer exists."),
            });
        };
        if holder == j.wallet {
            if let Some(g) = j.restake.clone() {
                // Compounding stopped between taking it out and putting it back.
                staked = !self.gauge_dead(j.chain, &g).await && matches!(self.run(j, "stake", plan::stake_adapter(j.chain, &j.pm), plan::gauge(plan::STAKE, &g, id), true).await?, Sent::Done(_));
            }
            if !staked && j.gauge.is_some() {
                // Unstaked outside this app.
                self.set_gauge(j, None).await?;
            }
        } else {
            if let Some(g) = j.gauge.clone() {
                staked = self.staked_in(j, &g, &holder, id).await?;
            }
            // Staked somewhere the job does not know: believed only for a gauge the BTB registry trusts.
            if !staked && self.read(j.chain, plan::REGISTRY, "isTarget(address)", &[T::Addr(holder.clone())]).await?.is_some_and(|b| uint_at(&b, 0) == U256::from(1u64)) && self.staked_in(j, &holder, &holder, id).await? {
                self.set_gauge(j, Some(holder.clone())).await?;
                staked = true;
            }
            if !staked {
                return Ok(Next::Gone("The position left the auto wallet."));
            }
            // It never left its gauge: an unstake later is its owner's own and must not be undone.
            if j.restake.is_some() {
                self.set_gauge(j, j.gauge.clone()).await?;
            }
        }

        // A killed gauge pays nothing and keeps the fees: leave it for good. Gas is BTB's, nothing is charged.
        if staked && let Some(g) = j.gauge.clone() && self.gauge_dead(j.chain, &g).await
            && let Sent::Done(_) = self.run(j, "leave", plan::stake_adapter(j.chain, &j.pm), plan::gauge(plan::UNSTAKE, &g, id), false).await?
        {
            self.set_gauge(j, None).await?;
            staked = false;
        }

        let p = read_exact(&self.http, j.chain, &j.pm, &[id.saturating_to::<u128>()]).await?.pop().ok_or("no position")?;
        if p.liquidity == 0 {
            return Ok(Next::Gone("The position is empty."));
        }
        let ranged = in_range(&p);
        let now = now_ms();

        // Paid only now that the read worked, and never twice for one check.
        let charge = !j.retry_next;
        let reference = format!("check:{}:{now}", j.id);
        let mut tx = self.db.begin().await.map_err(se)?;
        sqlx::query("UPDATE al_jobs SET last_in_range = $2, last_checked_at = $3, snapshot = $4, snapshot_staked = $5, pool = $6, checks = checks + $7, retry_next = true, gone = 0, dirty = true, updated_at = $3 WHERE id = $1")
            .bind(&j.id).bind(ranged).bind(now).bind(snapshot(j, &p)).bind(staked).bind(&p.pool).bind(charge as i64).execute(&mut *tx).await.map_err(se)?;
        if charge {
            let broke = json!({ "title": "Auto-rebalance paused", "message": format!("{}: auto-rebalance paused, your BTB balance ran out.", j.label) });
            outbox(&mut tx, &j.id, &reference, json!({ "charge": { "kind": "check", "cost": plan::CHECK_BTB }, "broke": broke })).await?;
        }
        tx.commit().await.map_err(se)?;
        if charge && !deliver(self.db, &reference).await? {
            return Ok(Next::Done);
        }

        if p.algebra && now - j.last_claim_at.unwrap_or(0) >= plan::REWARD_CLAIM_EVERY_MS {
            sqlx::query("UPDATE al_jobs SET last_claim_at = $2 WHERE id = $1").bind(&j.id).bind(now).execute(self.db).await.map_err(se)?;
            // Never holds up the rest, unless its transaction is still on the way: the next one has to wait for it.
            match self.claim_lute(j, adapter).await {
                Ok(got) if got > 0.0 => self.tell(j, "LUTE rewards claimed", &format!("{}: {got:.2} LUTE in Alandale rewards was claimed and sent to your wallet.", j.label)).await?,
                Ok(_) => {}
                Err(e) if e.contains("not confirmed") => return Err(e),
                Err(e) => super::report(format!("{} rewards: {e}", j.label)),
            }
        }

        if ranged {
            if j.compound && now - j.last_compounded_at.unwrap_or(0) >= plan::COMPOUND_COOLDOWN_MS {
                self.compound(j, adapter, id, &p, staked).await?;
            }
            return Ok(Next::Settle("watching", None, interval, false));
        }
        if beside_price(&p) {
            return Ok(Next::Settle("watching", Some("Right next to the price, waiting for it to reach the range. Nothing to move.".into()), interval, false));
        }
        if self.too_dear(j, &p).await? {
            return Ok(Next::Done);
        }
        self.rebalance(j, adapter, id, &p, staked).await
    }

    /// Weighs what the owner has paid, and the next move, against what the position is worth: tells them once when the
    /// costs passed its value, and pauses once when a single move also takes a tenth of it. Resumed, it is left alone.
    async fn too_dear(&self, j: &Job, p: &One) -> Result<bool, String> {
        let Some(value) = self.worth(j.chain, p, p.amount0 + p.fees0, p.amount1 + p.fees1).await else { return Ok(false) };
        sqlx::query("UPDATE al_jobs SET value_usd = $2, dirty = true WHERE id = $1").bind(&j.id).bind(value).execute(self.db).await.map_err(se)?;
        let next = plan::action_btb(j.chain) as f64 * plan::BTB_USD;
        let (spent, pause) = match dear(j.spent_btb * plan::BTB_USD, next, value, j.cost_said) {
            Dear::Fine => return Ok(false),
            Dear::Tell(s) => (s, false),
            Dear::Pause(s) => (s, true),
        };
        let facts = format!("{} rebalances have cost about ${spent:.2} in BTB, the position is worth about ${value:.2}, and the next move costs ${next:.2}", j.rebalances);
        if pause {
            let note = format!("Paused to save your BTB: {facts}. Resume it if you still want it managed.");
            sqlx::query("UPDATE al_jobs SET active = false, status = 'paused', note = $2, cost_said = 2, retry_next = false, dirty = true, updated_at = $3 WHERE id = $1 AND active").bind(&j.id).bind(note).bind(now_ms()).execute(self.db).await.map_err(se)?;
            self.tell(j, "Auto-rebalance paused: it costs more than it is worth", &format!("{} #{}: {facts}. It was not moved. Resume it in Portfolio if you still want it managed; it will not be paused for this again.", j.label, j.token_id)).await?;
        } else {
            sqlx::query("UPDATE al_jobs SET cost_said = 1 WHERE id = $1").bind(&j.id).execute(self.db).await.map_err(se)?;
            self.tell(j, "Auto-rebalance costs passed the position's value", &format!("{} #{}: {facts}. A wider range or a longer check interval costs less.", j.label, j.token_id)).await?;
        }
        Ok(pause)
    }

    async fn set_gauge(&self, j: &mut Job, gauge: Option<String>) -> Result<(), String> {
        sqlx::query("UPDATE al_jobs SET gauge = $2, restake = NULL, dirty = true, updated_at = $3 WHERE id = $1").bind(&j.id).bind(&gauge).bind(now_ms()).execute(self.db).await.map_err(se)?;
        j.gauge = gauge;
        j.restake = None;
        Ok(())
    }

    /// The newest position in the same pool that the wallet holds or has staked and that no other job looks after.
    async fn replacement(&self, j: &Job) -> Result<Option<U256>, String> {
        let old: Value = j.snapshot.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
        let (Some(t0), Some(t1)) = (old["token0"].as_str().map(str::to_lowercase), old["token1"].as_str().map(str::to_lowercase)) else { return Ok(None) };
        let me = T::Addr(j.wallet.clone());
        let mut ids: Vec<U256> = vec![];
        let mut holders = vec![j.pm.clone()];
        if let Some(g) = &j.gauge {
            match self.read(j.chain, g, "stakedValues(address)", &[me.clone()]).await? {
                Some(b) => ids.extend((0..uint_at(&b, 1).saturating_to::<usize>().min(500)).map(|i| uint_at(&b, i + 2))),
                None => holders.push(g.clone()),
            }
        }
        for h in holders {
            let n: usize = uint_at(&self.read(j.chain, &h, "balanceOf(address)", &[me.clone()]).await?.ok_or("could not list positions")?, 0).saturating_to();
            for i in 0..n.min(200) {
                ids.push(uint_at(&self.read(j.chain, &h, "tokenOfOwnerByIndex(address,uint256)", &[me.clone(), T::U(i as u128)]).await?.ok_or("could not list positions")?, 0));
            }
        }
        let taken: Vec<String> = sqlx::query_scalar("SELECT token_id FROM al_jobs WHERE address = $1 AND chain = $2 AND pm = $3").bind(&j.address).bind(j.chain).bind(&j.pm).fetch_all(self.db).await.map_err(se)?;
        ids.retain(|i| !taken.contains(&i.to_string()));
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            return Ok(None);
        }
        let short: Vec<u128> = ids.iter().map(|i| i.saturating_to()).collect();
        let found = read_exact(&self.http, j.chain, &j.pm, &short).await?;
        // The same pool, by its address when the last check knew it.
        Ok(ids.into_iter().zip(found).filter(|(_, p)| p.liquidity > 0 && p.token0 == t0 && p.token1 == t1 && j.pool.as_ref().is_none_or(|x| x.eq_ignore_ascii_case(&p.pool))).map(|x| x.0).max())
    }

    // ---- actions ----

    /// Sends loose tokens in the wallet to its owner first, so an action uses only what its own position returns. Never
    /// blocks that action, unless the transaction is still on its way.
    async fn sweep(&self, j: &Job, tokens: &[String]) -> Result<(), String> {
        if self.version(j).await? < 4 {
            return Ok(());
        }
        let loose = self.loose(j, tokens).await;
        if !loose.is_empty() {
            self.transact(j, "sweep", &j.wallet, plan::sweep(&loose), json!({}), false).await?;
        }
        Ok(())
    }

    async fn can_pay(&self, j: &Job) -> Result<bool, String> {
        let (free, total) = balance(&j.address).await?;
        Ok(free > 0 || total >= plan::action_btb(j.chain) as f64)
    }

    async fn rebalance(&self, j: &Job, adapter: &'static str, id: U256, p: &One, staked: bool) -> Result<Next, String> {
        let interval = j.interval_min * 60_000;
        // The wallet asks the pool for its average price. A pool without that history would refuse.
        let ago = T::Arr(vec![T::U(plan::TWAP_WINDOW), T::U(0)]);
        let history = if p.algebra {
            let plugin = addr_at(&self.read(j.chain, &p.pool, "plugin()", &[]).await?.ok_or("no plugin")?, 0);
            self.read(j.chain, &plugin, "getTimepoints(uint32[])", &[ago]).await?
        } else {
            self.read(j.chain, &p.pool, "observe(uint32[])", &[ago]).await?
        };
        if history.is_none() {
            let grown = !p.algebra && self.grow(j, &p.pool).await?;
            let note = if grown { "Out of range. This pool kept too little price history; BTB extended it and will rebalance once 10 minutes are recorded." } else { "Out of range. This pool does not record enough price history to rebalance safely, so it is left as it is." };
            if !grown && j.note.as_deref() != Some(note) {
                self.tell(j, "Cannot rebalance this pool", &format!("{}: {note}", j.label)).await?;
            }
            return Ok(Next::Settle("waiting", Some(note.into()), if grown { interval.min(RETRY_MS) } else { interval }, false));
        }
        // A price pushed to the end of the scale, or no liquidity at it, is no price to move next to.
        let empty = self.read(j.chain, &p.pool, "liquidity()", &[]).await?.is_some_and(|b| uint_at(&b, 0) == U256::ZERO);
        let edge = p.tick.abs() >= plan::EDGE_TICK;
        if edge || empty {
            let note = if edge { "Out of range, but this pool's price was pushed to the very edge (one side was swapped out). Your position is safe and untouched; BTB waits for the pool to recover instead of moving next to a broken price." } else { "Out of range, but this pool has no liquidity at its current price, so it has no real price to move next to. Your position is safe and untouched; BTB checks again later." };
            if j.note.as_deref() != Some(note) {
                self.tell(j, "Pool price is broken", &format!("{}: {note}", j.label)).await?;
            }
            return Ok(Next::Settle("waiting", Some(note.into()), interval, false));
        }
        let cost = plan::action_btb(j.chain);
        if !self.can_pay(j).await? {
            let note = format!("Out of range. A rebalance needs {} BTB; top up to let it run.", with_commas(cost));
            if j.status != "short" {
                self.tell(j, "Top up to rebalance", &format!("{} is out of range. {note}", j.label)).await?;
            }
            return Ok(Next::Settle("short", Some(note), interval, false));
        }

        // Without its batch code the agent's address would take the call and do nothing.
        let code = self.first(j.chain, "eth_getCode", json!([self.agent.address, "latest"])).await?;
        if !code.as_str().is_some_and(|c| c.eq_ignore_ascii_case(&format!("0xef0100{}", &plan::AGENT_BATCH[2..]))) {
            return Err("the agent's address no longer runs its batch code".into());
        }

        // One transaction, all or nothing: unstake (or collect the fees), send that income and anything loose to the owner
        // unless it is to be compounded, move the position, stake it again.
        let mut before = self.before(j, adapter, id, p, staked).await?;
        let gauge = j.gauge.clone().filter(|_| staked);
        let mut moved = None;
        for restake in [gauge.as_ref(), None] {
            let mut steps = std::mem::take(&mut before);
            steps.push(Step::Run(adapter, plan::rebalance(&j.pm, id, deadline())));
            if let Some(g) = restake {
                steps.push(Step::StakeNewest(plan::stake_adapter(j.chain, &j.pm), plan::gauge(plan::STAKE, g, U256::ZERO), j.pm.clone()));
            }
            let data = plan::batch(&j.wallet, &steps);
            let r = self.transact(j, "rebalance", &self.agent.address, data, json!({ "staked": restake.is_some() }), false).await?;
            let refused_stake = matches!(&r, Sent::Refused(name, _) if restake.is_some() && !name.is_some_and(|n| plan::wait_reason(n).is_some() || n == "DailyLimitReached" || n == "Paused"));
            moved = Some(r);
            if !refused_stake {
                break;
            }
            // The gauge may be what refused: once more, leaving the new position in the wallet.
            before = self.before(j, adapter, id, p, staked).await?;
        }
        Ok(match moved {
            Some(Sent::Done(_)) => Next::Settle("watching", None, interval, false),
            Some(Sent::Refused(Some(name), _)) if plan::wait_reason(name).is_some() => Next::Settle("waiting", plan::wait_reason(name).map(String::from), interval.min(15 * 60_000), false),
            Some(Sent::Refused(Some("DailyLimitReached"), _)) => {
                let note = "Out of range, but the agent used today's action limit in your auto wallet. It continues after midnight UTC, or raise the limit below.";
                if j.note.as_deref() != Some(note) {
                    self.tell(j, "Daily agent limit reached", &format!("{}: {note}", j.label)).await?;
                }
                Next::Settle("waiting", Some(note.into()), 86_400_000 - now_ms().rem_euclid(86_400_000) + 60_000, false)
            }
            Some(Sent::Refused(name, message)) => Next::Failed(format!("Rebalance refused ({}); retrying.", name.map_or(message, String::from))),
            None => Next::Failed("Rebalance refused; retrying.".into()),
        })
    }

    /// What comes before the move in its transaction.
    async fn before(&self, j: &Job, adapter: &'static str, id: U256, p: &One, staked: bool) -> Result<Vec<Step>, String> {
        let weth = plan::chain(j.chain).map_or("", |c| c.weth);
        let tokens: Vec<String> = [p.token0.as_str(), &p.token1, plan::reward_for(j.chain, &j.pm).map_or("", |r| r.0), weth].iter().map(|s| s.to_string()).collect();
        let v4 = self.version(j).await? >= 4;
        let mut steps = vec![];
        if let Some(g) = j.gauge.as_ref().filter(|_| staked) {
            steps.push(Step::Run(plan::stake_adapter(j.chain, &j.pm), plan::gauge(plan::UNSTAKE, g, id)));
        }
        if v4 && !j.compound {
            if !staked {
                steps.push(Step::Run(adapter, plan::collect(&j.pm, id)));
            }
            steps.push(Step::Call(plan::sweep(&tokens)));
        } else if v4 && !self.loose(j, &tokens).await.is_empty() {
            steps.insert(0, Step::Call(plan::sweep(&tokens)));
        }
        Ok(steps)
    }

    /// Makes the pool keep enough price history. True when it does, or now will.
    async fn grow(&self, j: &Job, pool: &str) -> Result<bool, String> {
        let slot = self.read(j.chain, pool, "slot0()", &[]).await?.ok_or("no slot0")?;
        if uint_at(&slot, 4) >= U256::from(plan::MIN_OBSERVATIONS) {
            return Ok(true);
        }
        let data = calldata("increaseObservationCardinalityNext(uint16)", &[T::U(plan::MIN_OBSERVATIONS)]);
        Ok(matches!(self.transact(j, "grow", pool, data, json!({}), false).await?, Sent::Done(_)))
    }

    /// Alandale signs each wallet's running LUTE total; the rewarder pays it only to that wallet. Then it goes to the owner.
    async fn claim_lute(&self, j: &Job, adapter: &str) -> Result<f64, String> {
        let r = self.http.get(format!("https://app.alandale.xyz/api/claim?address={}", j.wallet)).timeout(Duration::from_secs(10)).send().await.map_err(|e| e.without_url().to_string())?;
        if !r.status().is_success() {
            return Ok(0.0);
        }
        let v: Value = r.json().await.map_err(|e| e.to_string())?;
        let n = |k: &str| v[k].as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse::<U256>().ok());
        let (Some(total), Some(until), sig) = (n("totalAmount"), n("deadline"), unhex(v["signature"].as_str().unwrap_or(""))) else { return Ok(0.0) };
        if sig.len() != 65 || until <= U256::from(now_ms() as u64 / 1000 + 120) {
            return Ok(0.0);
        }
        let claimed = uint_at(&self.read(j.chain, plan::ALANDALE_REWARDER, "claimed(address)", &[T::Addr(j.wallet.clone())]).await?.ok_or("no claimed total")?, 0);
        let due = f(total.saturating_sub(claimed)) / 1e18;
        if due < 1.0 || !matches!(self.run(j, "claim", adapter, plan::claim_reward(plan::ALANDALE_REWARDER, total, until, &sig), false).await?, Sent::Done(_)) {
            return Ok(0.0);
        }
        self.sweep(j, &[plan::LUTE.into()]).await?;
        Ok(due)
    }

    /// Puts what an in range position earned back into it, once that is worth several times the price. A refusal is
    /// tried again at a later check and costs nothing.
    async fn compound(&self, j: &Job, adapter: &str, id: U256, p: &One, staked: bool) -> Result<(), String> {
        let min = plan::compound_min_usd(j.chain);
        match j.gauge.as_ref().filter(|_| staked) {
            None => {
                let Some(value) = self.fees_usd(j.chain, p).await.filter(|v| *v >= min) else { return Ok(()) };
                if self.can_pay(j).await? {
                    self.compound_fees(j, adapter, id, p, value).await?;
                }
            }
            Some(g) => {
                let Some((token, symbol)) = plan::reward_for(j.chain, &j.pm) else { return Ok(()) };
                let me = T::Addr(j.wallet.clone());
                let earned = if plan::is_farm(j.chain, &j.pm) {
                    self.read(j.chain, g, "pendingReward(uint256)", &[word(id)]).await?
                } else if j.pm == plan::AERO_PM {
                    self.read(j.chain, g, "earned(address,uint256[])", &[me, T::Arr(vec![word(id)])]).await?
                } else {
                    self.read(j.chain, g, "earned(address,uint256)", &[me, word(id)]).await?
                };
                let Some(earned) = earned.map(|b| f(uint_at(&b, 0)) / 1e18) else { return Ok(()) };
                let Some(value) = self.usd(j.chain, token).await.map(|u| u * earned).filter(|v| *v >= min) else { return Ok(()) };
                if self.can_pay(j).await? {
                    self.compound_rewards(j, adapter, id, p, g, (token, symbol), value).await?;
                }
            }
        }
        Ok(())
    }

    async fn listed(&self, chain: i64, pool: &str) -> Result<bool, String> {
        Ok(self.read(chain, plan::REGISTRY, "isListedPool(address)", &[T::Addr(pool.into())]).await?.is_some_and(|b| uint_at(&b, 0) == U256::from(1u64)))
    }

    async fn compound_fees(&self, j: &Job, adapter: &str, id: U256, p: &One, value: f64) -> Result<(), String> {
        self.sweep(j, &[p.token0.clone(), p.token1.clone()]).await?;
        let message = format!("{}: about ${value:.2} of fees went back into the position. {{paid}}", j.label);
        let meta = json!({ "title": "Fees compounded", "message": message });
        // In a pool BTB lists the agent collects first and adds exactly that; elsewhere the adapter does both.
        let (mut a0, mut a1, mut after) = (U256::ZERO, U256::ZERO, false);
        if self.listed(j.chain, &p.pool).await? {
            let Sent::Done(logs) = self.run(j, "collect", adapter, plan::collect(&j.pm, id), false).await? else { return Ok(()) };
            (a0, a1, after) = (net_in(&logs, &p.token0, &j.wallet), net_in(&logs, &p.token1, &j.wallet), true);
        }
        self.transact(j, "compound", &j.wallet, plan::run(adapter, plan::compound(&j.pm, id, a0, a1, deadline())), meta, after).await.map(|_| ())
    }

    #[allow(clippy::too_many_arguments)]
    async fn compound_rewards(&self, j: &Job, adapter: &str, id: U256, p: &One, gauge: &str, reward: (&str, &str), value: f64) -> Result<(), String> {
        let c = plan::chain(j.chain).ok_or("unknown chain")?;
        let pair = [p.token0.to_lowercase(), p.token1.to_lowercase()];
        if !self.listed(j.chain, &p.pool).await? {
            return Ok(());
        }
        // The token rewards are sold into first: one BTB has a price for, against the reward and against the pair.
        let mut hub = pair.iter().find(|t| *t == reward.0).cloned();
        if hub.is_none() {
            for h in pair.iter().map(String::as_str).chain([c.weth]).chain(c.stables.iter().copied()) {
                let mut ok = self.oracle(j.chain, reward.0, h).await.is_some();
                for t in pair.iter().filter(|t| *t != h) {
                    ok = ok && self.oracle(j.chain, h, t).await.is_some();
                }
                if ok {
                    hub = Some(h.to_string());
                    break;
                }
            }
        }
        let (Some(hub), Some(u0), Some(u1)) = (hub, self.usd(j.chain, &pair[0]).await, self.usd(j.chain, &pair[1]).await) else { return Ok(()) };
        let (v0, v1) = (p.amount0 / 10f64.powi(p.dec0 as i32) * u0, p.amount1 / 10f64.powi(p.dec1 as i32) * u1);
        let share = [v0 / (v0 + v1).max(1e-12), v1 / (v0 + v1).max(1e-12)];

        self.sweep(j, &[pair[0].clone(), pair[1].clone(), reward.0.to_string()]).await?;
        let stake_adapter = plan::stake_adapter(j.chain, &j.pm);
        // Written down first: whatever happens from here, a check finds that it has to go back.
        sqlx::query("UPDATE al_jobs SET restake = $2 WHERE id = $1").bind(&j.id).bind(gauge).execute(self.db).await.map_err(se)?;
        let Sent::Done(logs) = self.run(j, "unstake", stake_adapter, plan::gauge(plan::UNSTAKE, gauge, id), false).await? else { return Ok(()) };
        let sold = self.sell(j, &pair, &hub, share, reward.0, net_in(&logs, reward.0, &j.wallet)).await;
        let added = match &sold {
            Ok(Some([a0, a1])) => {
                let message = format!("{}: about ${value:.2} of {} was sold into the position and it is staked again. {{paid}}", j.label, reward.1);
                let data = plan::run(adapter, plan::compound(&j.pm, id, *a0, *a1, deadline()));
                self.transact(j, "compound", &j.wallet, data, json!({ "title": "Rewards compounded", "message": message }), true).await.map(|_| ())
            }
            Ok(None) => Ok(()),
            Err(e) => Err(e.clone()),
        };
        // One still on its way holds the nonce: the next round follows it, and the next check stakes the position again.
        if added.as_ref().is_err_and(|e| e.contains("not confirmed")) {
            return added;
        }
        self.run(j, "stake", stake_adapter, plan::gauge(plan::STAKE, gauge, id), true).await?;
        added
    }

    /// Sells the rewards into the pair in the position's own mix. None when a swap was refused.
    async fn sell(&self, j: &Job, pair: &[String; 2], hub: &str, share: [f64; 2], reward: &str, gain: U256) -> Result<Option<[U256; 2]>, String> {
        let mut in_hub = gain;
        if hub != reward {
            let Some(got) = self.swap(j, reward, hub, gain).await? else { return Ok(None) };
            in_hub = got;
        }
        let mut out = [U256::ZERO; 2];
        let mut left = in_hub;
        for i in 0..2 {
            if pair[i] != hub {
                let part = in_hub * U256::from((share[i] * 10_000.0).round() as u64) / U256::from(10_000u64);
                let Some(got) = self.swap(j, hub, &pair[i], part).await? else { return Ok(None) };
                out[i] = got;
                left = left.saturating_sub(part);
            }
        }
        if let Some(i) = pair.iter().position(|t| t == hub) {
            out[i] = left;
        }
        Ok(Some(out))
    }

    /// One swap through KyberSwap inside the wallet. The route is only a proposal: the wallet refuses anything under the
    /// average price less its own limit.
    async fn swap(&self, j: &Job, from: &str, to: &str, amount: U256) -> Result<Option<U256>, String> {
        if amount == U256::ZERO {
            return Ok(Some(U256::ZERO));
        }
        let c = plan::chain(j.chain).ok_or("unknown chain")?;
        let route = crate::swap::kyber_fetch(&self.http, &format!("{}/api/v1/routes", c.kyber), &format!("tokenIn={from}&tokenOut={to}&amountIn={amount}"), None).await;
        let Ok(route) = route else { return Ok(None) };
        let body = json!({ "routeSummary": route["data"]["routeSummary"], "sender": j.wallet, "recipient": j.wallet, "slippageTolerance": c.slippage_bps });
        let Ok(built) = crate::swap::kyber_fetch(&self.http, &format!("{}/api/v1/route/build", c.kyber), "", Some(&body)).await else { return Ok(None) };
        let d = &built["data"];
        let (Some(data), true) = (d["data"].as_str(), d["routerAddress"].as_str().is_some_and(|r| r.eq_ignore_ascii_case(plan::KYBER_ROUTER))) else { return Ok(None) };
        Ok(match self.run(j, "swap", plan::SWAP_ADAPTER, plan::swap(from, to, amount, &unhex(data)), true).await? {
            Sent::Done(logs) => Some(net_in(&logs, to, &j.wallet)),
            Sent::Refused(..) => None,
        })
    }
}

/// Writes down what a mined transaction did, in one step with its receipt and only once. True when it succeeded.
pub(super) async fn record(db: &PgPool, id: i64, receipt: &Value) -> Result<bool, String> {
    let ok = receipt["status"].as_str() == Some("0x1");
    let now = now_ms();
    let mut tx = db.begin().await.map_err(se)?;
    let row: Option<(String, String, String, Value)> = sqlx::query_as("UPDATE al_txs SET state = $2 WHERE id = $1 AND state = 'sent' RETURNING job_id, kind, tx_hash, meta")
        .bind(id).bind(if ok { "confirmed" } else { "reverted" }).fetch_optional(&mut *tx).await.map_err(se)?;
    let Some((job, kind, hash, meta)) = row.filter(|_| ok) else {
        tx.commit().await.map_err(se)?;
        return Ok(ok);
    };
    let j: Job = sqlx::query_as("SELECT * FROM al_jobs WHERE id = $1 FOR UPDATE").bind(&job).fetch_one(&mut *tx).await.map_err(se)?;
    let charge = json!({ "kind": "action", "cost": plan::action_btb(j.chain) });
    match kind.as_str() {
        "rebalance" => {
            let Some(new) = minted(receipt["logs"].as_array().map_or(&[][..], |l| l), &j.pm, &j.wallet).map(|n| n.to_string()) else {
                // The next check reads from the chain where the position is.
                tracing::error!(hash, "a rebalance without a new position in its receipt");
                tx.commit().await.map_err(se)?;
                return Ok(true);
            };
            let staked = meta["staked"] == true;
            sqlx::query("UPDATE al_jobs SET token_id = $2, gauge = CASE WHEN $3 THEN gauge END, last_rebalanced_at = $4, last_in_range = true, rebalances = rebalances + 1, failures = 0, status = CASE WHEN active THEN 'watching' ELSE status END, note = NULL, dirty = true, updated_at = $4 WHERE id = $1")
                .bind(&job).bind(&new).bind(staked).bind(now).execute(&mut *tx).await.map_err(se)?;
            let tail = if j.gauge.is_some() && !staked { " It is not staked right now; the gauge refused it." } else { "" };
            let message = format!("{} was out of range and has been moved next to the price. {{paid}}{tail}", j.label);
            outbox(&mut tx, &job, &format!("tx:{hash}"), json!({ "charge": charge, "event": { "title": "Rebalanced", "message": message }, "carry": { "from": j.token_id, "to": new }, "xp": true })).await?;
        }
        "compound" => {
            sqlx::query("UPDATE al_jobs SET compounds = compounds + 1, last_compounded_at = $2, dirty = true, updated_at = $2 WHERE id = $1").bind(&job).bind(now).execute(&mut *tx).await.map_err(se)?;
            outbox(&mut tx, &job, &format!("tx:{hash}"), json!({ "charge": charge, "event": meta })).await?;
        }
        "stake" => {
            sqlx::query("UPDATE al_jobs SET gauge = coalesce(restake, gauge), restake = NULL, dirty = true, updated_at = $2 WHERE id = $1").bind(&job).bind(now).execute(&mut *tx).await.map_err(se)?;
        }
        _ => {}
    }
    tx.commit().await.map_err(se)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costs_are_weighed_against_the_position() {
        // Position 31415 on Robinhood Chain, 2026-12-24: 597 moves for 9,955,613 BTB, worth about $2.
        let (spent, next) = (9_955_613.0 * plan::BTB_USD, plan::action_btb(4663) as f64 * plan::BTB_USD);
        assert!((spent - 298.67).abs() < 0.01 && (next - 0.5).abs() < 0.01);
        assert_eq!(dear(spent, next, 2.0, 0), Dear::Pause(spent));
        assert_eq!(dear(spent, next, 2.0, 1), Dear::Pause(spent));
        // Its owner resumed it: never again.
        assert_eq!(dear(spent, next, 2.0, 2), Dear::Fine);
        // Costs passed the value, but a move is a small part of it: told once.
        assert_eq!(dear(30.0, 0.5, 25.0, 0), Dear::Tell(30.0));
        assert_eq!(dear(30.0, 0.5, 25.0, 1), Dear::Fine);
        // New and small: nothing was wasted yet.
        assert_eq!(dear(0.5, 0.5, 4.0, 0), Dear::Fine);
    }

    /// Against the chains, read only: every active position in Convex is read, and the exact transaction that would move
    /// it is dry run as the agent. Nothing is signed. AUTOLP_JOBS=<file of Convex rows> cargo test real_positions -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn real_positions_dry_run() {
        let url = std::env::var("AUTOLP_TEST_DB").unwrap();
        let db: &'static PgPool = Box::leak(Box::new(PgPool::connect(&url).await.unwrap()));
        super::super::init(&Some(db.clone())).await;
        let rows: Vec<Value> = std::fs::read_to_string(std::env::var("AUTOLP_JOBS").unwrap()).unwrap().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        super::super::load(db, &rows).await.unwrap();
        // A throwaway key: calls are only simulated, from the agent's address.
        unsafe { std::env::set_var("AUTOLP_FAKE_KEY", "07".repeat(32)) };
        let mut agent = crate::rewards::signer_from("AUTOLP_FAKE_KEY").unwrap();
        agent.address = plan::AGENT.into();
        let e = Engine { http: reqwest::Client::new(), db, agent };
        let jobs: Vec<Job> = sqlx::query_as("SELECT * FROM al_jobs WHERE active AND token_id = ANY($1)").bind(rows.iter().filter_map(|r| r["tokenId"].as_str()).collect::<Vec<_>>()).fetch_all(db).await.unwrap();
        assert!(!jobs.is_empty());
        let mut bad = 0;
        for j in &jobs {
            let id: U256 = j.token_id.parse().unwrap();
            let line = async {
                let holder = addr_at(&e.read(j.chain, &j.pm, "ownerOf(uint256)", &[word(id)]).await?.ok_or("burned")?, 0);
                let staked = match &j.gauge { Some(g) => e.staked_in(j, g, &holder, id).await?, None => false };
                let dead = match &j.gauge { Some(g) => e.gauge_dead(j.chain, g).await, None => false };
                let p = read_exact(&e.http, j.chain, &j.pm, &[id.saturating_to()]).await?.remove(0);
                let adapter = plan::adapter_for(j.chain, &j.pm).ok_or("no adapter")?;
                let mut steps = e.before(j, adapter, id, &p, staked).await?;
                steps.push(Step::Run(adapter, plan::rebalance(&j.pm, id, deadline())));
                if let Some(g) = j.gauge.as_ref().filter(|_| staked) {
                    steps.push(Step::StakeNewest(plan::stake_adapter(j.chain, &j.pm), plan::gauge(plan::STAKE, g, U256::ZERO), j.pm.clone()));
                }
                let r = match e.view(j.chain, &e.agent.address, &plan::batch(&j.wallet, &steps)).await? {
                    View::Answer(_) => "WOULD MOVE".to_string(),
                    View::Reverted(d, m) => plan::error_name(&d).map(String::from).unwrap_or(format!("? 0x{} {m}", hex::encode(&d))),
                };
                let fees = e.fees_usd(j.chain, &p).await;
                Ok::<_, String>((format!("held {} staked {staked} dead {dead} v{} in range {} beside {} fees ${:.2}: {r}", holder == j.wallet, e.version(j).await?, in_range(&p), beside_price(&p), fees.unwrap_or(-1.0)), r == "WOULD MOVE" || (in_range(&p) && r == "PositionInRange") || plan::wait_reason(&r).is_some()))
            }
            .await;
            let (text, ok) = line.unwrap_or_else(|e| (e, false));
            bad += !ok as i32;
            println!("{} {} #{}: {text}", if ok { "ok " } else { "BAD" }, j.label, j.token_id);
        }
        assert_eq!(bad, 0);
    }

    /// The whole engine on a local copy of Base (anvil, AUTOLP_FORK): signs, sends and follows real
    /// transactions through the real wallets, with a throwaway agent key.
    #[tokio::test]
    #[ignore]
    async fn moves_and_compounds_on_a_fork() {
        let db: &'static PgPool = Box::leak(Box::new(PgPool::connect(&std::env::var("AUTOLP_TEST_DB").unwrap()).await.unwrap()));
        super::super::init(&Some(db.clone())).await;
        assert!(crate::rpcpool::test_fork(8453).is_some(), "set AUTOLP_FORK");
        let rows: Vec<Value> = std::fs::read_to_string(std::env::var("AUTOLP_JOBS").unwrap()).unwrap().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        super::super::load(db, &rows).await.unwrap();
        sqlx::query("UPDATE al_jobs SET next_check_at = 0, compound = (token_id = ANY($1))").bind(std::env::var("AUTOLP_COMPOUND").unwrap_or_default().split(',').map(String::from).collect::<Vec<_>>()).execute(db).await.unwrap();
        // The balances live here: every owner of these jobs gets enough BTB for the run.
        crate::rewards::init(&Some(db.clone())).await;
        crate::inbox::init(&Some(db.clone())).await;
        crate::btbbal::init(&Some(db.clone())).await;
        let owners: std::collections::HashSet<String> = rows.iter().filter_map(|r| r["address"].as_str().map(str::to_lowercase)).collect();
        crate::btbbal::load(db, &json!({ "moved": true, "credits": owners.iter().map(|a| json!({ "address": a, "balance": 1e6 })).collect::<Vec<_>>(), "trials": [], "deposits": [], "payments": [], "charges": [] })).await.unwrap();
        let e = Engine { http: reqwest::Client::new(), db, agent: crate::rewards::signer_from("AUTOLP_FAKE_KEY").unwrap() };
        println!("round: {:?}", e.round(8453).await);
        let before: std::collections::HashMap<String, String> = rows.iter().map(|r| (r["_id"].as_str().unwrap().into(), r["tokenId"].as_str().unwrap().into())).collect();
        for j in sqlx::query_as::<_, Job>("SELECT * FROM al_jobs WHERE chain = 8453 ORDER BY label").fetch_all(db).await.unwrap() {
            let id: U256 = j.token_id.parse().unwrap();
            let holder = e.read(j.chain, &j.pm, "ownerOf(uint256)", &[word(id)]).await.unwrap().map(|b| addr_at(&b, 0)).unwrap_or_default();
            let place = if holder == j.wallet { "wallet" } else if Some(&holder) == j.gauge.as_ref() { "gauge" } else { "LOST" };
            println!("{} #{} -> #{} in {place}: {} {:?}, moves +{}, compounds +{}, restake {:?}, failures {}", j.label, before[&j.id], j.token_id, j.status, j.note, (j.token_id != before[&j.id]) as i32, j.compounds, j.restake, j.failures);
            assert_ne!(place, "LOST");
            assert!(j.restake.is_none() && j.failures == 0);
        }
        for t in sqlx::query_as::<_, (String, String, i64, String)>("SELECT job_id, kind, nonce, state FROM al_txs ORDER BY id").fetch_all(db).await.unwrap() {
            println!("  tx {t:?}");
            assert_eq!(t.3, "confirmed");
        }

        // The server stops right after it took a position out of its gauge to compound: the next check puts it back.
        let j: Job = sqlx::query_as("SELECT * FROM al_jobs WHERE chain = 8453 AND label = 'WETH / cbXRP on Base'").fetch_one(db).await.unwrap();
        let (g, id) = (j.gauge.clone().unwrap(), j.token_id.parse::<U256>().unwrap());
        sqlx::query("UPDATE al_jobs SET restake = gauge WHERE id = $1").bind(&j.id).execute(db).await.unwrap();
        assert!(matches!(e.run(&j, "unstake", plan::stake_adapter(j.chain, &j.pm), plan::gauge(plan::UNSTAKE, &g, id), false).await.unwrap(), Sent::Done(_)));
        assert!(!e.staked_in(&j, &g, &addr_at(&e.read(j.chain, &j.pm, "ownerOf(uint256)", &[word(id)]).await.unwrap().unwrap(), 0), id).await.unwrap());
        sqlx::query("UPDATE al_jobs SET next_check_at = 0, retry_next = true WHERE id = $1").bind(&j.id).execute(db).await.unwrap();
        e.round(8453).await.unwrap();
        let j: Job = sqlx::query_as("SELECT * FROM al_jobs WHERE id = $1").bind(&j.id).fetch_one(db).await.unwrap();
        assert!(e.staked_in(&j, &g, &addr_at(&e.read(j.chain, &j.pm, "ownerOf(uint256)", &[word(id)]).await.unwrap().unwrap(), 0), id).await.unwrap());
        assert!(j.restake.is_none() && j.gauge.as_ref() == Some(&g));
        println!("put back in its gauge after a stop");
    }
}
