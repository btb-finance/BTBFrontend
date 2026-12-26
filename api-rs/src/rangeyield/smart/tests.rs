use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const AT: i64 = 1_798_000_000_000;

fn track() -> Track {
    let a = |s: &str| s.parse().unwrap();
    Track {
        id: 1,
        npm: a("0x03a520b32c04bf3beef7beb72e919cf822ed34f1"),
        pool: a("0xd0b53d9277642d899df5c87a3966a349a798f224"),
        tl: -200_400,
        tu: -199_000,
        l: U256::from(123_456_789_012_345_678u64),
        t0: AT - 5 * DAY,
        f0: U256::from(1000),
        f1: U256::from(2000),
        s0: Some(4_294_967_000),
        sp0: root(-199_700.0),
        tick0: -199_700,
        owner: Some(a("0x00000000000000000000000000000000000000aa")),
    }
}
fn root(t: f64) -> f64 {
    1.0001f64.powf(t / 2.0)
}
fn now_at(t: f64) -> Now {
    Now { tick: t.floor() as i64, sqrt_p: root(t), spacing: 10, lp_share: None }
}

/// The same inputs through measurePosition of src/lib/smartLps.ts (node, 2026-12-26).
#[test]
fn measures_like_the_old_job() {
    let q = U256::from(1) << 128;
    let n = U256::from::<u64>;
    let inside = |f0: U256, f1: U256, s: Option<u64>| Inside { f0, f1, ok: true, s };
    type Want = (f64, f64, f64, Option<f64>, Option<f64>, bool);
    let cases: Vec<(Track, Now, Inside, Option<f64>, Want)> = vec![
        (track(), now_at(-199_600.5), inside(n(1000) + q / n(5000), n(2000) + q / n(3) / n(1_000_000_000_000), Some(300_000)), Some(1e-6), (0.00174694553374903, -0.03595427877725203, -2.6246623507393982, Some(69.51296296296296), Some(393377.76212749886), true)),
        (track(), now_at(-201_000.0), inside(n(1000) + q / n(5000), n(2000), Some(100_000)), Some(1e-6), (0.0009151580484136434, -4.825219952179418, -352.2410565090975, Some(23.216666666666665), Some(349954.0000238163), false)),
        (Track { s0: None, ..track() }, now_at(-198_000.0), inside(n(1000) + q / n(900), n(2000), None), None, (0.005898130496519626, -6.849195646175342, -499.99128217079993, None, None, false)),
        (Track { f0: U256::MAX - n(4), ..track() }, now_at(-199_700.0), inside(q / n(7000), n(2000), Some(4_294_967_100)), Some(1e-6), (0.0006990568697488972, 0.00000957612150161684, 0.0006990568696180294, Some(0.02314814814814815), Some(391561.64239806094), true)),
    ];
    let same = |a: f64, b: f64| (a - b).abs() <= 1e-9 * b.abs().max(1e-3);
    for (i, (t, now, ins, usd, (apr, net, net_apr, share, value, live))) in cases.into_iter().enumerate() {
        let r = measure_one(&t, &now, &ins, AT, usd).unwrap();
        assert!(same(r.fee_apr, apr) && same(r.net_pct, net) && same(r.net_apr, net_apr), "{i}: {r:?}");
        assert!(r.in_range_pct.zip(share).map_or(r.in_range_pct.is_none() && share.is_none(), |(a, b)| same(a, b)), "{i}: {r:?}");
        assert!(r.value_usd.zip(value).map_or(r.value_usd.is_none() && value.is_none(), |(a, b)| same(a, b)), "{i}: {r:?}");
        assert!(same(r.low_pct, -6.760291692750709) && same(r.high_pct, 7.25044277323752) && (r.d_lo, r.d_hi, r.days, r.now_in_range) == (-700.0, 700.0, 5.0, live), "{i}: {r:?}");
        assert_eq!((r.id.as_str(), r.owner.as_deref()), ("1", Some("0x00000000000000000000000000000000000000aa")));
    }
    // A counter that went backwards, a window that is too short, an edge that was cleared.
    let none = |t: Track, f0: u64, ok: bool| measure_one(&t, &now_at(-199_700.0), &Inside { f0: n(f0), f1: n(2000), ok, s: Some(1) }, AT, Some(1e-6)).is_none();
    assert!(none(Track { f0: n(5000), ..track() }, 10, true));
    assert!(none(Track { t0: AT - DAY * 24 / 10, ..track() }, 5000, true));
    assert!(none(track(), 5000, false));
    assert!(worth(&track(), 1e-6) > TRACK_MIN_USD);
    assert!(worth(&Track { l: n(1_000_000_000_000), ..track() }, 1e-6) < TRACK_MIN_USD);
}

