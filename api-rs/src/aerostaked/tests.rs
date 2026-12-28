use super::*;

const NPM: &str = "0x4857db576ee0e45f10525ec59527bfd10beec60b";

fn pool(v2: bool) -> Kept {
    Kept { gauge: "0x02".into(), v2, stable: false, spacing: 10, tokens: ["a".into(), "usd".into()], decimals: [18, 18], symbols: ["A".into(), "USD".into()], v: Default::default(), last: None, exact: vec![] }
}

fn hours(k: Kept, n: usize) -> Seen {
    let c = Chain { blocks: (0..n as u64).collect(), times: (0..n as i64).map(|i| i * HOUR).collect(), pools: HashMap::from([("0x01".to_string(), k)]), listed: 0 };
    let usd = dollars(&Net { chain: 1, usd: &["usd"], nodes: &[], most: 1 }, &c);
    Seen { c, usd, aero: vec![0.5; n] }
}

#[test]
fn programs_build() {
    let p = vec![("0x4a7af46bc8abc00048c6c7920a1488daf568366c".to_string(), "0x46a9dca72d78366571be583aa69c1dc16e6889fb".to_string()); TOGETHER];
    for v2 in [false, true] {
        let c = look_code(&p, v2);
        assert!(c.len() < 49_152 && c.len() > 64 * TOGETHER);
        assert!(LOOK * TOGETHER < 24_576);
    }
    let c: Vec<_> = (0..250).map(|i| (p[0].0.clone(), "ticks(int24)", vec![signed(-i)], 1)).collect();
    assert!(calls_code(&c).len() < 49_152);
}

#[test]
fn negative_ticks_go_and_come_back() {
    assert_eq!(signed(-1), U256::MAX);
    assert_eq!(tick24(signed(-201_600)), -201_600);
    assert_eq!(tick24(signed(77)), 77);
}

#[test]
fn an_hour_partly_in_range_counts_partly() {
    assert_eq!(part(0.0, 10.0, 5.0, 20.0), 0.5);
    assert_eq!(part(10.0, 0.0, -5.0, 2.0), 0.2);
    assert_eq!(part(0.0, 100.0, 40.0, 50.0), 0.1);
    assert_eq!((part(3.0, 3.0, 0.0, 5.0), part(5.0, 5.0, 0.0, 5.0), part(0.0, 1.0, 5.0, 6.0)), (1.0, 0.0, 0.0));
}

#[test]
fn counters_become_growth_and_survive_a_gap() {
    let one = U256::from(1) << 128;
    let look = |i: u64| Look { at: 0, a: 1.0, b: 1e20, staked: 1e20, c: [U256::MAX.wrapping_add(one * U256::from(i)), U256::ZERO, U256::ZERO, U256::from(i) * U256::from(10u64.pow(18))] };
    let mut k = pool(false);
    k.add(Some(&look(1)));
    k.add(None);
    k.add(Some(&look(3)));
    assert_eq!((k.v[G][0], k.v[G][2], k.v[E][2]), (0.0, 2.0, 2.0));
    assert!(!k.valid(1) && k.v.iter().all(|v| v.len() == 3));
}

