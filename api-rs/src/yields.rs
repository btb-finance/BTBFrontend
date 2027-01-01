//! compare_yield: every way to earn on a token, from BTB's own index (src/store.rs, filled by src/indexers.rs) plus
//! the liquidity pools in the warm snapshot, ranked on the same terms.

use crate::pools::{chain_key, headline_apr, num, pool_key, pool_risk, round2};
use crate::tools::{bad, limit, opt_bool, opt_num, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};

const ETH_STAKED: &[&str] = &["steth", "wsteth", "weeth", "eeth", "reth", "cbeth", "wbeth", "rseth", "lseth", "meth", "oseth", "ezeth", "sfrxeth", "frxeth", "sweth", "ethx"];

/// "aave-v4", "Aave_V4" and "Aave V4" are the same protocol.
fn plain_name(p: &str) -> String {
    p.trim().to_lowercase().replace(['-', '_'], " ")
}

fn same_token(symbol: &str, want: &str) -> bool {
    let s = symbol.to_lowercase();
    s == want || want == "all" || (want == "eth" && (s == "weth" || s == "eth")) || (want == "weth" && s == "eth") || (want == "btc" && (s == "wbtc" || s == "cbbtc" || s == "tbtc"))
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

/// Whether a tool here builds the deposit into this market.
pub fn builds(m: &Value) -> bool {
    let (chain, has) = (m["chainId"].as_i64(), |k: &str| m[k].as_str().is_some_and(|a| a.len() == 42));
    if m["protocol"] == "Kamino" {
        return m["canBuild"] == true;
    }
    chain.is_some() && match (m["kind"].as_str(), m["protocol"].as_str()) {
        (Some("lend"), Some("Aave V3")) => m["source"] == "aave",
        (Some("lend"), Some("Aave V4")) => chain.is_some_and(crate::aavev4::builds) && has("market"),
        (Some("lend"), Some("Suilend" | "NAVI")) => chain == Some(crate::sui::CHAIN_ID),
        (Some("vault" | "savings"), _) => has("address"),
        (Some("fixed"), _) => has("market"),
        _ => false,
    }
}

pub async fn compare(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let token = opt_str(a, "token")?.filter(|t| !t.trim().is_empty()).ok_or_else(|| bad("token is required"))?.trim().to_lowercase();
    let chain = opt_str(a, "chain")?.map(|c| chain_key(&c));
    let protocol_filter = opt_str(a, "protocol")?.map(|p| plain_name(&p)).filter(|p| !p.is_empty());
    let sort_by = opt_str(a, "sortBy")?.unwrap_or_else(|| "apy".to_string());
    let min_tvl = opt_num(a, "minTvlUsd")?.unwrap_or(1_000_000.0);
    let stable_only = opt_bool(a, "stableOnly")?.unwrap_or(false);
    let n = limit(a, 50.0, 15)?;
    let skip = opt_num(a, "offset")?.unwrap_or(0.0).max(0.0) as usize;
    let kinds: Option<Vec<String>> = a.get("kinds").and_then(|k| k.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    let want_kind = |k: &str| kinds.as_ref().is_none_or(|ks| ks.iter().any(|x| x == k));
    let by_address = token.starts_with("0x") && (token.len() == 42 || token.contains("::"));

    let mut rows: Vec<(f64, Value)> = Vec::new();
    // Filter matching index markets first so Postgres history_avg only queries the handful of relevant IDs.
    let matched_markets: Vec<crate::store::Market> = {
        let markets = ctx.index.markets.read().await;
        markets
            .values()
            .filter(|m| {
                if !want_kind(&m.kind) || m.tvl_usd < min_tvl {
                    return false;
                }
                if chain.as_ref().is_some_and(|c| &chain_key(&m.chain) != c) {
                    return false;
                }
                if by_address {
                    m.asset_address.as_deref() == Some(token.as_str())
                } else {
                    same_token(&m.asset_symbol, &token)
                        || (token == "eth" && m.kind == "stake" && ETH_STAKED.contains(&m.asset_symbol.to_lowercase().as_str()))
                }
            })
            .cloned()
            .collect()
    };
    let need_hist_ids: Vec<String> = matched_markets
        .iter()
        .filter(|m| m.apy_7d.is_none() && m.apy_30d.is_none())
        .map(|m| m.id.clone())
        .collect();
    let need_solana_lend = want_kind("lend") && (!by_address || crate::sui::coin_type(&token).is_some()) && chain.as_ref().is_none_or(|c| c == "solana" || c == "sui");
    let need_yearn = !by_address && want_kind("vault");
    let need_pendle = !by_address && want_kind("fixed");
    let mut pa = Map::new();
    if need_pendle {
        if token != "all" {
            pa.insert("token".into(), json!(token));
            // Here it is a coin, never the project behind a market: "eth" is not Ethena.
            pa.insert("nameOnly".into(), json!(true));
        }
        if let Some(c) = &chain {
            pa.insert("chain".into(), json!(c));
        }
        pa.insert("minLiquidityUsd".into(), json!(min_tvl.min(500_000.0)));
    }
    let (merkl, own_7d, rates_feed, pendle_res) = futures::join!(
        async {
            if matched_markets.iter().any(|m| m.address.is_some()) {
                Some(crate::merkl::opportunities(ctx.http).await)
            } else {
                None
            }
        },
        async {
            if need_hist_ids.is_empty() {
                std::collections::HashMap::new()
            } else {
                ctx.index.history_avg(&need_hist_ids, 168).await
            }
        },
        async {
            if need_solana_lend || need_yearn {
                ctx.rates.rows_pub(ctx.http).await.ok()
            } else {
                None
            }
        },
        async {
            if need_pendle {
                crate::pendle::pendle_markets(&pa, ctx.http).await.ok()
            } else {
                None
            }
        }
    );
    // Index Merkl opportunities by (chain, address) once for O(1) lookup per market.
    let mut merkl_idx: std::collections::HashMap<(i64, &str), Vec<&crate::merkl::Opp>> = std::collections::HashMap::new();
    if let Some(ref ml) = merkl {
        for o in ml.iter() {
            merkl_idx.entry((o.chain, o.address.as_str())).or_default().push(o);
        }
    }
    for m in &matched_markets {
        let own = own_7d.get(&m.id).copied();
        let stable = steady(m.apy_base, m.apy_1d, m.apy_7d.or(m.apy_30d).or(own));
        if stable_only && stable == Some(false) {
            continue;
        }
        let v4 = (m.protocol == "Aave V4").then(|| crate::aavev4::market_of(&m.id)).flatten();
        let how = match (m.kind.as_str(), m.protocol.as_str()) {
            ("lend", "Aave V3") => "build_lend (and build_withdraw later)".to_string(),
            ("lend", p) if p.contains("Aave V4") => format!("build_lend with protocol \"aave-v4\"{}{} (and build_withdraw later)", v4.as_ref().map_or(String::new(), |m| format!(" and market {}", m.0)), v4.as_ref().and_then(|m| m.1.as_ref()).map_or(String::new(), |h| format!(" and hub {h}"))),
            ("vault", _) if m.address.is_some() => format!("build_vault_deposit with chain {} and vault {}", m.chain_id, m.address.clone().unwrap_or_default()),
            ("stake", _) => format!("build_swap from ETH to {} (staking tokens trade like any token)", m.asset_symbol),
            _ => "get_protocol for the contracts, then build_tx".to_string(),
        };
        let mut reward = m.apy_reward;
        let mut reward_tokens: Vec<String> = Vec::new();
        let mut restricted = false;
        if let Some(addr) = &m.address {
            let low = addr.to_lowercase();
            if let Some(opps) = merkl_idx.get(&(m.chain_id, low.as_str())) {
                for o in opps {
                    if reward == 0.0 {
                        reward = o.apr;
                    }
                    reward_tokens.extend(o.rewards.iter().cloned());
                    restricted |= o.restricted;
                }
            }
        }
        rows.push((m.apy_base, json!({
            "rewardTokens": (!reward_tokens.is_empty()).then_some(&reward_tokens),
            "rewardRestricted": restricted.then_some("The reward is only for some users (a whitelist): check eligibility before counting on it."),
            "totalApyPct": num(round2(m.apy_base + reward)),
            "kind": m.kind, "protocol": m.protocol, "name": m.name, "chain": m.chain, "chainId": m.chain_id,
            "market": v4.as_ref().map(|m| &m.0), "hub": v4.as_ref().and_then(|m| m.1.as_ref()),
            "token": m.asset_symbol, "tokenAddress": m.asset_address, "address": m.address, "curator": m.curator,
            "baseApyPct": num(round2(m.apy_base)), "rewardApyPct": num(round2(reward)),
            "apy1dPct": m.apy_1d.map(|x| num(round2(x))), "apy7dPct": m.apy_7d.map(|x| num(round2(x))), "apy30dPct": m.apy_30d.map(|x| num(round2(x))), "apy7dPctBtbHistory": own.map(|x| num(round2(x))),
            "steady": stable, "tvlUsd": (m.tvl_usd > 0.0).then(|| num(m.tvl_usd.round())), "listed": m.listed, "howToDeposit": how,
            "source": m.source,
        })));
    }
    // Lending on Solana (Kamino, Jupiter Lend) and Sui (Suilend, NAVI): from BTB's own rates feed (ownrates.rs).
    if need_solana_lend && let Some(feed) = &rates_feed {
        for p in feed.iter() {
            let project = p["project"].as_str().unwrap_or("");
            if !matches!(project, "kamino-lend" | "jupiter-lend" | "suilend" | "navi-lending") || p["tvlUsd"].as_f64().unwrap_or(0.0) < min_tvl {
                continue;
            }
            let sui = p["chain"] == "Sui";
            if chain.as_ref().is_some_and(|c| (c == "sui") != sui) || !(if by_address { crate::sui::coin_type(&token).is_some_and(|t| p["underlyingTokens"][0].as_str().is_some_and(|u| u.eq_ignore_ascii_case(&t))) } else { same_token(p["symbol"].as_str().unwrap_or(""), &token) }) {
                continue;
            }
            let base = p["apyBase"].as_f64().unwrap_or(0.0);
            let steady_now = steady(base, None, p["apyMean30d"].as_f64());
            if stable_only && steady_now == Some(false) {
                continue;
            }
            let here = crate::kamino::builds(p["pool"].as_str().unwrap_or(""));
            rows.push((base, json!({
                "kind": "lend", "protocol": crate::rates::project_label(project), "canBuild": here || sui, "chainId": sui.then_some(crate::sui::CHAIN_ID), "tokenAddress": p["underlyingTokens"][0], "name": p["poolMeta"].as_str().unwrap_or(p["symbol"].as_str().unwrap_or("")), "chain": p["chain"],
                "token": p["symbol"], "baseApyPct": num(round2(base)), "rewardApyPct": num(round2(p["apyReward"].as_f64().unwrap_or(0.0))),
                "totalApyPct": num(round2(p["apy"].as_f64().unwrap_or(base))), "apy30dPct": p["apyMean30d"].as_f64().map(|x| num(round2(x))),
                "steady": steady_now, "tvlUsd": num(p["tvlUsd"].as_f64().unwrap_or(0.0).round()),
                "howToDeposit": if sui { format!("build_lend with chain sui and protocol {} (and build_withdraw later)", crate::sui::lend::Project::parse(project).map_or("", |p| p.slug())) } else if here { "build_lend with chain solana.".to_string() } else { format!("On {}'s own app; BTB does not build deposits there yet.", crate::rates::project_label(project)) }, "source": "BTB",
            })));
        }
    }
    // Yearn vaults (from Yearn's own API) and Pendle fixed rates (already fetched in parallel above).
    if need_yearn && let Some(feed) = &rates_feed {
        for p in feed.iter() {
            if !matches!(p["project"].as_str(), Some("yearn-finance" | "liminal")) || p["tvlUsd"].as_f64().unwrap_or(0.0) < min_tvl || !same_token(p["symbol"].as_str().unwrap_or(""), &token) {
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
            let liminal = p["project"] == "liminal";
            rows.push((base, json!({
                "kind": "vault", "protocol": if liminal { "Liminal" } else { "Yearn" }, "name": if liminal { format!("Liminal {}", p["poolMeta"].as_str().unwrap_or("")) } else { format!("Yearn {} vault", p["symbol"].as_str().unwrap_or("")) }, "chain": chain_name,
                "token": p["symbol"], "baseApyPct": num(round2(base)), "rewardApyPct": num(round2(p["apyReward"].as_f64().unwrap_or(0.0))),
                "totalApyPct": num(round2(p["apy"].as_f64().unwrap_or(base))), "apy30dPct": p["apyMean30d"].as_f64().map(|x| num(round2(x))),
                "steady": steady_now, "tvlUsd": num(p["tvlUsd"].as_f64().unwrap_or(0.0).round()),
                "url": if liminal { "https://liminal.money" } else { "https://yearn.fi/vaults" }, "howToDeposit": if liminal { "On Liminal's own app. It earns from Hyperliquid funding and lending: the rate moves a lot and can turn negative." } else { "On Yearn's own app; BTB does not build Yearn deposits yet." }, "source": "BTB",
            })));
        }
    }
    if let Some(pm) = pendle_res {
        for m in pm["markets"].as_array().cloned().unwrap_or_default() {
            let fixed = m["fixedApyPct"].as_f64().unwrap_or(0.0);
            let slug = crate::pools::chain_key(m["chain"].as_str().unwrap_or(""));
            rows.push((fixed, json!({
                "kind": "fixed", "protocol": "Pendle", "name": format!("{} fixed until {}", m["name"].as_str().unwrap_or(""), m["maturity"].as_str().unwrap_or("")), "chain": m["chain"],
                "token": if token == "all" { m["name"].clone() } else { json!(token.to_uppercase()) }, "baseApyPct": num(round2(fixed)), "rewardApyPct": 0, "totalApyPct": num(round2(fixed)),
                "steady": true, "tvlUsd": m["liquidityUsd"], "maturity": m["maturity"], "chainId": m["chainId"], "market": m["market"], "pt": m["pt"], "tokenAddress": m["underlying"],
                "url": format!("https://app.pendle.finance/trade/markets/{}/swap?chain={}", m["market"].as_str().unwrap_or(""), slug),
                "howToDeposit": m["how"], "source": "Pendle",
            })));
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
    if let Some(ref pf) = protocol_filter {
        rows.retain(|(_, v)| {
            v["protocol"].as_str().is_some_and(|p| plain_name(p).contains(pf))
                || v["name"].as_str().is_some_and(|nm| nm.to_lowercase().contains(pf))
        });
    }
    for (_, v) in rows.iter_mut().filter(|(_, v)| !matches!(v["kind"].as_str(), Some("lp" | "stake" | "rwa"))) {
        v["depositOnBtb"] = json!(builds(v));
    }
    if opt_bool(a, "onBtb")? == Some(true) {
        rows.retain(|(_, v)| v["depositOnBtb"] == true);
    }
    if let Some(low) = opt_num(a, "minApyPct")? {
        rows.retain(|(_, v)| v["totalApyPct"].as_f64().or_else(|| v["baseApyPct"].as_f64()).unwrap_or(0.0) >= low);
    }
    let sort_key = |base: f64, v: &Value| -> f64 {
        match sort_by.as_str() {
            "totalApy" | "total" => v["totalApyPct"].as_f64().unwrap_or(base),
            "tvl" => v["tvlUsd"].as_f64().unwrap_or(0.0),
            _ => base,
        }
    };
    rows.sort_by(|x, y| sort_key(y.0, &y.1).partial_cmp(&sort_key(x.0, &x.1)).unwrap_or(std::cmp::Ordering::Equal));
    let total = rows.len();
    let markets: Vec<Value> = rows.into_iter().skip(skip).take(n).map(|(_, v)| v).collect();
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

#[cfg(test)]
mod tests {
    use super::plain_name;

    #[test]
    fn a_protocol_can_be_named_with_dashes() {
        for asked in [" aave-v4 ", "aave_v4", "Aave V4", "aave"] {
            assert!(plain_name("Aave V4").contains(&plain_name(asked)), "{asked}");
        }
        assert!(!plain_name("Aave V3").contains(&plain_name("aave-v4")));
    }
}