/// The order and the count of rankPool in src/lib/smartLps.ts for the same six.
#[test]
fn ranks_like_the_old_job() {
    let lp = |net_pct: f64, in_range_pct: Option<f64>, value_usd: Option<f64>, net_apr: f64| SmartLp { id: net_apr.to_string(), owner: None, low_pct: -1.0, high_pct: 1.0, d_lo: 0.0, d_hi: 0.0, days: 3.04, in_range_pct, fee_apr: 1.0, net_pct, net_apr, value_usd, now_in_range: true };
    let all = vec![lp(1.0, Some(80.0), Some(600.0), 5.0), lp(-1.0, Some(99.0), Some(600.0), 50.0), lp(1.0, Some(69.9), Some(600.0), 60.0), lp(1.0, Some(70.0), Some(499.9), 70.0), lp(1.0, None, None, 80.0), lp(2.0, Some(70.0), Some(500.0), 7.0)];
    let r = rank(all, 9);
    assert_eq!((r.tracked, r.measured, r.smart), (9.0, 6.0, 3.0));
    assert_eq!(r.top.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["80", "7", "5"]);
    assert_eq!(r.top[0].days, 3.0);
    assert_eq!(rank((0..40).map(|i| lp(1.0, None, None, f64::from(i))).collect(), 40).top.len(), SHOWN_PER_POOL);
}

#[test]
fn a_mint_gets_the_number_after_it() {
    let word = |x: u64| B256::from(U256::from(x));
    let owner: Address = "0x03a520b32c04bf3beef7beb72e919cf822ed34f1".parse().unwrap();
    let log = |address: Address, ix: u64, id: u64| Log { address, topics: vec![B256::ZERO, word(id)], data: [U256::from(if id == 5 { 7 } else { 8 }), U256::ZERO], block: 1, ix, tx: B256::ZERO };
    let minus = B256::from(I256::try_from(-120i64).unwrap().to_be_bytes::<32>());
    let m = mint_of(&Log { address: track().pool, topics: vec![MINT.parse().unwrap(), owner.into_word(), minus, word(60)], data: [U256::from(9), U256::from(8)], block: 1, ix: 5, tx: B256::ZERO }).unwrap();
    assert_eq!((m.tl, m.tu, m.owner, m.amount), (-120, 60, owner, U256::from(8)));
    assert_eq!(number_of(&m, &[log(owner, 4, 1), log(track().pool, 6, 2), log(owner, 9, 4), log(owner, 6, 5), log(owner, 7, 3)]), Some(3));
    assert_eq!(number_of(&m, &[log(owner, 4, 1)]), None);
}

#[test]
fn a_read_that_failed_does_not_close_a_position() {
    let w = |x: i64| w_i(x).to_vec();
    let pos = |tl: i64, tu: i64, l: i64, n: usize| { let mut v: Vec<Vec<u8>> = vec![w(0); n]; v[5] = w(tl); v[6] = w(tu); v[7] = w(l); Some(v.concat()) };
    let o = Some(w(7));
    assert_eq!(read_of(None, None, false), Read::Missed);
    assert_eq!(read_of(None, None, true), Read::Closed { burned: true });
    assert_eq!(read_of(None, o.as_ref(), true), Read::Unknown);
    assert_eq!(read_of(pos(-10, 10, 0, 12).as_ref(), o.as_ref(), true), Read::Closed { burned: false });
    assert!(matches!(read_of(pos(-10, 10, 5, 12).as_ref(), o.as_ref(), true), Read::Open { tl: -10, tu: 10, .. }));
    assert_eq!(read_of(pos(-10, 10, 5, 10).as_ref(), o.as_ref(), true), Read::Unknown);
}