/// A price that never moves: the APR is what the gauge pays the stakers over what they hold, and own money thins it.
#[test]
fn a_quiet_pool_pays_what_the_gauge_pays() {
    let mut k = pool(false);
    // 1e18 of liquidity per token's worth; 100 AERO an hour to 1e24 of staked liquidity.
    let (staked, per_hour) = (1e24, 100.0);
    for i in 0..49 {
        let g = if i == 0 { 0.0 } else { per_hour * 1e18 / staked };
        [1.0, staked, g, staked, 0.0, 0.0, per_hour].iter().zip(k.v.iter_mut()).for_each(|(x, v)| v.push(*x as f32));
    }
    let s = hours(k, 49);
    let k = &s.c.pools["0x01"];
    let v = figure(&s, k, (0, 48), 100.0, 1000.0).unwrap();
    // The full range holds 2 tokens of a dollar per 1e18 of liquidity.
    let want = per_hour * 0.5 * 8760.0 / (2.0 * staked / 1e18) * 100.0;
    let got = v["aprPct"].as_f64().unwrap();
    assert!((got / want - 1.0).abs() < 1e-3, "{got} {want}");
    assert_eq!((v["inRangePct"].as_f64(), v["exact"].as_bool()), (Some(100.0), Some(true)));
    // A narrow range holds less for the same share, so it earns more. As much money as all others together: half.
    let narrow = figure(&s, k, (0, 48), 5.0, 1000.0).unwrap();
    assert!(narrow["aprPct"].as_f64().unwrap() > 30.0 * got);
    let big = figure(&s, k, (0, 48), 100.0, 2.0 * staked / 1e18).unwrap();
    assert!((big["forAmount"]["aprPct"].as_f64().unwrap() / got - 0.5).abs() < 1e-3);
    let n = lately(&s, k).unwrap();
    assert!((now_apr(&s, k, &n, 100.0, 1.0, 0.5).unwrap() / want - 1.0).abs() < 1e-3);
}

#[test]
fn an_unpriced_hour_gives_no_figure() {
    let mut k = pool(true);
    (0..30).for_each(|_| [1.0, 1.0, 1e15, 1e18, 0.0, 0.0, 1.0].iter().zip(k.v.iter_mut()).for_each(|(x, v)| v.push(*x as f32)));
    let mut s = hours(k, 30);
    assert!(figure(&s, &s.c.pools["0x01"], (0, 29), 100.0, 1.0).is_some());
    s.aero[7] = f32::NAN;
    assert!(figure(&s, &s.c.pools["0x01"], (0, 29), 100.0, 1.0).is_none());
}

/// Nearly all growth in one hour with hardly any stake, the price close to an edge: no figure, and it says why. The
/// full range got it for certain, but only its first dollar: what $1,000 got is all that is said.
#[test]
fn a_spike_near_an_edge_is_not_guessed() {
    let mut k = pool(false);
    for i in 0..49 {
        let g = if i == 0 { 0.0 } else if i == 20 { 1e4 } else { 1.0 };
        [1.0, 1e18, g, 1e18, 0.0, 0.0, 1.0].iter().zip(k.v.iter_mut()).for_each(|(x, v)| v.push(*x as f32));
    }
    let s = hours(k, 49);
    let k = &s.c.pools["0x01"];
    let near = figure(&s, k, (0, 48), 5.0, 1000.0).unwrap();
    assert!(near["aprPct"].is_null() && near["forAmount"].is_null() && near["measured"] == false && near["why"].is_string());
    let full = figure(&s, k, (0, 48), 100.0, 1000.0).unwrap();
    assert!(full["aprPct"].is_null() && full["better"].is_null() && full["measured"] == false && full["forAmount"]["earnedUsd"].as_f64().unwrap() > 0.0);
    // The amount asked for changes nothing about that.
    let big = figure(&s, k, (0, 48), 100.0, 50_000.0).unwrap();
    assert!(big["aprPct"].is_null() && big["forAmount"]["earnedUsd"].as_f64() > full["forAmount"]["earnedUsd"].as_f64());
}

#[test]
fn a_pool_with_many_hours_missing_has_no_window() {
    let mut k = pool(true);
    (0..100).for_each(|i| k.v.iter_mut().for_each(|v| v.push(if i % 4 == 1 { f32::NAN } else { 1.0 })));
    let s = hours(k, 100);
    assert!(window(&s, &s.c.pools["0x01"], 30.0).is_none());
}

#[test]
fn kept_hours_come_back_the_same() {
    let mut k = pool(false);
    k.v[A] = vec![1.5, f32::NAN, 3e-30];
    k.last = Some([U256::MAX, U256::ZERO, U256::from(7), U256::from(1)]);
    let b: Kept = serde_json::from_str(&serde_json::to_string(&k).unwrap()).unwrap();
    assert!(b.v[A][0] == 1.5 && b.v[A][1].is_nan() && b.v[A][2] == 3e-30);
    assert_eq!(b.last, k.last);
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().user_agent("check/1.0").build().unwrap()
}

