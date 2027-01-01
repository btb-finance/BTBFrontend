//! Reads and dry runs on the real Sui, by hand: `c test sui_live -- --ignored --nocapture`.
use serde_json::json;
use super::*;

fn http() -> reqwest::Client {
    reqwest::Client::builder().user_agent("btb-api/0.1").build().unwrap()
}

#[tokio::test]
#[ignore]
async fn sui_live_nodes() {
    let http = http();
    for n in NODES {
        for (m, w) in [
            ("LedgerService/GetServiceInfo", W::default()),
            ("LedgerService/BatchGetObjects", W::default().msg(1, W::default().str(1, "0x6")).msg(1, W::default().str(1, "0x3d4ef1859c3ee9fc72858f588b56a09da5466e64f8cc4e90a7b3b909fba8a7ae")).mask(2, &OBJECT)),
            ("StateService/ListBalances", W::default().str(1, "0xb1ffbc2e1915f44b8f271a703becc1bf8aa79bc22431a58900a102892b783c25").u64(2, 5)),
            ("StateService/ListOwnedObjects", W::default().str(1, "0xb1ffbc2e1915f44b8f271a703becc1bf8aa79bc22431a58900a102892b783c25").u64(2, 2).mask(4, &OBJECT).str(5, "0x2::coin::Coin")),
        ] {
            let t = Instant::now();
            match ask(&http, n, m, &w.0).await {
                Ok(b) => {
                    let f = frames(&b).unwrap_or_default();
                    println!("{n} {m} {} bytes {:?}: {}", b.len(), t.elapsed(), String::from_utf8_lossy(f.first().copied().unwrap_or(&[])).chars().filter(|c| !c.is_control()).take(300).collect::<String>());
                }
                Err(Fail::Said(e)) => println!("{n} {m} said {e}"),
                Err(Fail::Node(e)) => println!("{n} {m} node {e}"),
            }
        }
    }
    println!("{:?}", object(&http, CLOCK).await);
}

#[tokio::test]
#[ignore]
async fn sui_live_base() {
    let http = http();
    let w = "0xb1ffbc2e1915f44b8f271a703becc1bf8aa79bc22431a58900a102892b783c25";
    println!("{:?}", package(&http, "0xf95b06141ed4a174f239417323bde3f209b972f5930d8521ea38a52aff3a6ddf").await.map(|p| bcs::hex(&p)));
    println!("{:?} {:?}", coin(&http, "0x02::sui::SUI").await, coin(&http, "0x2::sui::NOPE").await);
    let b = balances(&http, w).await.unwrap();
    println!("{} coins, with address balance: {:?}", b.len(), b.iter().filter(|h| h.direct > 0).take(3).collect::<Vec<_>>());
    let kinds: Vec<String> = b.iter().map(|h| h.kind.clone()).collect();
    println!("{:?}", prices(&http, &kinds).await);
    let sui = purse(&http, w, SUI).await.unwrap();
    println!("SUI {} direct {} epoch {:?}", sui.total, sui.direct, epoch(&http).await);
    for amount in [1_000_000_000, sui.total - SUI_KEEP] {
        let mut t = Ptb::default();
        let c = sui.take(&mut t, amount).unwrap();
        t.transfer(vec![c], &addr("0x5").unwrap());
        let r = finish(&http, &t, w, &sui, amount).await.unwrap();
        println!("{:?} budget {} {} bytes", r.sim, r.budget, r.tx.len());
    }
}

/// Lending: `SUI_LEND="navi borrow USDC 5 0x..." c test sui_live_lend -- --ignored --nocapture` (several with ;), or
/// `navi markets`, `navi account 0x...`.
#[tokio::test]
#[ignore]
async fn sui_live_lend() {
    use crate::sui::lend::*;
    let http = http();
    for one in std::env::var("SUI_LEND").unwrap_or_default().split(';') {
        let w: Vec<&str> = one.split_whitespace().collect();
        let Some(p) = w.first().and_then(|p| Project::parse(p)) else { continue };
        let m = if w.len() < 4 { markets(&http, p).await.unwrap() } else { vec![] };
        match w[1..] {
            ["markets"] => m.iter().filter(|x| x.open || x.lends).for_each(|x| println!("{} {} {} price {:?} supply {:.2}+{:.2} borrow {:.2}-{:.2} size {:.0} lent {:.0} free {:.0} room {:.0} ltv {} liq {} w {} open {} lends {} {:?}", x.index, x.coin.symbol, x.coin.decimals, x.price, x.supply_apy, x.supply_reward, x.borrow_apy, x.borrow_reward, x.supplied, x.borrowed, x.available, x.room, x.ltv, x.liq, x.weight, x.open, x.lends, x.feeds.len())),
            ["account", who] => {
                let a = account(&http, p, who, &m).await.unwrap();
                let say = |l: &[(u64, u64)]| l.iter().map(|(i, v)| { let c = &m.iter().find(|x| x.index == *i).unwrap().coin; format!("{} {}", text(*v, c.decimals), c.symbol) }).collect::<Vec<_>>().join(", ");
                println!("{} {who}: lent {} | owes {} | {:?} others {} SUI {}", p.name(), say(&a.deposits), say(&a.debts), Health::of(&a, &m).map(|h| (h.collateral as i64, h.debt as i64, h.factor())), a.others, purse(&http, who, SUI).await.unwrap().total);
            }
            [what, token, amount, who, ref rest @ ..] => {
                let mut a = json!({ "chain": "sui", "protocol": p.slug(), "token": token, "amount": amount, "wallet": who });
                for r in rest { let (k, v) = r.split_once('=').unwrap(); a[k] = v.parse::<f64>().ok().filter(|_| k == "minHealthFactor").map_or(json!(v), |x| json!(x)); }
                let act = match what { "lend" => Action::Supply, "withdraw" => Action::Withdraw, "borrow" => Action::Borrow, _ => Action::Repay };
                match build(&http, a.as_object().unwrap(), act).await {
                    Ok(mut v) => { v["transaction"] = json!(v["transaction"].as_str().map(str::len)); println!("OK {one}\n   {} {} {} {}", v["simulation"], v["position"], v["after"], v["warnings"]) }
                    Err(e) => println!("NO {one}\n   {}", e.0),
                }
            }
            _ => {}
        }
    }
}

/// What the lending contracts themselves say each coin is worth, against the outside price: c test sui_live_own -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn sui_live_own_prices() {
    let http = http();
    let now = chrono::Utc::now().timestamp() as f64;
    let m = object(&http, "0x84030d26d85eaa7035084a057f2f11f701b7e2e4eda87551becbc7c97505ece1").await.unwrap();
    for r in m.json["reserves"].as_array().unwrap() {
        println!("SUILEND {} price {} smooth {} at {} now {now}", r["coin_type"], r["price"], r["smoothed_price"], r["price_last_update_timestamp_s"]);
    }
    let p = object(&http, "0x1568865ed9a0b5ec414220e8f79b3d04c77acc82358f6e5ae4635687392ffbef").await.unwrap();
    println!("NAVI {}", p.json);
    if let Some(t) = p.json["price_oracles"]["id"].as_str() {
        for f in fields(&http, t, 200).await.unwrap() { println!("NAVIP {}", f.json); }
    }
    for p in [crate::sui::lend::Project::Suilend, crate::sui::lend::Project::Navi] {
        for m in crate::sui::lend::markets(&http, p).await.unwrap() {
            println!("MARKET {} {} {} {} llama {:?} supplied {} reward {} {}", p.slug(), m.index, m.coin.symbol, m.coin.kind, m.price, m.supplied, m.supply_reward, m.borrow_reward);
        }
    }
}