#[test]
fn state_and_plans() {
    let s = State { cursor: Some(7), step: 3, tracked: vec![track(), Track { s0: None, owner: None, ..track() }] };
    let b = unpack(&pack(&s).unwrap()).unwrap();
    assert_eq!((b.cursor, b.step, b.tracked), (s.cursor, s.step, s.tracked));
    assert!(unpack(&[1, 2, 3]).is_err());
    assert_eq!(next_run(10, 500, true, 0), 10 + DAY);
    assert_eq!(next_run(10, 500, false, 0), 60_500);
    assert_eq!(next_run(10, 0, true, 1), 3_600_000);
    assert_eq!(next_run(10, 0, false, 40), DAY);
    // The old list stays until the first scan is whole and has something.
    assert!(!replaces(false, false, 0, 50) && !replaces(false, true, 0, 0) && replaces(false, true, 0, 1) && replaces(true, false, 1, 0) && replaces(false, false, 5, 9));
    assert!(unbatch(&[0; 40], 1).is_none());
}

// ---- log sources against small local nodes ----

/// A node over blocks 0 to 9,999 with a mint every 100 blocks (none from 3,000 to 5,000) and a trade every 10. Before
/// `knows` it answers none, without an error, and so it does to every `lies`th question for mints. Ranges over `span`
/// are refused.
async fn node(knows: u64, span: u64, lies: usize) -> String {
    use axum::{routing::post, Json, Router};
    let asked = Arc::new(AtomicUsize::new(0));
    let answer = move |Json(q): Json<Value>| {
        let asked = Arc::clone(&asked);
        async move {
            let p = &q["params"][0];
            let n = |k: &str| u64::from_str_radix(p[k].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
            let (from, to) = (n("fromBlock"), n("toBlock"));
            if to - from + 1 > span {
                return Json(json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32602, "message": format!("block range exceeds maximum {span}") } }));
            }
            let trades = p["topics"].as_array().is_some_and(|t| t.is_empty());
            if !trades && lies > 0 && (asked.fetch_add(1, Relaxed) + 1).is_multiple_of(lies) {
                return Json(json!({ "jsonrpc": "2.0", "id": 1, "result": [] }));
            }
            let is = |b: &u64| if trades { b % 10 == 0 } else { b % 100 == 0 && !(3_000..5_000).contains(b) };
            let l: Vec<Value> = (from.max(knows)..=to.min(9_999)).filter(is).map(|b| json!({ "address": track().pool, "topics": [MINT], "data": "0x", "blockNumber": format!("0x{b:x}"), "logIndex": "0x0", "transactionHash": B256::from(U256::from(b)) })).collect();
            Json(json!({ "jsonrpc": "2.0", "id": 1, "result": l }))
        }
    };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, Router::new().route("/", post(answer))).await });
    url
}

async fn all(s: &Sources, a: &[String], t: &Value, from: u64, to: u64) -> Result<Vec<Log>, String> {
    let mut out = Vec::new();
    s.logs(a, t, from, to, &mut |l| { out.extend(l); Ok(()) }).await?;
    Ok(out)
}

