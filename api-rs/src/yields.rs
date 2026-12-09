//! compare_yield: every way to earn on a token, from BTB's own index (src/store.rs, filled by src/indexers.rs) plus
//! the liquidity pools in the warm snapshot, ranked on the same terms.

use crate::pools::{chain_key, headline_apr, num, pool_key, pool_risk, round2};
use crate::tools::{bad, limit, opt_bool, opt_num, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};

const ETH_STAKED: &[&str] = &["steth", "wsteth", "weeth", "eeth", "reth", "cbeth", "wbeth", "rseth", "lseth", "meth", "oseth", "ezeth", "sfrxeth", "frxeth", "sweth", "ethx"];

fn same_token(symbol: &str, want: &str) -> bool {
    let s = symbol.to_lowercase();
    s == want || (want == "eth" && (s == "weth" || s == "eth")) || (want == "weth" && s == "eth") || (want == "btc" && (s == "wbtc" || s == "cbbtc" || s == "tbtc"))
}

/// Whether a rate has been steady: 1 day against 7 days, or now against the 30-day average.
fn steady(now: f64, short: Option<f64>, long: Option<f64>) -> Option<bool> {
    let (a, b) = match (short, long) {
        (Some(s), Some(l)) => (s, l),
        (None, Some(l)) => (now, l),
        _ => return None,
    };
    Some((a - b).abs() <= f64::max(1.0, 0.3 * b.abs()))
}