/// One address argument and one number, as the gauge wants them.
fn earned_args(owner: U256, id: U256) -> Vec<U256> {
    vec![owner, U256::from(64), U256::from(1), id]
}

async fn storage(http: &reqwest::Client, at: &str, slot: &str, block: u64) -> Option<U256> {
    let v = crate::rpcpool::post(http, 8453, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getStorageAt", "params": [at, slot, format!("0x{block:x}")] }), Duration::from_secs(8)).await.ok()?;
    U256::from_str_radix(v["result"].as_str()?.trim_start_matches("0x"), 16).ok()
}

/// Real staked positions that did not change: what the ticks say against what the gauge's own earned() grew by.
#[tokio::test]
#[ignore = "asks public nodes"]
async fn same_as_earned_live() {
    let http = http();
    let net = net(8453).unwrap();
    let now = chrono::Utc::now().timestamp();
    let (mut compared, mut worst) = (0, 0f64);
    // Where the gauge keeps the owner of a staked position: found once.
    let mut slots = 5..20u64;
    for days in [28.0, 7.0, 1.0] {
        let t0 = now - (days * 86_400.0) as i64;
        let (nodes, points) = ready(&http, net, t0).await.unwrap();
        let blocks = [block_at(&points, t0), points[points.len() - 1].0 - 20];
        let times = clock(&http, &nodes, &blocks).await;
        let (a, b) = ((blocks[0], times[0].unwrap()), (blocks[1], times[1].unwrap()));
        for (pool, gauge) in [
            ("0x4a7af46bc8abc00048c6c7920a1488daf568366c", "0x46a9dca72d78366571be583aa69c1dc16e6889fb"),
            ("0x42609aa1e58c5dd7e5a012dc74118fff975f0eac", "0x74a30b3357121a822adb91a539f4b11b5fb7cb3f"),
            ("0xec3c3755b9ded4a2960ef50c9b48c1694ce274c2", "0xabb3fb6659e05847631896cb87a6d1b8bc0c6d8c"),
            ("0x599c4225fe90214795a0be228d20d7680f8ced15", "0x5da48318c20e1fe4c0998ba138670f9b64e2f8b1"),
        ] {
            let g = U256::from_be_slice(&unhex(gauge));
            let ids: Vec<U256> = past_calls(&http, &nodes, &(0..60u64).map(|i| (NPM.to_string(), "tokenOfOwnerByIndex(address,uint256)", vec![g, U256::from(i * 3)], 1)).collect::<Vec<_>>(), b.0).await.into_iter().flatten().map(|w| w[0]).collect();
            let ask: Vec<_> = ids.iter().flat_map(|id| [(NPM.to_string(), "positions(uint256)", vec![*id], 12), (gauge.to_string(), "rewardGrowthInside(uint256)", vec![*id], 1), (gauge.to_string(), "depositBlock(uint256)", vec![*id], 1)]).collect();
            let (then, last) = (past_calls(&http, &nodes, &ask, a.0).await, past_calls(&http, &nodes, &ask, b.0).await);
            let mut found = 0;
            for (i, id) in ids.iter().enumerate() {
                let (Some(p), Some(q)) = (&then[3 * i], &last[3 * i]) else { continue };
                // Same liquidity, same deposit, nothing claimed in between.
                if found == 4 || p[7] != q[7] || q[7].is_zero() || then[3 * i + 1] != last[3 * i + 1] || then[3 * i + 2] != last[3 * i + 2] || last[3 * i + 2].as_ref().is_none_or(|d| d[0].is_zero()) {
                    continue;
                }
                let mut owner = U256::ZERO;
                for slot in slots.clone() {
                    let key = alloy_primitives::keccak256([id.to_be_bytes::<32>(), U256::from(slot).to_be_bytes::<32>()].concat());
                    let v = storage(&http, gauge, &format!("0x{}", hex(&key[..])), b.0).await.unwrap_or_default();
                    if v.bit_len() > 90 && v.bit_len() <= 160 {
                        let e = past_calls(&http, &nodes, &[(gauge.to_string(), "earned(address,uint256[])", earned_args(v, *id), 1)], b.0).await;
                        if e[0].is_some() {
                            owner = v;
                            slots = slot..slot + 1;
                            break;
                        }
                    }
                }
                let ask = [(gauge.to_string(), "earned(address,uint256[])", earned_args(owner, *id), 1)];
                let (Some(e0), Some(e1)) = (past_calls(&http, &nodes, &ask, a.0).await.remove(0), past_calls(&http, &nodes, &ask, b.0).await.remove(0)) else { continue };
                let real = f64::from(e1[0] - e0[0]);
                let int = |w: U256| if w.bit(255) { -(f64::from(U256::ZERO.wrapping_sub(w)) as i64) } else { w.to::<i64>() };
                let (lo, hi) = (int(q[5]), int(q[6]));
                let Some(x) = growth(&http, &nodes, &[(pool, gauge, lo, hi)], a, b).await.remove(0) else { continue };
                let ours = x.aero * f64::from(q[7]);
                if real == 0.0 {
                    assert!(ours < 1e12, "{id}: {ours}");
                    continue;
                }
                found += 1;
                compared += 1;
                worst = worst.max((ours / real - 1.0).abs());
                println!("{days} days, {} position {id}, ticks {lo}..{hi}: earned() {:.6} AERO, ours {:.6}, in range {:.1}%", &pool[..8], real / 1e18, ours / 1e18, x.inside / (b.1 - a.1) as f64 * 100.0);
            }
        }
    }
    println!("{compared} compared, worst {:.7}% off", worst * 100.0);
    assert!(compared >= 8 && worst < 1e-6);
}

/// V2 gauges: the growth per LP token against earned() of stakers found from the gauge's deposits.
#[tokio::test]
#[ignore = "asks public nodes"]
async fn v2_same_as_earned_live() {
    let http = http();
    let now = chrono::Utc::now().timestamp();
    let (nodes, points) = ready(&http, net(8453).unwrap(), now - 3 * 86_400).await.unwrap();
    let (gauge, pool) = ("0xd424ba8ca9d4e278753de76651a0095451e65cd1", "0xf634058dc94e6bf8e828e27621320c423bc8b18e");
    let blocks = [block_at(&points, now - 2 * 86_400), points[points.len() - 1].0 - 20];
    let topic = format!("0x{}", hex(&alloy_primitives::keccak256(b"Deposit(address,address,uint256)")[..]));
    let mut owners: Vec<U256> = vec![];
    for i in 0..60u64 {
        let to = blocks[0] - i * 9000;
        let q = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getLogs", "params": [{ "address": gauge, "topics": [topic], "fromBlock": format!("0x{:x}", to - 8999), "toBlock": format!("0x{to:x}") }] });
        let v = crate::rpcpool::post(&http, 8453, &q, Duration::from_secs(8)).await.unwrap_or_default();
        owners.extend(v["result"].as_array().into_iter().flatten().filter_map(|l| U256::from_str_radix(l["topics"][2].as_str()?.trim_start_matches("0x"), 16).ok()));
        owners.sort();
        owners.dedup();
        if owners.len() >= 25 {
            break;
        }
    }
    let l = looks(&http, &nodes, &[(pool.into(), gauge.into())], true, &blocks).await;
    let (a, b) = (l[0][0].clone().unwrap(), l[1][0].clone().unwrap());
    let grew = f64::from(b.c[0] - a.c[0]) / 1e18;
    println!("{} stakers; gauge got {:.1} AERO, per LP token times staked {:.1}", owners.len(), f64::from(b.c[3] - a.c[3]) / 1e18, grew * (a.staked + b.staked) / 2.0 / 1e18);
    let ask: Vec<_> = owners.iter().flat_map(|o| ["earned(address)", "balanceOf(address)", "userRewardPerTokenPaid(address)", "depositBlock(address)"].map(|s| (gauge.to_string(), s, vec![*o], 1))).collect();
    let (x, y) = (past_calls(&http, &nodes, &ask, blocks[0]).await, past_calls(&http, &nodes, &ask, blocks[1]).await);
    let mut compared = 0;
    for i in 0..owners.len() {
        let (p, q) = (&x[4 * i..4 * i + 4], &y[4 * i..4 * i + 4]);
        if p[1..] != q[1..] || p.iter().chain(q).any(Option::is_none) || q[1].as_ref().unwrap()[0].is_zero() {
            continue;
        }
        let v = |r: &[Option<Vec<U256>>], j: usize| f64::from(r[j].as_ref().unwrap()[0]);
        let (real, ours) = (v(q, 0) - v(p, 0), grew * v(q, 1));
        println!("staker {i}: earned() {:.6} AERO, ours {:.6}", real / 1e18, ours / 1e18);
        assert!((ours - real).abs() <= real * 1e-6 + 10.0);
        compared += 1;
    }
    assert!(compared > 0);
}

/// The whole job on some Base pools, then the answers people get. STAKED_CHAIN and STAKED_POOLS choose others.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "asks public nodes"]
async fn measures_live() {
    let http = http();
    let most: usize = std::env::var("STAKED_POOLS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let mut chains = vec![8453];
    chains.extend(std::env::var("STAKED_CHAINS").unwrap_or_default().split(',').filter_map(|c| c.parse::<i64>().ok()));
    for chain in chains {
        let t = Instant::now();
        println!("{chain}: {:?} in {:.1} s", refresh(&http, net(chain).unwrap(), most).await, t.elapsed().as_secs_f64());
        let Some(s) = seen(chain) else { continue };
        println!("  {} hours, {} tokens priced, {} bytes kept", s.c.times.len(), s.usd.len(), serde_json::to_vec(&s.c).unwrap().len());
        let (mut read, mut asked, mut tried, mut sure, mut far) = (0, 0, 0, 0, vec![]);
        for (p, k) in &s.c.pools {
            asked += s.c.times.len();
            read += (0..s.c.times.len()).filter(|i| k.valid(*i)).count();
            for e in &k.exact {
                tried += 1;
                let Some(w) = Some((s.c.blocks.iter().position(|b| *b == e.b0).unwrap(), s.c.blocks.iter().position(|b| *b == e.b1).unwrap())) else { continue };
                if let Some((e, r)) = believed(k, &s, w, e.width) {
                    sure += 1;
                    if e.aero > 0.0 {
                        far.push((r.aero * 1e18 / e.aero - 1.0).abs() * 100.0);
                    }
                } else {
                    println!("  not believed: {p} {} {}: {} against {}", k.symbols.join("-"), e.width, e.inside, walk(&s, k, w, e.lo as f64, e.hi as f64, 0.0).inside);
                }
            }
        }
        far.sort_by(f64::total_cmp);
        let of = |x: f64| far.get((far.len() as f64 * x) as usize).copied().unwrap_or(0.0);
        println!("  {read} of {asked} hours read; {sure} of {tried} exact ranges believed; hourly figures off by {:.1}% in the middle, {:.1}% at nine of ten, {:.1}% at most", of(0.5), of(0.9), far.last().unwrap_or(&0.0));
        let mut l: Vec<(&String, &Kept)> = s.c.pools.iter().collect();
        l.sort_by(|a, b| b.1.v[E].iter().filter(|x| x.is_finite()).sum::<f32>().total_cmp(&a.1.v[E].iter().filter(|x| x.is_finite()).sum::<f32>()));
        for (p, k) in l.iter().take(12) {
            let w = window(&s, k, DAYS).unwrap();
            println!("  for $1,000: {:?}", widths(k, w).into_iter().map(|x| figure(&s, k, w, x, 1000.0).map(|v| (v["aprPct"].as_f64(), v["forAmount"]["aprPct"].as_f64()))).collect::<Vec<_>>());
            let Some(v) = short(&s, k) else { println!("  {p} {} no figures", k.symbols.join("-")); continue };
            println!("  {p} {} {} got {} AERO", k.symbols.join("-"), kind(k), v["gaugeGotAero"]);
            for r in v["ranges"].as_array().unwrap() {
                println!("    {} [{} {}] apr {} net {} in {} fee {} now {} days {} exact {}", r["range"], r["lowPct"], r["highPct"], r["aprPct"], r["netPct"], r["inRangePct"], r["unstakedFeeAprPct"], r["nowAprPct"], r["days"], r["exact"]);
            }
        }
    }
    // Added once more, only what is new.
    let t = Instant::now();
    println!("again: {:?} in {:.1} s", refresh(&http, net(8453).unwrap(), most).await, t.elapsed().as_secs_f64());
    let args = |v: Value| v.as_object().unwrap().clone();
    for q in [json!({ "pool": "base:0x4a7af46bc8abc00048c6c7920a1488daf568366c" }), json!({ "pool": "0x4a7af46bc8abc00048c6c7920a1488daf568366c", "rangePct": 7, "days": 14, "amountUsd": 100_000 }), json!({ "pool": "0xb2cc224c1c9fee385f8ad6a55b4d94e92359dc59" }), json!({ "limit": 2, "sortBy": "aero" })] {
        let t = Instant::now();
        let r = staked_yield(&args(q.clone()), &http, &[]).await;
        println!("{q} in {} ms\n{}", t.elapsed().as_millis(), r.map_or_else(|e| e.0, |v| serde_json::to_string_pretty(&v).unwrap()));
    }
    let mut rows = vec![json!({ "key": "base:0x4a7af46bc8abc00048c6c7920a1488daf568366c" }), json!({ "chain": "Base", "id": "0x42609aA1E58C5dD7E5a012dC74118fFf975F0Eac" }), json!({ "key": "solana:abc" })];
    with_staked(&mut rows);
    assert!(rows[0]["stakedMeasured"]["ranges"].is_array() && rows[1]["stakedMeasured"]["ranges"].is_array() && rows[2].get("stakedMeasured").is_none());
}

/// Nothing is counted twice: over some minutes, what all staked liquidity earned between every two ticks around the
/// price adds up to what the gauge got.
#[tokio::test]
#[ignore = "asks public nodes"]
async fn all_ranges_together_get_what_the_gauge_got_live() {
    let http = http();
    let (nodes, points) = ready(&http, net(8453).unwrap(), chrono::Utc::now().timestamp() - 3 * 86_400).await.unwrap();
    let int = |w: U256| if w.bit(255) { -f64::from(U256::ZERO.wrapping_sub(w)) } else { f64::from(w) };
    let mut good = 0;
    for (pool, gauge, spacing) in [
        ("0x4a7af46bc8abc00048c6c7920a1488daf568366c", "0x46a9dca72d78366571be583aa69c1dc16e6889fb", 50i64),
        ("0x42609aa1e58c5dd7e5a012dc74118fff975f0eac", "0x74a30b3357121a822adb91a539f4b11b5fb7cb3f", 50),
        ("0x599c4225fe90214795a0be228d20d7680f8ced15", "0x5da48318c20e1fe4c0998ba138670f9b64e2f8b1", 10),
    ] {
        for back in 0..14u64 {
            let b = points[points.len() - 1].0 - 100 - back * 40_000;
            let (b0, b1) = (b - 60, b);
            let l = looks(&http, &nodes, &[(pool.into(), gauge.into())], false, &[b0, b1]).await;
            let (Some(x), Some(y)) = (&l[0][0], &l[1][0]) else { continue };
            let tick = around(x.a, 0.0).0;
            let here = (tick / spacing as f64).floor() as i64;
            let list: Vec<i64> = (here - 60..=here + 60).map(|t| t * spacing).collect();
            let ask: Vec<_> = list.iter().map(|t| (pool.to_string(), "ticks(int24)", vec![signed(*t)], 10)).collect();
            let (then, now) = (past_calls(&http, &nodes, &ask, b0).await, past_calls(&http, &nodes, &ask, b1).await);
            // Only minutes in which nobody staked or left around the price.
            if then.iter().zip(&now).any(|(a, b)| a.as_ref().map(|a| (a[2], a[9])) != b.as_ref().map(|b| (b[2], b[9]))) {
                continue;
            }
            let used: Vec<usize> = (0..list.len()).filter(|i| then[*i].as_ref().unwrap()[9] == U256::from(1)).collect();
            let ticks = |l: &Look| around(l.a, 0.0).0.floor() as i64;
            let inside = |l: &Look, r: &[Option<Vec<U256>>], i: usize, j: usize| within(l.c[0], r[i].as_ref().unwrap()[5], r[j].as_ref().unwrap()[5], ticks(l), list[i], list[j]);
            // Staked liquidity between two neighbours: from the one in use now, over the ticks in between.
            let net = |from: i64, to: i64| used.iter().filter(|i| list[**i] > from && list[**i] <= to).map(|i| int(then[*i].as_ref().unwrap()[2])).sum::<f64>();
            let moved = if ticks(y) >= ticks(x) { x.staked + net(ticks(x), ticks(y)) } else { x.staked - net(ticks(y), ticks(x)) };
            if (moved / y.staked - 1.0).abs() > 1e-9 {
                continue;
            }
            let mut sum = 0.0;
            for w in used.windows(2) {
                let staked = if list[w[0]] >= ticks(x) { x.staked + net(ticks(x), list[w[0]]) } else { x.staked - net(list[w[0]], ticks(x)) };
                let grew = inside(y, &now, w[0], w[1]).wrapping_sub(inside(x, &then, w[0], w[1]));
                if grew < U256::MAX >> 1 {
                    sum += f64::from(grew) / 2f64.powi(128) * staked;
                }
            }
            let got = f64::from(y.c[3] - x.c[3]);
            println!("{} blocks {b0}..{b1}, {} ticks: gauge got {:.6} AERO, all ranges together {:.6}", &pool[..8], used.len(), got / 1e18, sum / 1e18);
            if got > 0.0 {
                assert!(sum <= got * 1.000_01, "more given than got");
                good += u32::from(sum > got * 0.999);
            }
        }
    }
    assert!(good >= 3);
}

/// How far hourly figures are from exact ones, against how unsure they say they are, on chains kept by measures_live.
#[test]
#[ignore = "needs what measures_live kept in BTB_DATA_DIR"]
fn hourly_against_exact_kept() {
    for net in NETS {
        let Some(c) = crate::persist::load::<Chain>(&format!("aerostaked-{}", net.chain)) else { continue };
        publish(net, c);
        let s = seen(net.chain).unwrap();
        for k in s.c.pools.values() {
            for e in &k.exact {
                let at = |b: u64| s.c.blocks.iter().position(|x| *x == b).unwrap();
                if let Some((e, r)) = believed(k, &s, (at(e.b0), at(e.b1)), e.width) {
                    println!("CAL {} {} {}: off {:.2}% unsure {:.2}%", net.chain, k.symbols.join("-"), e.width, (r.aero * 1e18 / e.aero - 1.0) * 100.0, r.unsure / r.aero * 100.0);
                    println!("SEC {:.0} seconds fewer than by the hour, {:.0} in all, off {:.2} {} {}", r.inside - e.inside, s.c.times[at(e.b1)] - s.c.times[at(e.b0)], (r.aero * 1e18 / e.aero - 1.0) * 100.0, k.symbols.join("-"), e.width);
                }
            }
        }
    }
}

#[test]
fn stake_or_not() {
    let b = |a: f64, f: f64, e: bool| better(&json!(a), &json!(f), e);
    assert_eq!((b(40.0, 20.0, true), b(20.0, 40.0, true), b(27.98, 28.7, false)), (json!("stake"), json!("dont_stake"), json!("same")));
    // 10% apart: enough for exact figures, not for hourly ones.
    assert_eq!((b(30.0, 27.0, true), b(30.0, 27.0, false), b(0.0, 0.0, true)), (json!("stake"), json!("same"), json!("same")));
    assert_eq!(better(&Value::Null, &json!(3.0), true), Value::Null);
    let r = [json!({ "range": "±5%", "better": null }), json!({ "range": "±10%", "better": "stake", "aprPct": 9.0 })];
    assert_eq!((&answer_of(&r)["range"], &answer_of(&r)["stakedAprPct"], answer_of(&r[..1])), (&json!("±10%"), &json!(9.0), Value::Null));
}

#[test]
fn an_almost_empty_gauge_gets_no_rate() {
    assert!(thin(5e10, 33.0) && thin(100.0, 79.0) && !thin(100.0, 99.0) && !thin(0.0, 0.0));
}

#[test]
fn eight_openings_are_averaged_and_a_day_is_calmer_than_a_moment() {
    let mut k = pool(false);
    for i in 0..721 {
        // The price walks about 9% up and down over some days; the pay is the same every hour, except the last one.
        let price: f64 = 1.0 + 0.09 * (i as f64 / 40.0).sin();
        let g = if i == 0 { 0.0 } else { 1e-6 };
        let staked = if i == 720 { 1e20 } else { 1e24 };
        [price.sqrt(), staked, g, staked, 0.0, 0.0, 1.0].iter().zip(k.v.iter_mut()).for_each(|(x, v)| v.push(*x as f32));
    }
    let s = hours(k, 721);
    let k = &s.c.pools["0x01"];
    let v = typical(&s, k, (0, 720), 5.0, 1000.0).unwrap();
    let one: Vec<f64> = (0..8).filter_map(|j| figure(&s, k, (j * 6, 720), 5.0, 1000.0).unwrap()["aprPct"].as_f64()).collect();
    let mean = one.iter().sum::<f64>() / one.len() as f64;
    assert!((v["aprPct"].as_f64().unwrap() - mean).abs() < 0.02 && v["openings"] == one.len(), "{v} {one:?}");
    assert!(v["aprLowPct"].as_f64().unwrap() < v["aprHighPct"].as_f64().unwrap());
    // One hour with hardly anybody left does not decide the day.
    let (day, now) = (day_apr(&s, k, 5.0, 1000.0).unwrap(), now_apr(&s, k, &lately(&s, k).unwrap(), 5.0, 1000.0, 0.5).unwrap());
    assert!(day > 0.0 && now > 2.0 * day, "{day} {now}");
}

/// The last week beside the month: the same steady gauge gives the same rate, a rise in the last week shows only there.
#[test]
fn the_last_week_is_counted_alone() {
    let run = |n: usize, rise: usize| {
        let mut k = pool(false);
        let (staked, per_hour) = (1e24, 100.0);
        for i in 0..n {
            let paid = if i + rise > n { 3.0 * per_hour } else { per_hour };
            let g = if i == 0 { 0.0 } else { paid * 1e18 / staked };
            // The price goes up and down by 4%, so the standard ranges are 5, 10 and 30%.
            let root = 1.0 + 0.02 * (i % 48) as f64 / 48.0;
            [root, staked, g, staked, 0.0, 0.0, paid].iter().zip(k.v.iter_mut()).for_each(|(x, v)| v.push(*x as f32));
        }
        hours(k, n)
    };
    let apr = |s: &Seen| week(s, &s.c.pools["0x01"], 5.0).map(|v| v["aprPct"].as_f64().unwrap());
    let (steady, risen) = (run(721, 0), run(721, 168));
    assert!((apr(&risen).unwrap() / apr(&steady).unwrap() - 3.0).abs() < 0.05);
    let v = short(&steady, &steady.c.pools["0x01"]).unwrap();
    let r = v["ranges"].as_array().unwrap();
    assert!(r.iter().any(|x| x["last7d"]["days"] == 7) && r.iter().all(|x| x["last7d"].is_null() || x["range"] == "±5%"), "{v}");
    // Five days read are not a week.
    assert!(apr(&run(121, 0)).is_none());
}