#[tokio::test]
async fn an_empty_answer_is_not_believed_by_itself() {
    let http = reqwest::Client::new();
    let (whole, other, forgot, half) = (node(0, 700, 0).await, node(0, 50_000, 0).await, node(1 << 40, 50_000, 0).await, node(600, 50_000, 0).await);
    let busy = vec![track().pool.to_string()];
    let mints = json!([MINT]);
    // Those that forgot would have looked fine by themselves.
    let s = Sources::prove(&http, &[&forgot, &half, &whole, &other], &busy, 1).await.unwrap();
    assert_eq!(s.names().len(), 2);
    let l = all(&s, &busy, &mints, 1, 9_999).await.unwrap();
    assert_eq!(l.len(), 99 - 20, "every mint once, over the quiet stretch too: {:?}", l.iter().map(|x| x.block).collect::<Vec<_>>());
    assert!(l.windows(2).all(|w| w[0].block < w[1].block));
    assert!(Sources::prove(&http, &[&forgot], &busy, 1).await.is_err(), "a node that knows nothing proves nothing");
    // Only one node: its logs count, its "none" does not.
    let s = Sources::prove(&http, &["http://127.0.0.1:1", &half], &busy, 700).await.unwrap();
    assert_eq!(all(&s, &busy, &mints, 9_000, 9_999).await.unwrap().len(), 10);
    assert!(all(&s, &busy, &mints, 20, 40).await.is_err() && all(&s, &busy, &mints, 3_101, 3_199).await.is_err());
    // One that forgets now and then, first in line as it takes the widest ranges.
    for lies in [1, 2, 3] {
        let (liar, narrow) = (node(0, 5_000, lies).await, node(0, 1_000, 0).await);
        let s = Sources::prove(&http, &[&liar, &narrow], &busy, 1).await.unwrap();
        for _ in 0..4 {
            assert_eq!(all(&s, &busy, &mints, 1, 9_999).await.unwrap().len(), 79, "lies {lies}");
        }
    }
}

#[tokio::test]
async fn blockscout_pages_are_joined_and_an_error_is_not_none() {
    use axum::{extract::Query, routing::get, Json, Router};
    let answer = |Query(q): Query<HashMap<String, String>>| async move {
        let n = |k: &str| q.get(k).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        if q.get("action").is_some_and(|a| a == "eth_block_number") {
            return Json(json!({ "jsonrpc": "2.0", "result": "0x64", "id": 0 }));
        }
        if q["address"] == "0xbad" {
            return Json(json!({ "message": "Out of credits", "result": null, "status": "0" }));
        }
        // Three logs in every block.
        let l: Vec<Value> = (n("fromBlock")..=n("toBlock").min(999)).flat_map(|b| (0..3).map(move |i| json!({ "address": track().pool, "topics": [MINT, null, null, null], "data": "0x", "blockNumber": format!("0x{b:x}"), "logIndex": if i == 0 { "0x".to_string() } else { format!("0x{i:x}") }, "transactionHash": B256::from(U256::from(b)) }))).take(1000).collect();
        Json(json!({ "message": "OK", "result": l, "status": "1" }))
    };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, Router::new().route("/api", get(answer))).await });
    let b = logs::Blockscout::at(&url);
    assert_eq!(b.head().await, Some(100));
    let l = b.logs("0xa", Some(MINT), 0, 5_000).await.unwrap();
    assert_eq!(l.len(), 3_000);
    assert_eq!(l.iter().map(|x| (x.block, x.ix)).collect::<HashSet<_>>().len(), 3_000);
    assert!(b.logs("0xbad", Some(MINT), 0, 5_000).await.is_err());
}

/// Real Postgres: SMART_TEST_DB=postgres://... cargo test smart_lps_storage -- --ignored
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn smart_lps_storage() {
    let db = Some(PgPool::connect(&std::env::var("SMART_TEST_DB").unwrap()).await.unwrap());
    init(&db).await;
    let k = Kept { results: HashMap::from([("0xp".into(), PoolSmart { tracked: 3.0, ..Default::default() })]), at: 5, own: true, next_at: 9, fails: 1, seen: json!({ "a": 1 }) };
    save(-1, &k, Some(&State { cursor: Some(7), step: 3, tracked: vec![track()] })).await.unwrap();
    // Without a state the kept one stays.
    save(-1, &Kept { at: 6, ..k.clone() }, None).await.unwrap();
    let st = load_state(-1).await.unwrap();
    assert_eq!((st.cursor, st.tracked), (Some(7), vec![track()]));
    let back = read_kept(db.as_ref().unwrap()).await.unwrap();
    assert_eq!((back[&-1].at, back[&-1].results.clone(), back[&-1].next_at), (6, k.results, 9));
    assert!(load_state(-2).await.unwrap().cursor.is_none());
    sqlx::query("DELETE FROM smart_lps WHERE chain_id < 0").execute(db.as_ref().unwrap()).await.unwrap();
}

