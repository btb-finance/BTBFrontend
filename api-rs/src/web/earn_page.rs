//! The Earn page (`/earn`): every place a token earns (lending on every chain, Morpho and Yearn vaults, savings, Pendle fixed
//! rates, Kamino on Solana) ranked by yield, and liquid staking tokens. Liquidity pools live on the Pools page, not here. A lending or vault row has a Deposit button that opens `/earn/deposit` in the side panel, as Add LP does.
//!
//! Numbers come from `compare_yield` and `staking_rates`; deposits are built by `build_lend` and `build_vault_deposit`.
//! The list starts with places that pay something and take a deposit right here; "Apps" adds the ones that need their own app.

use super::*;

const TOKENS: [&str; 8] = ["USDC", "USDT", "USDe", "DAI", "ETH", "WBTC", "SOL", "Staking"];
const CHAINS: [(&str, &str); 10] = [("", "All chains"), ("ethereum", "Ethereum"), ("base", "Base"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism"), ("bnb", "BNB"), ("polygon", "Polygon"), ("avalanche", "Avalanche"), ("solana", "Solana"), ("sui", "Sui")];
const KINDS: [(&str, &str); 5] = [("", "All types"), ("lend", "Lending"), ("vault", "Vaults"), ("fixed", "Fixed rate"), ("savings", "Savings")];
const PROTOCOLS: [(&str, &str); 15] = [("", "All protocols"), ("aave", "Aave"), ("morpho", "Morpho"), ("compound", "Compound"), ("fluid", "Fluid"), ("euler", "Euler"), ("spark", "Spark"), ("moonwell", "Moonwell"), ("venus", "Venus"), ("kamino", "Kamino"), ("jupiter", "Jupiter Lend"), ("pendle", "Pendle"), ("yearn", "Yearn"), ("suilend", "Suilend"), ("navi", "NAVI")];
const SORTS: [(&str, &str); 2] = [("tvl", "Size"), ("totalApy", "APY")];
const APPS: [(&str, &str); 2] = [("", "On BTB"), ("all", "All apps")];
/// Smaller places are left out: their rates jump and little money can leave at once.
const MIN_TVL: f64 = 1_000_000.0;

const PER_PAGE: usize = 25;

const STYLE: &str = r#"<style>table.earn .up{font-weight:600}table.earn .warn{color:var(--amber)!important}main table.lean.earn .tkn{display:flex;flex-wrap:nowrap;align-items:center;gap:12px;min-width:0}.earn .tkn b{overflow-wrap:anywhere}main table.earn td .btn{white-space:nowrap}</style>"#;

/// The deposit panel: what goes in, what it earns.
const PANEL_STYLE: &str = r#"<style>.edep{max-width:560px;margin:0 auto;display:grid;gap:16px}.ecard{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px;display:grid;gap:12px}.ecard .ehd{display:flex;justify-content:space-between;align-items:center;gap:12px}.ecard .ehd b{font-size:var(--t-head)}.ecard .ehd span{color:var(--mute);font-size:var(--t-foot)}
.ein{border:1px solid var(--line2);border-radius:var(--r);padding:12px 16px;display:grid;gap:8px}.ein .l{display:flex;justify-content:space-between;gap:8px;font-size:var(--t-foot);color:var(--mute)}.ein .l button{background:none;border:0;padding:0;height:auto!important;min-height:0;color:var(--blue);font:inherit;font-weight:600;cursor:pointer;margin-left:8px}.ein .w{display:flex;align-items:center;gap:12px}.ein .w input{flex:1;min-width:0;background:transparent!important;border:0!important;box-shadow:none!important;padding:0!important;font-size:var(--t-title2);font-weight:600;color:var(--text)}.ein .w b{font-size:var(--t-head)}
.epay{display:grid;grid-auto-flow:column;grid-auto-columns:1fr;gap:2px;padding:3px;border-radius:999px;background:var(--fill)}.epay button{height:calc(var(--ctl) - 6px);min-height:0;border-radius:999px;border:0;background:none;color:var(--text);font:inherit;font-weight:600;cursor:pointer}.epay button.on{background:var(--seg);color:var(--text);box-shadow:0 1px 3px rgba(0,0,0,.25)}
.eearn{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}.eearn div{background:var(--card2);border-radius:var(--r-in);padding:8px 12px;display:grid;gap:2px}.eearn span{color:var(--mute);font-size:var(--t-cap)}.eearn b{font-size:var(--t-head);font-variant-numeric:tabular-nums}</style>"#;

fn cap_first(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// 4.9 -> "4.90%".
fn pc(x: f64) -> String {
    format!("{x:.2}%")
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

/// "BNB Chain" -> "bnb", "Ethereum" -> "ethereum".
fn slug(chain_name: &str) -> String {
    chain_name.split_whitespace().next().unwrap_or("").to_lowercase()
}

/// How one market can be deposited here, if it can: (kind, chain id or name, protocol, vault address).
fn deposit_of(m: &Value) -> Option<(&'static str, String, &'static str, String)> {
    if s(m, "protocol") == "Kamino" {
        return (m["canBuild"] == true).then(|| ("lend", "solana".into(), "kamino", String::new()));
    }
    let chain = m["chainId"].as_i64().map(|c| c.to_string()).unwrap_or_default();
    if chain.is_empty() {
        return None;
    }
    match (s(m, "kind"), s(m, "protocol"), s(m, "source")) {
        ("lend", "Aave V3", "aave") => Some(("lend", chain, "aave-v3", String::new())),
        // One coin can be in several Aave V4 markets: the market says which, and the hub where it has the coin twice.
        ("lend", "Aave V4", _) if crate::yields::builds(m) => Some(("lend", chain, "aave-v4", [s(m, "market"), s(m, "hub")].join(" ").trim().to_string())),
        // On Sui two coins can have one name: the coin type says which.
        ("lend", p @ ("Suilend" | "NAVI"), _) if m["chainId"] == crate::sui::CHAIN_ID => m["tokenAddress"].as_str().map(|t| ("lend", chain, if p == "NAVI" { "navi" } else { "suilend" }, t.to_string())),
        ("vault", _, _) | ("savings", _, _) => m["address"].as_str().filter(|a| a.len() == 42).map(|a| ("vault", chain, "", a.to_string())),
        _ => None,
    }
}

/// Where a market that cannot be deposited here is used: its own app.
fn app_url(m: &Value) -> Option<String> {
    if let Some(u) = m["url"].as_str().filter(|u| u.starts_with("https://")) {
        return Some(u.to_string());
    }
    match s(m, "protocol") {
        "Kamino" => Some("https://kamino.com/earn/lend".into()),
        "Jupiter Lend" => Some("https://jup.ag/lend".into()),
        _ => None,
    }
}

fn kind_label(k: &str) -> &str {
    match k { "lend" => "Lending", "vault" => "Vault", "savings" => "Savings", "fixed" => "Fixed rate", "stake" => "Staking", other => other }
}

/// One row: the token and where it goes, what kind of place, its size, the rate, the button.
struct Line<'a> { logo: String, token: &'a str, at: String, note: String, apy: f64, tvl: Option<f64>, kind: &'a str, act: String }

fn line(l: Line) -> String {
    let letter = l.token.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let img = if l.logo.is_empty() { String::new() } else { format!(r#"<img src="{}" alt="" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&l.logo)) };
    format!(
        r#"<tr><td><div class="tkn"><span class="lgo" aria-hidden="true">{}{img}</span><span><b>{}</b><small>{}</small></span></div></td><td class="xs">{}</td><td class="n xs">{}</td><td class="n up">{}{}</td><td class="n">{}</td></tr>"#,
        esc(&letter), esc(l.token), esc(&l.at), esc(kind_label(l.kind)), l.tvl.map(usd).unwrap_or_default(), pc(l.apy), l.note, l.act
    )
}

/// "2027-03-26" -> "26 Mar 2027".
fn day(d: &str) -> String {
    let p: Vec<&str> = d.split('-').collect();
    let month = p.get(1).and_then(|m| m.parse::<usize>().ok()).and_then(|m| ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].get(m.wrapping_sub(1)).copied());
    match (p.as_slice(), month) { ([y, _, d], Some(m)) => format!("{} {m} {y}", d.trim_start_matches('0')), _ => d.to_string() }
}

/// Where the money goes, in one line: "Steakhouse Prime, Morpho, Base". The protocol's name is said once.
fn place(m: &Value) -> String {
    let (name, by, token) = (s(m, "name"), s(m, "protocol"), s(m, "token"));
    let first = if s(m, "kind") == "fixed" { format!("Until {}", day(s(m, "maturity"))) } else if name.eq_ignore_ascii_case(token) || name.is_empty() { String::new() } else { name.to_string() };
    let by = if first.to_lowercase().contains(&by.to_lowercase()) { "" } else { by };
    let first = if first == format!("{} {token}", s(m, "protocol")) { s(m, "protocol").to_string() } else { first };
    [first.as_str(), by, &cap_first(s(m, "chain"))].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")
}

/// The logo of a token whose market comes without an address (Yearn, Pendle, Kamino).
fn known_logo(sym: &str) -> String {
    let addr = match sym.to_uppercase().as_str() {
        "USDC" => "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48",
        "USDT" => "0xdac17f958d2ee523a2206206994597c13d831ec7",
        "DAI" => "0x6b175474e89094c44da98b954eedeac495271d0f",
        "ETH" | "WETH" => "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2",
        "WBTC" => "0x2260fac5e5542a773aa44fbcfedf7c193bc2c599",
        "USDE" => "0x4c9edd5852cd905f086c759e8383e09bff1e68b3",
        "SOL" => return "/logo/token/solana/So11111111111111111111111111111111111111112".into(),
        _ => return String::new(),
    };
    crate::logos::token_logo_path(1, addr)
}

/// The link of the deposit panel for a market that can be deposited here.
fn deposit_href(m: &Value) -> Option<String> {
    let (k, chain, protocol, vault) = deposit_of(m)?;
    Some(format!("/earn/deposit?kind={k}&chain={}&token={}&protocol={protocol}&vault={}", urlenc(&chain), urlenc(s(m, "token")), urlenc(&vault)))
}

fn row(m: &Value) -> String {
    // A rate that jumped is shown with what it was over the month; else what part of it is rewards.
    let note = match (m["steady"].as_bool(), m["apy30dPct"].as_f64()) {
        (Some(false), Some(x)) => format!(r#"<small class="warn">{} over 30 days</small>"#, pc(x)),
        (Some(false), None) => r#"<small class="warn">Changed a lot lately</small>"#.to_string(),
        _ if num(&m["rewardApyPct"]) >= 0.01 => format!("<small>{} in rewards</small>", pc(num(&m["rewardApyPct"]))),
        _ => String::new(),
    };
    let logo = m["chainId"].as_i64().zip(m["tokenAddress"].as_str()).map(|(c, a)| if c == crate::sui::CHAIN_ID { crate::sui::logo(a) } else { crate::logos::token_logo_path(c, a) }).or_else(|| m["tokenAddress"].as_str().filter(|a| s(m, "chain") == "Solana" && crate::solana::is_address(a)).map(|a| format!("/logo/token/solana/{a}"))).unwrap_or_else(|| known_logo(s(m, "token")));
    let fixed = super::fixed_page::href(m).filter(|_| s(m, "kind") == "fixed");
    let act = match (deposit_href(m).or(fixed), app_url(m)) {
        (Some(h), _) => format!(r#"<a class="btn" href="{}">{}</a>"#, esc(&h), if s(m, "kind") == "fixed" { "Lock rate" } else { "Deposit" }),
        (None, Some(u)) => format!(r#"<a class="btn" href="{}" target="_blank" rel="noopener noreferrer">Open app</a>"#, esc(&u)),
        _ => String::new(),
    };
    line(Line { logo, token: s(m, "token"), at: place(m), note, apy: num(&m["totalApyPct"]), tvl: m["tvlUsd"].as_f64(), kind: s(m, "kind"), act })
}

/// A staking token from `staking_rates`, with a swap link on EVM chains.
fn staking_row(x: &Value) -> String {
    let chain = s(x, "chain");
    let act = if chain.eq_ignore_ascii_case("solana") { String::new() } else { format!(r#"<a class="btn" href="/swap?chain={}&amp;from={}&amp;to={}">Swap</a>"#, if chain == "Hyperliquid L1" { "hyperevm".into() } else { esc(&urlenc(&slug(chain))) }, if chain == "Hyperliquid L1" { "HYPE" } else { "ETH" }, esc(&urlenc(s(x, "token")))) };
    line(Line { logo: String::new(), token: s(x, "token"), at: format!("{}, {}", s(x, "protocol"), cap_first(chain)), note: String::new(), apy: num(&x["stakingApyPct"]), tvl: x["tvlUsd"].as_f64(), kind: "stake", act })
}

fn table(rows: &[String]) -> String {
    if rows.is_empty() { return r#"<p class="lean-0">Nothing matches. Try fewer filters.</p>"#.into(); }
    ui::lean(r#"<th>Token</th><th class="xs">Type</th><th class="n xs">TVL</th><th class="n">APY</th><th></th>"#, rows, rows.len()).replacen("lean\"", "lean earn\"", 1)
}

fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(v, l)| ((*v).to_string(), (*l).to_string())).collect()
}

/// What the page is asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Ask { token: &'static str, chain: &'static str, kind: &'static str, protocol: &'static str, sort: &'static str, apps: &'static str }

/// The pages of one kind (Pendle, Staking) do not offer to choose the kind again.
fn filters_bar(a: Ask) -> String {
    if a.token == "Staking" { return String::new(); }
    let fixed = a.kind == "fixed";
    let pick = |name, title, cur, none, opts, logos| ui::Pick { name, title, cur, none, opts, logos };
    let tokens: Vec<(String, String)> = std::iter::once((String::new(), "All tokens".to_string())).chain(TOKENS.iter().filter(|t| **t != "Staking").map(|t| (t.to_string(), t.to_string()))).collect();
    let logos: Vec<String> = CHAINS.iter().map(|c| if c.0.is_empty() { String::new() } else { crate::logos::chain_logo_path(c.0) }).collect();
    let (chains, kinds, protocols, sorts, apps) = (opts(&CHAINS), opts(&KINDS), opts(&PROTOCOLS), opts(&SORTS), opts(&APPS));
    let mut filters = vec![pick("token", "Token", a.token, "", &tokens, &[])];
    filters.push(pick("chain", "Network", a.chain, "", &chains, &logos));
    if !fixed {
        filters.extend([pick("kind", "Type", a.kind, "", &kinds, &[]), pick("protocol", "Protocol", a.protocol, "", &protocols, &[]), pick("apps", "Apps", a.apps, "", &apps, &[])]);
    }
    let settings = vec![pick("sort", "Sort", a.sort, SORTS[0].0, &sorts, &[])];
    ui::Bar { action: if fixed { "/earn/pendle" } else { "/earn" }, filters, settings, ..Default::default() }.html()
}

fn page_of(qm: &HashMap<String, String>) -> usize {
    q(qm, "page").parse().unwrap_or(1).clamp(1, 1000)
}

fn parse_filters(qm: &HashMap<String, String>) -> Ask {
    let one = |list: &[(&'static str, &str)], k: &str| list.iter().map(|x| x.0).find(|x| *x == q(qm, k));
    Ask {
        token: TOKENS.iter().find(|t| t.eq_ignore_ascii_case(q(qm, "token"))).copied().unwrap_or(""),
        chain: one(&CHAINS, "chain").unwrap_or(""),
        kind: one(&KINDS, "kind").unwrap_or(""),
        protocol: one(&PROTOCOLS, "protocol").unwrap_or(""),
        sort: one(&SORTS, "sort").unwrap_or("tvl"),
        apps: one(&APPS, "apps").unwrap_or(""),
    }
}

async fn build_rows(app: &App, w: Ask, page: usize) -> (String, Option<(f64, String, String, String)>, usize) {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String, Option<(f64, String, String, String)>, usize)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    let Ask { token, chain, kind, protocol, sort, apps } = w;
    let ck = format!("{token}|{chain}|{kind}|{protocol}|{sort}|{apps}|{page}");
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&ck).filter(|(t, _, _, _)| t.elapsed().as_secs() < 60).map(|(_, s, top, n)| (s.clone(), top.clone(), *n))) {
        return hit;
    }
    let mut best: Option<(f64, String, String, String)> = None;
    let mut count = 0usize;
    let html = if token == "Staking" {
        match api(app, "staking_rates", Map::new()).await {
            Ok(v) => {
                let list = v["staking"].as_array().cloned().unwrap_or_default();
                count = list.len();
                for x in &list {
                    let apy = num(&x["stakingApyPct"]);
                    if best.as_ref().map(|b| apy > b.0).unwrap_or(true) {
                        best = Some((apy, format!("{} {}", s(x, "token"), s(x, "protocol")), s(x, "chain").to_string(), usd(num(&x["tvlUsd"]))));
                    }
                }
                table(&list.iter().map(staking_row).collect::<Vec<_>>())
            }
            Err(e) => note(&e, true),
        }
    } else {
        let ask = |sort: &str, limit: usize, skip: usize| {
            let kinds = if kind.is_empty() { json!(["lend", "vault", "savings", "fixed"]) } else { json!([kind]) };
            let mut a = args(&[("token", json!(if token.is_empty() { "all" } else { token })), ("chain", json!(chain)), ("limit", json!(limit)), ("offset", json!(skip)), ("minTvlUsd", json!(MIN_TVL)), ("minApyPct", json!(0.1)), ("onBtb", json!(apps.is_empty())), ("sortBy", json!(sort)), ("kinds", kinds)]);
            if !protocol.is_empty() {
                a.insert("protocol".into(), json!(protocol));
            }
            api(app, "compare_yield", a)
        };
        let from = (page - 1) * PER_PAGE;
        let (list, top) = futures::join!(ask(sort, PER_PAGE, from), ask("apy", 1, 0));
        best = top.ok().and_then(|v| v["markets"].get(0).cloned()).map(|m| (num(&m["totalApyPct"]).max(num(&m["baseApyPct"])), s(&m, "protocol").to_string(), s(&m, "chain").to_string(), usd(num(&m["tvlUsd"]))));
        match list {
            Err(e) => note(&e, true),
            Ok(v) => {
                let items = v["markets"].as_array().cloned().unwrap_or_default();
                count = v["matches"].as_u64().unwrap_or(0) as usize;
                table(&items.iter().map(row).collect::<Vec<_>>())
            }
        }
    };
    if let Ok(mut g) = CACHE.write() {
        if g.len() > 256 {
            g.retain(|_, (t, _, _, _)| t.elapsed().as_secs() < 60);
        }
        g.insert(ck, (std::time::Instant::now(), html.clone(), best.clone(), count));
    }
    (html, best, count)
}

async fn render_earn_page(app: &App, w: Ask, page: usize, canon_override: Option<&str>) -> Response {
    let (rows_html, best, count) = build_rows(app, w, page).await;
    let token = w.token;
    let is_staking = token == "Staking";
    let named = if token.is_empty() { "Crypto" } else { token };
    let (title_s, desc_s, h1_s, summary_s) = match &best {
        Some((apy, proto, ch, tvl)) if is_staking => (
            format!("Best Crypto Staking Yields Today (Up to {} APY)", pc(*apy)),
            format!("Live crypto liquid staking yields across {count} protocols. Top staking rate today is {} on {proto} ({ch}, {tvl} TVL). Compare ETH, SOL, and multi-chain staking on BTB.", pc(*apy)),
            "Best crypto staking yields today".to_string(),
            format!("The best staking rate now is {} on {} ({}, {} in it).", pc(*apy), esc(proto), esc(ch), esc(tvl)),
        ),
        Some((apy, _, ch, tvl)) if w.kind == "fixed" => (
            format!("Pendle Fixed Rates Today (Up to {} APY)", pc(*apy)),
            format!("{count} live Pendle fixed rates. The highest is {} on {ch} ({tvl} TVL). Lock a rate until a set day, sell early or redeem at the end, on BTB.", pc(*apy)),
            "Pendle fixed rates".to_string(),
            format!("You lock a rate today and get it on the day shown. The highest now is {} on {} ({} in it), of {count}. Selling before that day can pay less.", pc(*apy), esc(ch), esc(tvl)),
        ),
        Some((apy, proto, ch, tvl)) => (
            format!("Best Place to Earn {named} Yield Today (Up to {} APY)", pc(*apy)),
            format!("Compare {count} live {named} DeFi yields across Aave, Morpho, Compound, Pendle, Euler, and Kamino. Top live {named} rate today is {} on {proto} ({ch}, {tvl} TVL). Deposit directly on BTB.", pc(*apy)),
            format!("Best place to earn {named} yield today"),
            format!("The best {} rate now is {} on {} ({}, {} in it), of {}.", if token.is_empty() { "" } else { token }, pc(*apy), esc(proto), esc(ch), esc(tvl), ui::count(count, "place")).replace("best  rate", "best rate"),
        ),
        None if is_staking => (
            "Best Crypto Staking Yields Today (ETH, SOL & Liquid Staking)".to_string(),
            "Compare live liquid staking yields for ETH, SOL, and major proof-of-stake tokens across DeFi on BTB.".to_string(),
            "Best crypto staking yields today".to_string(),
            "Compare live liquid staking rates across Ethereum, Solana, and major chains.".to_string(),
        ),
        None => (
            format!("Best Place to Earn {named} Yield Today (Live DeFi APY)"),
            format!("Compare live {named} yields across lending markets, vaults, Pendle fixed rates, and savings protocols on BTB."),
            format!("Best place to earn {named} yield today"),
            format!("Compare live {named} lending, vault, Pendle fixed-rate, and savings yields across chains."),
        ),
    };
    let faq_ld = json!({
        "@context": "https://schema.org",
        "@type": "FAQPage",
        "mainEntity": [{
            "@type": "Question",
            "name": if is_staking { "Where can I earn the highest crypto staking yield today?".to_string() } else { format!("Where is the best place to earn {named} yield today?") },
            "acceptedAnswer": { "@type": "Answer", "text": summary_s }
        }]
    });
    let mut pg = Page::new(&title_s, if is_staking { "staking" } else if w.kind == "fixed" { "pendle" } else { "earn" }, None);
    pg.desc = Some(&desc_s);
    if let Some(c) = canon_override {
        pg.canonical = Some(c);
    }
    pg.tools.extend(["compare_yield", "staking_rates", "build_lend", "build_vault_deposit"]);
    let ask_q = if is_staking { "What are the safest crypto staking yields today?".to_string() } else { format!("What is the best place to earn {named} yield today?") };
    let pages = if is_staking { 1 } else { count.div_ceil(PER_PAGE) };
    let link = |p: usize| format!("/earn?{}", super::qs(&[("token", token.into()), ("chain", w.chain.into()), ("kind", w.kind.into()), ("protocol", w.protocol.into()), ("sort", if w.sort == "tvl" { String::new() } else { w.sort.into() }), ("apps", w.apps.into()), ("page", p.to_string())]));
    let pager = if page < pages { ui::more(&link(page + 1)) } else { String::new() };
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{}</script><h1 class="sr">{}</h1><div class="lean-top">{}{}</div>{rows_html}{pager}<p class="lean-n">{summary_s} Rates change, and money in a contract can be lost.</p><p class="lean-n"><a href="/ask?q={}">Ask BTB</a></p>"#,
        faq_ld.to_string().replace('<', "\\u003c"),
        esc(&h1_s),
        nav::pills(pg.nav),
        filters_bar(w),
        urlenc(&ask_q),
    );
    ok(pg.render(&body), "public, max-age=60")
}

/// `/earn`: server-rendered live yields (instant for humans, Google, Gemini, ChatGPT, and Perplexity).
pub async fn earn(State(app): State<App>, Query(qm): Q) -> Response {
    let w = parse_filters(&qm);
    let token = w.token;
    let canon = if token.is_empty() { "/earn".to_string() } else { format!("/earn/{}", token.to_lowercase()) };
    render_earn_page(&app, w, page_of(&qm), Some(&canon)).await
}

/// `/earn/{asset}`: dedicated SEO & AI-search landing page (e.g. `/earn/usdc`, `/earn/eth`, `/earn/staking`).
pub async fn earn_asset(State(app): State<App>, Path(asset): Path<String>, Query(qm): Q) -> Response {
    let Some(token) = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(&asset)).copied() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let canon = format!("/earn/{}", token.to_lowercase());
    render_earn_page(&app, Ask { token, ..parse_filters(&qm) }, page_of(&qm), Some(&canon)).await
}

/// `/earn/pendle`: the fixed rates of Pendle, biggest first.
pub async fn pendle(State(app): State<App>, Query(qm): Q) -> Response {
    render_earn_page(&app, Ask { kind: "fixed", ..parse_filters(&qm) }, page_of(&qm), Some("/earn/pendle")).await
}

/// `/earn/data`: the ranked rows as a fragment (cached 60s per filter combo).
pub async fn data(State(app): State<App>, Query(qm): Q) -> Response {
    super::swap_page::fragment(build_rows(&app, parse_filters(&qm), page_of(&qm)).await.0)
}

/// `/earn/deposit?kind=&chain=&token=&protocol=&vault=`: one market's deposit, opened in the side panel. The rate, the
/// balances and what can be spent are read by the server.
pub async fn deposit(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Deposit", "earn", None);
    pg.noindex = true;
    pg.tools.extend(["compare_yield", "build_lend", "build_vault_deposit"]);
    let (kind, chain, token) = (q(&qm, "kind"), q(&qm, "chain"), q(&qm, "token"));
    let missing = |pg: &Page| (StatusCode::NOT_FOUND, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], pg.render(&format!(r#"<section class="bar"><h1>Market not found</h1></section>{}<a class="btn" href="/earn">All rates</a>"#, note("This market is not in the live list right now.", true)))).into_response();
    let sol = chain == "solana" && kind == "lend";
    let Some(id) = chain.parse::<i64>().ok().or(sol.then_some(-1)).filter(|_| matches!(kind, "lend" | "vault")) else { return missing(&pg) };
    let kinds = if kind == "lend" { json!(["lend"]) } else { json!(["vault", "savings"]) };
    let same = |m: &&Value| deposit_of(m).is_some_and(|(k, c, p, v)| k == kind && c == chain && p == q(&qm, "protocol") && v.eq_ignore_ascii_case(q(&qm, "vault")) && s(m, "token").eq_ignore_ascii_case(token));
    let mut found = None;
    for skip in [0, 50, 100, 150] {
        let r = api_uncounted(&app, "compare_yield", args(&[("token", json!(token)), ("chain", json!(if id == crate::sui::CHAIN_ID { "sui" } else { chain })), ("limit", json!(50)), ("offset", json!(skip)), ("sortBy", json!("tvl")), ("minTvlUsd", json!(0)), ("kinds", kinds.clone())])).await;
        let l = r.ok().and_then(|v| v["markets"].as_array().cloned()).unwrap_or_default();
        found = l.iter().find(same).cloned();
        if found.is_some() || l.len() < 50 {
            break;
        }
    }
    let Some(m) = found else { return missing(&pg) };
    let sui = id == crate::sui::CHAIN_ID;
    let wallet = signer(&h, &qm);
    let mut pay = match (&wallet, m["tokenAddress"].as_str()) {
        (Some(w), Some(a)) if sol => crate::kamino::payable(&app.http, a, s(&m, "token"), w).await,
        (Some(w), Some(a)) if sui => crate::sui::wallet::spendable(&app.http, w, a).await.map(|(all, max)| (s(&m, "token").to_string(), all, max)).into_iter().collect(),
        (Some(w), Some(a)) => crate::builders::payable(&app.http, id, a, s(&m, "token"), w).await,
        _ => vec![],
    };
    // The one with more in it is chosen first.
    let amount = |x: &str| x.parse::<f64>().unwrap_or(0.0);
    pay.sort_by(|a, b| amount(&b.2).total_cmp(&amount(&a.2)));
    let first = pay.first().cloned().unwrap_or_else(|| (s(&m, "token").to_string(), String::new(), String::new()));
    let picks: String = if pay.len() > 1 {
        let b: String = pay.iter().enumerate().map(|(i, (sym, bal, max))| format!(r#"<button type="button" class="{}" data-pay="{}" data-bal="{}" data-max="{}">{}</button>"#, if i == 0 { "on" } else { "" }, esc(sym), esc(&short_amount(bal)), esc(max), esc(sym))).collect();
        format!(r#"<div class="epay" role="group" aria-label="Pay with">{b}</div>"#)
    } else {
        String::new()
    };
    let apy = num(&m["totalApyPct"]);
    let earn: String = [(100.0, "$100"), (1_000.0, "$1,000"), (10_000.0, "$10,000")].iter().map(|(x, on)| format!("<div><span>On {on}</span><b>{}</b></div>", super::portfolio_page::dollars(x * apy / 100.0))).collect();
    let query = format!("kind={kind}&chain={}&token={}&protocol={}&vault={}", urlenc(chain), urlenc(token), urlenc(q(&qm, "protocol")), urlenc(q(&qm, "vault")));
    let bal = if wallet.is_some() { format!(r#"<span><i id="ed-bal" style="font-style:normal">Balance {}</i><button type="button" id="ed-max" data-max="{}">Max</button></span>"#, esc(&short_amount(&first.1)), esc(&first.2)) } else { String::new() };
    let body = format!(
        r#"{}{PANEL_STYLE}<section class="bar"><h1 style="margin:0;font-size:var(--t-title2)">{}</h1><p class="muted" style="margin:4px 0 0">{} on {} · {} · {}</p></section>
<div class="edep" id="ed" data-q="{}" data-pay="{}"><section class="ecard"><div class="ehd"><b>Deposit</b></div>{picks}<div class="ein"><div class="l"><label for="ed-amt">Amount</label>{bal}</div><div class="w"><input id="ed-amt" inputmode="decimal" autocomplete="off" placeholder="0"><b id="ed-sym">{}</b></div></div>
<button type="button" id="ed-go" class="btn go" style="height:52px;width:100%"{}>{}</button><div id="ed-msg" class="swmsg" role="status" aria-live="polite"></div></section>
<section class="ecard"><div class="ehd"><b>What it earns</b><span>{} a year now</span></div><div class="eearn">{earn}</div><p class="muted" style="margin:0;font-size:var(--t-foot)">The rate changes over time. Smart contract risk applies. Not financial advice.</p></section></div>"#,
        super::swap_page::STYLE, esc(if s(&m, "name").is_empty() { s(&m, "protocol") } else { s(&m, "name") }), esc(s(&m, "protocol")), esc(&cap_first(s(&m, "chain"))), esc(kind_label(s(&m, "kind"))), m["tvlUsd"].as_f64().map(|t| format!("TVL {}", usd(t))).unwrap_or_default(),
        esc(&query), esc(&first.0), esc(&first.0), if wallet.is_some() { " disabled" } else { "" }, if wallet.is_some() { "Enter an amount" } else { "Connect wallet" }, pc(apy)
    );
    pg.extra_js = Some(JS);
    ok(pg.render(&body), "no-store")
}

/// `/earn/withdraw?kind=unlend|unvault&chain=&token=&vault=`: take a deposit back, opened in the side panel. What is
/// there and how much can leave now comes from the withdrawal builder itself.
pub async fn withdraw(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Withdraw", "portfolio", None);
    pg.noindex = true;
    pg.tools.extend(["build_withdraw", "build_vault_withdraw", "build_repay"]);
    let fail = |pg: &Page, m: &str| bad(pg.render(&format!(r#"<section class="bar"><h1>Withdraw</h1></section>{}<a class="btn" href="/portfolio">Portfolio</a>"#, note(m, true))));
    let sui = crate::sui::is_sui(q(&qm, "chain"));
    let Some(wallet) = signer(&h, &qm) else { return fail(&pg, "Connect your wallet first.") };
    let read = if sui && q(&qm, "kind") != "repay" { crate::sui::wallet::deposit(&app.http, &wallet, q(&qm, "vault"), q(&qm, "token")).await.map_err(|e| e.0) } else { take_back(&app, &qm, &wallet, "max").await };
    let r = match read {
        Ok(r) => r,
        Err(e) => return fail(&pg, &e),
    };
    let (p, sym) = (&r["position"], s(&r["token"], "symbol"));
    let repay = q(&qm, "kind") == "repay";
    let have = p["suppliedNow"].as_str().or(p["worthNow"].as_str()).or(p["owedNow"].as_str()).unwrap_or("0");
    let now = p["withdrawableNow"].as_str().or(p["canRepayNow"].as_str()).filter(|x| x.parse::<f64>().is_ok()).unwrap_or(have);
    let name = if repay { format!("Repay {sym} on Kamino") } else if q(&qm, "chain") == "solana" { format!("{sym} on Kamino") } else if s(&r, "vaultName").is_empty() { format!("{sym} on Aave") } else { s(&r, "vaultName").to_string() };
    let query = format!("kind={}&chain={}&token={}&vault={}&protocol={}", urlenc(q(&qm, "kind")), urlenc(q(&qm, "chain")), urlenc(q(&qm, "token")), urlenc(q(&qm, "vault")), urlenc(q(&qm, "protocol")));
    let amount = |x: &str| x.parse::<f64>().unwrap_or(0.0);
    // All of it can leave: "All" then takes the interest of the last seconds too.
    let whole = if repay { p["coversAll"] == true } else { amount(now) >= amount(have) };
    let (word, held, left) = if repay { ("Repay", "You owe", "You can pay") } else { ("Withdraw", "You have", "Available") };
    let parts: String = [25u32, 50, 75].iter().map(|c| format!(r#"<button type="button" data-part="{}">{c}%</button>"#, esc(&short_amount(&format!("{:.8}", amount(now) * *c as f64 / 100.0))))).collect();
    let warn: String = r["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).map(|w| note(w, false)).collect();
    let body = format!(
        r#"{}{PANEL_STYLE}<section class="bar"><h1 style="margin:0;font-size:var(--t-title2)">{}</h1><p class="muted" style="margin:4px 0 0">{held} {} {}</p></section>
<div class="edep" id="ed" data-q="{}" data-pay="{}" data-do="{word}"><section class="ecard"><div class="ehd"><b>{word}</b></div><div class="ein"><div class="l"><label for="ed-amt">Amount</label><span><i id="ed-bal" style="font-style:normal">{left} {}</i><button type="button" id="ed-max" data-max="{}" data-all="{}">Max</button></span></div><div class="w"><input id="ed-amt" inputmode="decimal" autocomplete="off" placeholder="0"><b id="ed-sym">{}</b></div></div>
<div class="epay">{parts}<button type="button" data-part="all">All</button></div>
<button type="button" id="ed-go" class="btn go" style="height:52px;width:100%" disabled>Enter an amount</button><div id="ed-msg" class="swmsg" role="status" aria-live="polite"></div></section>{warn}</div>"#,
        super::swap_page::STYLE, esc(&name), esc(&short_amount(have)), esc(sym), esc(&query), esc(sym), esc(&short_amount(now)), esc(now), if whole { "1" } else { "" }, esc(sym)
    );
    pg.extra_js = Some(JS);
    ok(pg.render(&body), "no-store")
}

/// The wallet that signs on the chain of this panel.
fn signer(h: &HeaderMap, qm: &HashMap<String, String>) -> Option<String> {
    if q(qm, "chain") == "solana" { cookie_sol(h) } else if crate::sui::is_sui(q(qm, "chain")) { cookie_sui(h) } else { cookie_wallet(h).filter(|w| is_evm(w)) }
}

/// The withdrawal of a lent token or a vault share, or the repayment of a Kamino loan, built for the wallet.
async fn take_back(app: &App, qm: &HashMap<String, String>, wallet: &str, amount: &str) -> Result<Value, String> {
    let base = [("chain", json!(q(qm, "chain"))), ("wallet", json!(wallet)), ("amount", json!(amount))];
    let mut a = args(&base);
    if q(qm, "kind") == "repay" {
        a.insert("token".into(), json!(q(qm, "token")));
        api_uncounted(app, "build_repay", a).await
    } else if q(qm, "kind") == "unlend" {
        a.insert("token".into(), json!(q(qm, "token")));
        if crate::sui::is_sui(q(qm, "chain")) {
            a.insert("protocol".into(), json!(q(qm, "vault")));
        } else if q(qm, "protocol") == "aave-v4" {
            a.insert("protocol".into(), json!("aave-v4"));
            v4_market(&mut a, qm);
        }
        api_uncounted(app, "build_withdraw", a).await
    } else {
        a.insert("vault".into(), json!(q(qm, "vault")));
        api_uncounted(app, "build_vault_withdraw", a).await
    }
}

/// The Aave V4 market, and its hub, that a panel's address carries.
fn v4_market(a: &mut Map<String, Value>, qm: &HashMap<String, String>) {
    if q(qm, "protocol") == "aave-v4" {
        for (k, v) in ["market", "hub"].iter().zip(q(qm, "vault").split_whitespace()) {
            a.insert((*k).into(), json!(v));
        }
    }
}

/// 0.006379720094754202 -> 0.00637972 (cut, never rounded up).
fn short_amount(x: &str) -> String {
    match x.split_once('.') {
        Some((i, f)) => { let f = f[..f.len().min(8)].trim_end_matches('0'); if f.is_empty() { i.to_string() } else { format!("{i}.{f}") } }
        None if x.is_empty() => "0".into(),
        None => x.to_string(),
    }
}

/// `/earn/build`: the deposit's steps for the connected wallet, for the page to send to the wallet itself.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let reply = |status: StatusCode, v: Value| (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    let Some(wallet) = signer(&h, &qm) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    let amount = q(&qm, "amount");
    if !super::swap_page::valid_amount(amount) && amount != "max" {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let chain = q(&qm, "chain");
    let pay = if crate::sui::is_sui(q(&qm, "chain")) { q(&qm, "vault") } else if q(&qm, "pay").is_empty() { q(&qm, "token") } else { q(&qm, "pay") };
    let r = match q(&qm, "kind") {
        "lend" => {
            let mut a = args(&[("chain", json!(chain)), ("token", json!(pay)), ("protocol", json!(q(&qm, "protocol"))), ("wallet", json!(wallet)), ("amount", json!(amount))]);
            v4_market(&mut a, &qm);
            api_uncounted(&app, "build_lend", a).await
        }
        "vault" => api_uncounted(&app, "build_vault_deposit", args(&[("chain", json!(chain)), ("vault", json!(q(&qm, "vault"))), ("wallet", json!(wallet)), ("amount", json!(amount)), ("payWith", json!(pay))])).await,
        "unlend" | "unvault" | "repay" => take_back(&app, &qm, &wallet, amount).await,
        _ => Err("Unknown deposit.".to_string()),
    };
    match r {
        // Too little in the wallet: say so here, before any wallet popup.
        Ok(r) if r["warnings"][0].as_str().is_some_and(|w| w.starts_with("Not enough")) => reply(StatusCode::BAD_REQUEST, json!({ "error": r["warnings"][0] })),
        // Solana is signed on the sign page, which builds the transaction fresh when the wallet signs.
        Ok(r) if chain == "solana" => match r["signLink"].as_str() {
            Some(l) => reply(StatusCode::OK, json!({ "fallback": l })),
            None => reply(StatusCode::BAD_REQUEST, json!({ "error": r["warning"].as_str().or(r["signLinkWithheld"].as_str()).unwrap_or("The check before signing did not pass.") })),
        },
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

const JS: &str = r##"(function(){var r=document.getElementById('ed');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},busy=false,pay=r.dataset.pay,inp=$('ed-amt'),btn=$('ed-go'),max=$('ed-max'),DO=r.dataset.do||'Deposit',all=false;
function say(t,c){var m=$('ed-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
function go(t,d){btn.textContent=t;btn.disabled=!!d}
function ready(){if(!max){go('Connect wallet',false);return}var v=parseFloat(inp.value);if(!(v>0))go('Enter an amount',true);else if(v>parseFloat(max.dataset.max||'0'))go('Not enough '+pay,true);else go(DO+' '+pay,false)}
function top_(){all=max.dataset.all==='1';inp.value=max.dataset.max;say('');ready()}
inp.addEventListener('input',function(){var v=inp.value.replace(/[^0-9.]/g,'');if(v!==inp.value)inp.value=v;all=false;say('');ready()});
r.addEventListener('click',function(e){var c=e.target.closest('[data-part]');if(c&&!busy){if(c.dataset.part==='all')top_();else{all=false;inp.value=c.dataset.part;say('');ready()}return}var p=e.target.closest('[data-pay]');if(p&&p!==r&&!busy){pay=p.dataset.pay;var all=r.querySelectorAll('.epay button');for(var i=0;i<all.length;i++)all[i].classList.toggle('on',all[i]===p);$('ed-sym').textContent=pay;$('ed-bal').textContent='Balance '+p.dataset.bal;max.dataset.max=p.dataset.max;inp.value='';say('');ready();return}
 if(e.target===max&&!busy)top_()});
btn.addEventListener('click',async function(){if(busy)return;if(!max){var w=$('walletbtn');if(w)w.click();return}busy=true;var done=false;say('');
 try{go('Preparing...',true);var x=await fetch('/earn/build?'+r.dataset.q+'&pay='+encodeURIComponent(pay)+'&amount='+(all?'max':encodeURIComponent(inp.value)),{credentials:'same-origin',cache:'no-store'});var P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){window.__leave(P.fallback);return}
  await window.btbRun(P,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go(DO==='Deposit'?'Deposited':DO==='Repay'?'Repaid':'Withdrawn',true);say(DO==='Withdraw'?'Done. It is in your wallet.':'Done. It will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing more was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)ready()}});ready()})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_deposit_kinds() {
        let aave = json!({ "kind": "lend", "protocol": "Aave V3", "source": "aave", "name": "Aave V3 USDC", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 3.08, "baseApyPct": 3.08, "rewardApyPct": 0, "tvlUsd": 165124708, "steady": true });
        let h = row(&aave);
        for want in ["<b>USDC</b><small>Aave V3, Base</small>", "3.08%", "$165.12M", ">Deposit</a>", "/earn/deposit?kind=lend", "protocol=aave-v3"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!row(&aave).contains("Open app"));
        let fluid = json!({ "kind": "lend", "protocol": "Fluid", "source": "btb", "name": "Fluid USDC", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9, "baseApyPct": 4.9, "rewardApyPct": 2.0, "steady": false });
        let h = row(&fluid);
        assert!(!h.contains("/earn/deposit") && h.contains("Changed a lot lately"));
        let vault = json!({ "kind": "vault", "protocol": "Morpho", "chain": "Base", "chainId": 8453, "token": "USDC", "address": "0xa238dd80c259a72e81d7e4664a9801593f98d1c5", "totalApyPct": 5.0, "baseApyPct": 5.0 });
        assert!(row(&vault).contains("kind=vault") && row(&vault).contains("vault=0xa238"));
        let v4 = json!({ "kind": "lend", "protocol": "Aave V4", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9 });
        assert!(deposit_of(&v4).is_none(), "no market, no deposit");
        let v4 = json!({ "kind": "lend", "protocol": "Aave V4", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9, "market": "0x17905db0e4a3514467539956c084180616ae7b8d", "hub": "0xa4d5947eb727a052bae69c593ffc84247ec9864e" });
        let (_, _, p, at) = deposit_of(&v4).unwrap();
        let mut a = Map::new();
        v4_market(&mut a, &HashMap::from([("protocol".into(), p.to_string()), ("vault".into(), at)]));
        assert_eq!(Value::Object(a), json!({ "market": v4["market"], "hub": v4["hub"] }));
    }

    #[test]
    fn other_apps_get_a_link() {
        let kamino = json!({ "kind": "lend", "protocol": "Kamino", "name": "Main", "chain": "Solana", "token": "USDC", "totalApyPct": 3.0, "tvlUsd": 4e7 });
        assert!(row(&kamino).contains("https://kamino.com/earn/lend") && row(&kamino).contains("Open app"));
        // Its main market is lent into here, with the token's own picture.
        let main = json!({ "kind": "lend", "protocol": "Kamino", "name": "SOL/BTC Market", "chain": "Solana", "token": "USDC", "tokenAddress": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", "canBuild": true, "totalApyPct": 3.0, "tvlUsd": 4e7 });
        assert!(row(&main).contains("/earn/deposit?kind=lend&amp;chain=solana&amp;token=USDC&amp;protocol=kamino") && row(&main).contains("/logo/token/solana/EPjF"), "{}", row(&main));
        assert!(crate::yields::builds(&main) && !crate::yields::builds(&kamino));
        assert!(crate::kamino::builds("kamino-lend:-1:7u3hehxydlhncoerrtycnokbqybwgzls6jsdqgav5pff:d6q6") && !crate::kamino::builds("kamino-lend:-1:vault:7u3hehxydlhncoerrtycnokbqybwgzls6jsdqgav5pff"));
        let pendle = json!({ "kind": "fixed", "protocol": "Pendle", "name": "sUSDe fixed until 2027-03-26", "maturity": "2027-03-26", "chain": "Ethereum", "token": "USDE", "totalApyPct": 9.1, "url": "https://app.pendle.finance/trade/markets/0xabc/swap?chain=ethereum" });
        let h = row(&pendle);
        assert!(h.contains("Fixed rate") && h.contains("Until 26 Mar 2027, Pendle, Ethereum") && h.contains("9.10%") && h.contains("app.pendle.finance") && !h.contains("Deposit"));
        let yearn = json!({ "kind": "vault", "protocol": "Yearn", "name": "Yearn USDC vault", "chain": "Ethereum", "token": "USDC", "totalApyPct": 4.27, "url": "https://yearn.fi/vaults" });
        assert!(row(&yearn).contains("yearn.fi/vaults"));
    }

    #[test]
    fn the_panel_script_covers_both_ways() {
        for want in ["data-part", "'max'", "Withdrawn", "Deposited", "__drDirty"] {
            assert!(JS.contains(want), "missing {want}");
        }
    }

    #[test]
    fn staking_and_filters() {
        let h: String = json!([{ "protocol": "Lido", "token": "stETH", "chain": "Ethereum", "stakingApyPct": 4.02, "avg30dApyPct": 3.9, "tvlUsd": 1e10 }, { "protocol": "Jupiter", "token": "JupSOL", "chain": "Solana", "stakingApyPct": 5.19, "avg30dApyPct": 5.12, "tvlUsd": 2.8e8 }]).as_array().unwrap().iter().map(staking_row).collect();
        assert!(h.contains("/swap?chain=ethereum&amp;from=ETH&amp;to=stETH") && h.contains("4.02%") && h.matches(">Swap<").count() == 1);
        let none = parse_filters(&HashMap::new());
        let f = filters_bar(Ask { token: "USDC", chain: "base", kind: "vault", protocol: "morpho", ..none });
        assert!(f.contains(r#"name="token" value="USDC""#) && f.contains(r#"name="chain" value="base""#) && f.contains(r#"name="protocol" value="morpho""#));
        assert!(!filters_bar(Ask { token: "Staking", ..none }).contains(r#"name="chain""#));
        assert!(!filters_bar(none).contains("tbf on") && !filters_bar(none).contains("tb-reset"), "nothing is filtered by default");
        assert_eq!(none, Ask { token: "", chain: "", kind: "", protocol: "", sort: "tvl", apps: "" });
        // The list of places to deposit here and the button agree.
        for m in [json!({ "kind": "lend", "protocol": "Aave V3", "source": "aave", "chainId": 1 }), json!({ "kind": "lend", "protocol": "Aave V4", "chainId": 8453 }), json!({ "kind": "lend", "protocol": "Aave V4", "chainId": 1, "market": "0x94e7a5dcbe816e498b89ab752661904e2f56c485" }), json!({ "kind": "lend", "protocol": "Aave V4", "chainId": 4217, "market": "0x94e7a5dcbe816e498b89ab752661904e2f56c485" }), json!({ "kind": "vault", "chainId": 1, "address": "0xa238dd80c259a72e81d7e4664a9801593f98d1c5" }), json!({ "kind": "lend", "protocol": "Kamino" })] {
            assert_eq!(crate::yields::builds(&m), deposit_of(&m).is_some(), "{m}");
        }
        assert_eq!(slug("BNB Chain"), "bnb");
        assert_eq!((short_amount("0.006379720094754202"), short_amount("5.000000001"), short_amount("12"), short_amount("")), ("0.00637972".into(), "5".into(), "12".into(), "0".into()));
    }
}