pub async fn compare(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let token = opt_str(a, "token")?.filter(|t| !t.trim().is_empty()).ok_or_else(|| bad("token is required"))?.trim().to_lowercase();
    let chain = opt_str(a, "chain")?.map(|c| chain_key(&c));
    let min_tvl = opt_num(a, "minTvlUsd")?.unwrap_or(1_000_000.0);
    let stable_only = opt_bool(a, "stableOnly")?.unwrap_or(false);
    let n = limit(a, 50.0, 15)?;
    let kinds: Option<Vec<String>> = a.get("kinds").and_then(|k| k.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    let want_kind = |k: &str| kinds.as_ref().is_none_or(|ks| ks.iter().any(|x| x == k));
    let by_address = token.starts_with("0x") && token.len() == 42;

    let mut rows: Vec<(f64, Value)> = Vec::new();
    let merkl = crate::merkl::opportunities(ctx.http).await;
    // Markets with no rate history from their source (Aave) use BTB's own hourly history: last 7 days.
    let own_7d = {
        let markets = ctx.index.markets.read().await;
        let ids: Vec<String> = markets.values().filter(|m| m.apy_7d.is_none() && m.apy_30d.is_none()).map(|m| m.id.clone()).collect();
        drop(markets);
        ctx.index.history_avg(&ids, 168).await
    };
    {
        let markets = ctx.index.markets.read().await;
        for m in markets.values() {
            if !want_kind(&m.kind) || m.tvl_usd < min_tvl {
                continue;
            }
            if chain.as_ref().is_some_and(|c| &chain_key(&m.chain) != c) {
                continue;
            }
            let hit = if by_address {
                m.asset_address.as_deref() == Some(token.as_str())
            } else {
                same_token(&m.asset_symbol, &token)
                    // ETH: staking tokens count too (staking ETH is a way to earn on it).
                    || (token == "eth" && m.kind == "stake" && ETH_STAKED.contains(&m.asset_symbol.to_lowercase().as_str()))
            };
            if !hit {
                continue;
            }
            let own = own_7d.get(&m.id).copied();
            let stable = steady(m.apy_base, m.apy_1d, m.apy_7d.or(m.apy_30d).or(own));
            // Unknown history is not a jump: only rates seen jumping are left out.
            if stable_only && stable == Some(false) {
                continue;
            }
            let how = match (m.kind.as_str(), m.protocol.as_str()) {
                ("lend", "Aave V3") => "build_lend (and build_withdraw later)".to_string(),
                ("lend", p) if p.contains("Aave V4") => "build_lend with protocol \"aave-v4\"".to_string(),
                ("vault", _) if m.address.is_some() => format!("build_vault_deposit with chain {} and vault {}", m.chain_id, m.address.clone().unwrap_or_default()),
                ("stake", _) => format!("build_swap from ETH to {} (staking tokens trade like any token)", m.asset_symbol),
                _ => "get_protocol for the contracts, then build_tx".to_string(),
            };
            // Sponsored rewards (Merkl) on this vault or market, when the source did not count them.
            let mut reward = m.apy_reward;
            let mut reward_tokens: Vec<String> = Vec::new();
            let mut restricted = false;
            if let Some(addr) = &m.address {
                for o in merkl.iter().filter(|o| o.chain == m.chain_id && &o.address == &addr.to_lowercase()) {
                    if reward == 0.0 {
                        reward = o.apr;
                    }
                    reward_tokens.extend(o.rewards.iter().cloned());
                    restricted |= o.restricted;
                }
            }
            rows.push((m.apy_base, json!({
                "rewardTokens": (!reward_tokens.is_empty()).then_some(&reward_tokens),
                "rewardRestricted": restricted.then_some("The reward is only for some users (a whitelist): check eligibility before counting on it."),
                "totalApyPct": num(round2(m.apy_base + reward)),
                "kind": m.kind, "protocol": m.protocol, "name": m.name, "chain": m.chain, "chainId": m.chain_id,
                "token": m.asset_symbol, "tokenAddress": m.asset_address, "address": m.address, "curator": m.curator,
                "baseApyPct": num(round2(m.apy_base)), "rewardApyPct": num(round2(reward)),
                "apy1dPct": m.apy_1d.map(|x| num(round2(x))), "apy7dPct": m.apy_7d.map(|x| num(round2(x))), "apy30dPct": m.apy_30d.map(|x| num(round2(x))), "apy7dPctBtbHistory": own.map(|x| num(round2(x))),
                "steady": stable, "tvlUsd": num(m.tvl_usd.round()), "listed": m.listed, "howToDeposit": how,
                "source": m.source,
            })));
        }
    }
    // Solana lending (Kamino, Jupiter Lend): not in BTB's own index yet, so from DefiLlama's feed.
    if want_kind("lend") && !by_address && chain.as_ref().is_none_or(|c| c == "solana") {
        if let Ok(feed) = ctx.rates.rows_pub(ctx.http).await {
            for p in feed.iter() {
                let project = p["project"].as_str().unwrap_or("");
                if !matches!(project, "kamino-lend" | "jupiter-lend") || p["tvlUsd"].as_f64().unwrap_or(0.0) < min_tvl {
                    continue;
                }
                if !same_token(p["symbol"].as_str().unwrap_or(""), &token) {
                    continue;
                }
                let base = p["apyBase"].as_f64().unwrap_or(0.0);
                let steady_now = steady(base, None, p["apyMean30d"].as_f64());
                if stable_only && steady_now == Some(false) {
                    continue;
                }
                rows.push((base, json!({
                    "kind": "lend", "protocol": crate::rates::project_label(project), "name": p["poolMeta"].as_str().unwrap_or(p["symbol"].as_str().unwrap_or("")), "chain": "Solana",
                    "token": p["symbol"], "baseApyPct": num(round2(base)), "rewardApyPct": num(round2(p["apyReward"].as_f64().unwrap_or(0.0))),
                    "totalApyPct": num(round2(p["apy"].as_f64().unwrap_or(base))), "apy30dPct": p["apyMean30d"].as_f64().map(|x| num(round2(x))),
                    "steady": steady_now, "tvlUsd": num(p["tvlUsd"].as_f64().unwrap_or(0.0).round()),
                    "howToDeposit": format!("On {}'s own app; BTB does not build Solana lending deposits yet.", crate::rates::project_label(project)), "source": "DefiLlama",
                })));
            }
        }
    }
    // Yearn vaults (from DefiLlama's feed; they have no contract in BTB's index) and Pendle fixed rates (from Pendle's own API).
    if !by_address && (want_kind("vault") || want_kind("fixed")) {
        if want_kind("vault") {
            if let Ok(feed) = ctx.rates.rows_pub(ctx.http).await {
                for p in feed.iter() {
                    if p["project"].as_str() != Some("yearn-finance") || p["tvlUsd"].as_f64().unwrap_or(0.0) < min_tvl || !same_token(p["symbol"].as_str().unwrap_or(""), &token) {
                        continue;
                    }
                    let chain_name = p["chain"].as_str().unwrap_or("").replace("OP Mainnet", "Optimism");
                    if chain.as_ref().is_some_and(|c| *c != chain_key(&chain_name)) {
                        continue;
                    }
                    let base = p["apyBase"].as_f64().or_else(|| p["apy"].as_f64()).unwrap_or(0.0);
                    let steady_now = steady(base, None, p["apyMean30d"].as_f64());
                    if stable_only && steady_now == Some(false) {
                        continue;
                    }
                    rows.push((base, json!({
                        "kind": "vault", "protocol": "Yearn", "name": format!("Yearn {} vault", p["symbol"].as_str().unwrap_or("")), "chain": chain_name,
                        "token": p["symbol"], "baseApyPct": num(round2(base)), "rewardApyPct": num(round2(p["apyReward"].as_f64().unwrap_or(0.0))),
                        "totalApyPct": num(round2(p["apy"].as_f64().unwrap_or(base))), "apy30dPct": p["apyMean30d"].as_f64().map(|x| num(round2(x))),
                        "steady": steady_now, "tvlUsd": num(p["tvlUsd"].as_f64().unwrap_or(0.0).round()),
                        "url": "https://yearn.fi/vaults", "howToDeposit": "On Yearn's own app; BTB does not build Yearn deposits yet.", "source": "DefiLlama",
                    })));
                }
            }
        }
        if want_kind("fixed") {
            let mut pa = Map::new();
            pa.insert("token".into(), json!(token));
            if let Some(c) = &chain {
                pa.insert("chain".into(), json!(c));
            }
            pa.insert("minLiquidityUsd".into(), json!(min_tvl.min(500_000.0)));
            if let Ok(pm) = crate::pendle::pendle_markets(&pa, ctx.http).await {
                for m in pm["markets"].as_array().cloned().unwrap_or_default() {
                    let fixed = m["fixedApyPct"].as_f64().unwrap_or(0.0);
                    let slug = crate::pools::chain_key(m["chain"].as_str().unwrap_or(""));
                    rows.push((fixed, json!({
                        "kind": "fixed", "protocol": "Pendle", "name": format!("{} fixed until {}", m["name"].as_str().unwrap_or(""), m["maturity"].as_str().unwrap_or("")), "chain": m["chain"],
                        "token": token.to_uppercase(), "baseApyPct": num(round2(fixed)), "rewardApyPct": 0, "totalApyPct": num(round2(fixed)),
                        "steady": true, "tvlUsd": m["liquidityUsd"], "maturity": m["maturity"],
                        "url": format!("https://app.pendle.finance/trade/markets/{}/swap?chain={}", m["market"].as_str().unwrap_or(""), slug),
                        "howToDeposit": "On Pendle's own app; the rate is fixed if held to maturity.", "source": "Pendle",
                    })));
                }
            }
        }
    }
    // Liquidity pools holding the token, from the warm snapshot.
    if want_kind("lp") && !by_address {
        for p in &ctx.snap.pools {
            if p.tvl() < min_tvl || chain.as_ref().is_some_and(|c| &chain_key(&p.chain) != c) {
                continue;
            }
            if !p.pair.split('-').any(|s| same_token(s, &token)) {
                continue;
            }
            // A pool with a volatile partner is a bet on that token, not yield on this one: only stable pairs,
            // unless LPs were asked for by name.
            let lp_asked = kinds.as_ref().is_some_and(|ks| ks.iter().any(|k| k == "lp"));
            if !p.stable() && !lp_asked {
                continue;
            }
            let ry = p.range_yield.as_ref();
            let stable = ry.and_then(|r| r.days).map(|d| d >= 14.0);
            if stable_only && stable != Some(true) {
                continue;
            }
            let risk = pool_risk(p);
            let protocol = format!("{} {}", p.dex.clone().unwrap_or_else(|| p.project.clone()), p.version.clone().unwrap_or_default()).trim().to_string();
            // Ranked by the fee APR over the full range, the figure comparable with lending; the ±5% range APR
            // is shown apart.
            let base = p.apy_base.unwrap_or_else(|| headline_apr(p));
            rows.push((base, json!({
                "kind": "lp", "protocol": protocol, "name": p.pair, "chain": p.chain,
                "pool": pool_key(p), "baseApyPct": num(round2(base)), "rangeAprPct": p.apr_range.filter(|r| r.is_finite()).map(|r| num(round2(r))), "rewardApyPct": num(round2(p.apy_reward.unwrap_or(0.0))),
                "vsHoldPct": ry.and_then(|r| r.net_pct).map(|x| num(round2(x))), "measuredDays": ry.and_then(|r| r.days).map(num),
                "steady": stable, "tvlUsd": num(p.tvl().round()), "risk": risk.grade.to_string(),
                "howToDeposit": if crate::lite::token_chain_id(&p.chain).is_some() { format!("build_zap_liquidity with pool {} (from one token) or build_add_liquidity", pool_key(p)) } else { format!("On the DEX's own app: BTB builds deposits on EVM chains only, not on {}.", p.chain) },
                "note": "baseApyPct: fees for a position over the full range. rangeAprPct: what a ±5% range earned while in range (higher, but it leaves the range and can lose to holding: see vsHoldPct).",
            })));
        }
    }
    // Treasury and fund tokens (USDY, OUSG, USYC...): the yield their price shows.
    if want_kind("rwa") && !by_address {
        for r in crate::rwa::yield_rows(&token) {
            rows.push((r["baseApyPct"].as_f64().unwrap_or(0.0), r));
        }
    }
    rows.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
    let total = rows.len();
    let markets: Vec<Value> = rows.into_iter().take(n).map(|(_, v)| v).collect();
    let indexed = ctx.index.markets.read().await.len();
    Ok(json!({
        "token": token, "matches": total, "markets": markets,
        "notes": [
            "Ranked by base APY: paid in the token itself. rewardApyPct is paid in other tokens and can stop.",
            "steady: the rate held over the last days (false means it jumped; check apy1dPct, apy7dPct, apy30dPct).",
            "LPs: only stable pairs unless kinds includes \"lp\" (a volatile partner adds price risk, often losing to holding).",
            "Lending and vaults carry smart-contract risk; LPs add price risk. Not financial advice.",
        ],
        "index": { "markets": indexed },
    }))
}