/// A real scan: SMART_CHAIN=8453 SMART_POOLS=0x..,0x.. SMART_SECS=60 cargo test smart_lps_live -- --ignored --nocapture
/// Goes on from SMART_FILE when it exists. SMART_BACK=3 starts that many days back.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn smart_lps_live() {
    let _ = tracing_subscriber::fmt().with_env_filter("btb_api::rangeyield::smart=trace").try_init();
    let var = |k: &str| std::env::var(k).ok();
    let chain: i64 = var("SMART_CHAIN").unwrap().parse().unwrap();
    let pools: Vec<String> = var("SMART_POOLS").unwrap().split(',').map(str::to_lowercase).collect();
    let secs = var("SMART_SECS").map_or(60, |s| s.parse().unwrap());
    let http = reqwest::Client::builder().user_agent("btb-api/0.1").build().unwrap();
    crate::rpcpool::rank(&http).await;
    let mut st = var("SMART_FILE").and_then(|f| std::fs::read(f).ok()).map(|b| unpack(&b).unwrap()).unwrap_or_default();
    if let (None, Some(d)) = (st.cursor, var("SMART_BACK")) {
        st.cursor = Some(block_days_back(&http, chain, d.parse().unwrap()).await.unwrap().2);
    }
    println!("start: cursor {:?}, tracked {}", st.cursor, st.tracked.len());
    let before = crate::memreport::live_mb();
    let peak = Arc::new(AtomicUsize::new(0));
    let (p, stop) = (Arc::clone(&peak), Arc::new(AtomicUsize::new(0)));
    let s2 = Arc::clone(&stop);
    let watch = std::thread::spawn(move || while s2.load(Relaxed) == 0 {
        p.fetch_max(crate::memreport::live_mb() as usize, Relaxed);
        std::thread::sleep(Duration::from_millis(5));
    });
    let t = Instant::now();
    let r = run(&http, chain, &pools, &mut st, Duration::from_secs(secs), true).await;
    stop.store(1, Relaxed);
    watch.join().unwrap();
    println!("chain {chain}: {:?}, cursor {:?}, steps {}, found {}, tracked {}, measured {}, behind {}, caught up {}, history {}, from {:?}, error {:?}", t.elapsed(), st.cursor, r.steps, r.found, st.tracked.len(), r.measured, r.behind, r.caught_up, r.history, r.from, r.why);
    println!("live heap before {before} MB, peak {} MB", peak.load(Relaxed));
    let b = pack(&st).unwrap();
    println!("state {} bytes packed", b.len());
    if let Some(f) = var("SMART_FILE") {
        std::fs::write(&f, b).unwrap();
        std::fs::write(format!("{f}.results.json"), serde_json::to_string(&r.results).unwrap()).unwrap();
    }
    for (p, x) in r.results.iter().flatten() {
        println!("{p} tracked {} measured {} smart {} best {:?}", x.tracked, x.measured, x.smart, x.top.first().map(|t| (&t.id, t.days, t.net_pct, t.fee_apr, t.in_range_pct, t.value_usd)));
    }
}

/// Positions of the old job's list, measured here over the same window (both ends read from old blocks):
/// SMART_CHAIN=1 SMART_NPM=0x.. SMART_OLD=file with [[pool, id, days, measured at ms], ..] cargo test smart_lps_old_list -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn smart_lps_old_list() {
    let var = |k: &str| std::env::var(k).unwrap();
    let chain: i64 = var("SMART_CHAIN").parse().unwrap();
    let list: Vec<(String, String, f64, i64)> = serde_json::from_str(&std::fs::read_to_string(var("SMART_OLD")).unwrap()).unwrap();
    let http = reqwest::Client::builder().user_agent("btb-api/0.1").build().unwrap();
    crate::rpcpool::rank(&http).await;
    let (head, now) = header(&http, chain, None).await.unwrap();
    let (n, then) = header(&http, chain, Some(head - 200_000)).await.unwrap();
    let at = |ms: i64| { let (http, http2) = (http.clone(), http.clone()); async move {
        let mut b = head - ((now as i64 - ms / 1000) as f64 * (head - n) as f64 / (now - then) as f64) as u64;
        for _ in 0..4 {
            let (_, t) = header(&http, chain, Some(b)).await.unwrap();
            b = (b as i64 + ((ms / 1000 - t as i64) as f64 * (head - n) as f64 / (now - then) as f64) as i64) as u64;
        }
        (b, header(&http2, chain, Some(b)).await.unwrap().1)
    } };
    for (pool, id, days, end) in list {
        let ((b0, t0), (b1, t1)) = (at(end - (days * DAY as f64) as i64).await, at(end).await);
        let key = (var("SMART_NPM").parse::<Address>().unwrap(), id.parse::<u64>().unwrap());
        let pool_a: Address = pool.parse().unwrap();
        let (Some(p0), Some(p1)) = (past_nodes(&http, chain, b0, t0, &pool).await, past_nodes(&http, chain, b1, t1, &pool).await) else { println!("{id}: no history"); continue };
        let r = PAST.scope(Arc::clone(&p0), read_positions(&http, chain, &[key], Some(b0))).await.remove(0);
        let Read::Open { tl, tu, l, owner } = r else { println!("{id}: {r:?} at the start"); continue };
        let f = Found { npm: key.0, id: key.1, pool: pool_a, tl, tu };
        let Some(Some(Some(t))) = PAST.scope(p0, snapshot(&http, chain, &[(f, l, owner)], Some(b0), t0 as i64 * 1000)).await.pop() else { println!("{id}: no snapshot"); continue };
        let Some(Some(Some((n, i)))) = PAST.scope(p1, counters(&http, chain, &[(pool_a, tl, tu)], Some(b1))).await.pop() else { println!("{id}: no counters"); continue };
        let usd = dollars(&http, chain, &[pool_a]).await.get(&pool_a).copied();
        println!("{}", json!({ "id": id, "pool": pool, "r": measure_one(&t, &n, &i, t1 as i64 * 1000, usd) }));
    }
}

#[test]
fn a_step_ends_where_its_receipts_do() {
    let m = |block: u64, tx: u64| Mint { block, tx: B256::from(U256::from(tx)), ..mint_of(&Log { address: track().pool, topics: vec![B256::ZERO; 4], data: [U256::from(1); 2], block, ix: tx, tx: B256::ZERO }).unwrap() };
    let blocks = |r: &(Vec<Mint>, u64)| (r.0.iter().map(|m| m.block).collect::<Vec<_>>(), r.1);
    let l = || vec![m(30, 4), m(10, 1), m(20, 2), m(20, 2), m(20, 3)];
    assert_eq!(blocks(&that_fit(l(), 99, 4)), (vec![10, 20, 20, 20, 30], 99), "all fit");
    assert_eq!(blocks(&that_fit(l(), 99, 3)), (vec![10, 20, 20, 20], 29));
    assert_eq!(blocks(&that_fit(l(), 99, 2)), (vec![10], 19), "never half a block");
    assert_eq!(blocks(&that_fit(vec![m(5, 1), m(5, 2), m(6, 3)], 99, 1)), (vec![5, 5], 5), "a crowded block is read whole");
    assert_eq!(blocks(&that_fit(vec![], 99, 1)), (vec![], 99));
}
