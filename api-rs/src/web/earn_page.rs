//! The Earn page (`/earn`): every place a token earns (lending on every chain, Morpho and Yearn vaults, savings, Pendle fixed
//! rates, Kamino on Solana) ranked by yield, and liquid staking tokens. Liquidity pools live on the Pools page, not here. A lending or vault row has a Deposit button that opens `/earn/deposit` in the side panel, as Add LP does.
//!
//! Numbers come from `compare_yield` and `staking_rates`; deposits are built by `build_lend` and `build_vault_deposit`.
//! The ranking, the filters and the choice of which rows can be deposited in one tap are all done here, not in the script.

use super::*;

const TOKENS: [&str; 8] = ["USDC", "USDT", "USDe", "DAI", "ETH", "WBTC", "SOL", "Staking"];
const CHAINS: [(&str, &str); 9] = [("", "All chains"), ("ethereum", "Ethereum"), ("base", "Base"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism"), ("bnb", "BNB"), ("polygon", "Polygon"), ("avalanche", "Avalanche"), ("solana", "Solana")];
const KINDS: [(&str, &str); 5] = [("", "All types"), ("lend", "Lending"), ("vault", "Vaults"), ("fixed", "Fixed rate"), ("savings", "Savings")];
const PROTOCOLS: [(&str, &str); 13] = [("", "All protocols"), ("aave", "Aave"), ("morpho", "Morpho"), ("compound", "Compound"), ("fluid", "Fluid"), ("euler", "Euler"), ("spark", "Spark"), ("moonwell", "Moonwell"), ("venus", "Venus"), ("kamino", "Kamino"), ("jupiter", "Jupiter Lend"), ("pendle", "Pendle"), ("yearn", "Yearn")];
const SORTS: [(&str, &str); 3] = [("tvl", "TVL"), ("apy", "Base APY"), ("totalApy", "Total APY")];
const MINS: [(&str, &str); 4] = [("0", "Any TVL"), ("100000", "$100K+"), ("1000000", "$1M+"), ("10000000", "$10M+")];

const PER_PAGE: usize = 50;

const STYLE: &str = r#"<style>.tli.one{margin-left:0}.pc .tli.one+div{margin-left:2px}table.earn .warn{color:var(--amber)}
@media (max-width:820px){table.earn td[data-label=Type]{grid-column:3;grid-row:1;justify-self:end;align-self:start}table.earn td[data-label=Type]::before{display:none!important}}</style>"#;

/// The deposit panel: what goes in, what it earns.
const PANEL_STYLE: &str = r#"<style>.edep{max-width:560px;margin:0 auto;display:grid;gap:16px}.ecard{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:16px;display:grid;gap:12px}.ecard .ehd{display:flex;justify-content:space-between;align-items:center;gap:12px}.ecard .ehd b{font-size:var(--t-head)}.ecard .ehd span{color:var(--mute);font-size:var(--t-foot)}
.ein{border:1px solid var(--line2);border-radius:14px;padding:12px 16px;display:grid;gap:8px}.ein .l{display:flex;justify-content:space-between;gap:8px;font-size:var(--t-foot);color:var(--mute)}.ein .l button{background:none;border:0;padding:0;height:auto!important;min-height:0;color:var(--blue);font:inherit;font-weight:600;cursor:pointer;margin-left:8px}.ein .w{display:flex;align-items:center;gap:12px}.ein .w input{flex:1;min-width:0;background:transparent!important;border:0!important;box-shadow:none!important;padding:0!important;font-size:var(--t-title2);font-weight:600;color:var(--text)}.ein .w b{font-size:var(--t-head)}
.epay{display:grid;grid-auto-flow:column;grid-auto-columns:1fr;gap:8px}.epay button{height:40px;border-radius:12px;border:1.5px solid transparent;background:var(--card2);color:var(--text);font:inherit;font-weight:600;cursor:pointer}.epay button.on{border-color:var(--blue);background:color-mix(in srgb,var(--blue) 12%,transparent)}
.eearn{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}.eearn div{background:var(--card2);border-radius:12px;padding:8px 12px;display:grid;gap:2px}.eearn span{color:var(--mute);font-size:var(--t-cap)}.eearn b{font-size:var(--t-head);font-variant-numeric:tabular-nums}</style>"#;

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
    let chain = m["chainId"].as_i64().map(|c| c.to_string()).unwrap_or_default();
    if chain.is_empty() {
        return None;
    }
    match (s(m, "kind"), s(m, "protocol"), s(m, "source")) {
        ("lend", "Aave V3", "aave") => Some(("lend", chain, "aave-v3", String::new())),
        ("lend", "Aave V4", _) if matches!(chain.as_str(), "1" | "43114") => Some(("lend", chain, "aave-v4", String::new())),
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

/// One row in the same shape as a pool: logo, name, where; rate; size; type; the button.
struct Line<'a> { logo: String, name: &'a str, chain: &'a str, by: &'a str, note: String, apy: f64, avg: Option<f64>, tvl: Option<f64>, kind: &'a str, act: String }

fn line(l: Line) -> String {
    let letter = l.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let img = if l.logo.is_empty() { String::new() } else { format!(r#"<img src="{}" alt="" width="24" height="24" loading="lazy" decoding="async" onerror="this.style.visibility='hidden'">"#, esc(&l.logo)) };
    let chain = cap_first(l.chain);
    format!(
        r#"<tr><td><div class="pc"><span class="pl"><span class="tli one"><em>{}</em>{img}</span></span><div><b>{}</b><div class="muted sub2" style="font-size:var(--t-foot)">{} {} <span class="sep">·</span> {}{}</div></div></div></td><td class="n up">{}</td><td class="n hide">{}</td><td class="n">{}</td><td>{}</td><td class="acts">{}</td></tr>"#,
        esc(&letter), esc(l.name), super::mini(Some(&crate::logos::chain_logo_path(&slug(&chain)))), esc(&chain), esc(l.by), l.note, pc(l.apy),
        l.avg.map(pc).unwrap_or_else(|| "-".into()), l.tvl.map(usd).unwrap_or_else(|| "-".into()), esc(kind_label(l.kind)), l.act
    )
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
    let name = if s(m, "name").is_empty() { s(m, "protocol") } else { s(m, "name") };
    let mut note = String::new();
    if num(&m["rewardApyPct"]) > 0.0 {
        note.push_str(&format!(r#" <span class="sep">·</span> {} is rewards"#, pc(num(&m["rewardApyPct"]))));
    }
    if m["steady"].as_bool() == Some(false) {
        note.push_str(r#" <span class="sep">·</span> <span class="warn">rate moved lately</span>"#);
    }
    let logo = m["chainId"].as_i64().zip(m["tokenAddress"].as_str()).map(|(c, a)| crate::logos::token_logo_path(c, a)).unwrap_or_else(|| known_logo(s(m, "token")));
    let act = match (deposit_href(m), app_url(m)) {
        (Some(h), _) => format!(r#"<a class="btn go" href="{}">Deposit</a>"#, esc(&h)),
        (None, Some(u)) => format!(r#"<a class="btn" href="{}" target="_blank" rel="noopener noreferrer">Open app</a>"#, esc(&u)),
        _ => String::new(),
    };
    line(Line { logo, name, chain: s(m, "chain"), by: s(m, "protocol"), note, apy: num(&m["totalApyPct"]), avg: m["apy30dPct"].as_f64(), tvl: m["tvlUsd"].as_f64(), kind: s(m, "kind"), act })
}

/// A staking token from `staking_rates`, with a swap link on EVM chains.
fn staking_row(x: &Value) -> String {
    let chain = s(x, "chain");
    let act = if chain.eq_ignore_ascii_case("solana") { String::new() } else { format!(r#"<a class="btn go" href="/swap?chain={}&amp;from={}&amp;to={}">Get {}</a>"#, if chain == "Hyperliquid L1" { "hyperevm".into() } else { esc(&urlenc(&slug(chain))) }, if chain == "Hyperliquid L1" { "HYPE" } else { "ETH" }, esc(&urlenc(s(x, "token"))), esc(s(x, "token"))) };
    line(Line { logo: String::new(), name: s(x, "token"), chain, by: s(x, "protocol"), note: String::new(), apy: num(&x["stakingApyPct"]), avg: x["avg30dApyPct"].as_f64(), tvl: x["tvlUsd"].as_f64(), kind: "stake", act })
}

/// The panel and table around the rows, as on the Pools page.
fn table(rows: &str, count: usize, span: &str) -> String {
    format!(r#"<section class="panel"><div class="ph"><h2>{} places to earn</h2><span class="muted" style="font-size:var(--t-foot)">{span}live rates</span></div><div class="scroll"><table class="pools earn"><thead><tr><th>Market</th><th class="n">APY</th><th class="n hide">30 day</th><th class="n">TVL</th><th>Type</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, thousands(count as u64))
}

fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(v, l)| ((*v).to_string(), (*l).to_string())).collect()
}

fn filters_bar(token: &str, chain: &str, kind: &str, protocol: &str, sort: &str, min: &str, steady: bool) -> String {
    let pick = |name, title, cur, none, opts, logos| ui::Pick { name, title, cur, none, opts, logos };
    let tokens: Vec<(String, String)> = std::iter::once((String::new(), "All tokens".to_string())).chain(TOKENS.iter().map(|t| (t.to_string(), t.to_string()))).collect();
    let logos: Vec<String> = CHAINS.iter().map(|c| if c.0.is_empty() { String::new() } else { crate::logos::chain_logo_path(c.0) }).collect();
    let (chains, kinds, protocols, sorts, mins) = (opts(&CHAINS), opts(&KINDS), opts(&PROTOCOLS), opts(&SORTS), opts(&MINS));
    let mut filters = vec![pick("token", "Token", token, "", &tokens, &[])];
    if token != "Staking" {
        filters.extend([pick("chain", "Chain", chain, CHAINS[0].0, &chains, &logos), pick("kind", "Type", kind, KINDS[0].0, &kinds, &[]), pick("protocol", "Protocol", protocol, PROTOCOLS[0].0, &protocols, &[]), pick("min", "TVL", min, MINS[0].0, &mins, &[])]);
    }
    let bar = ui::Bar {
        action: "/earn",
        filters,
        toggles: if token == "Staking" { vec![] } else { vec![("steady", "Steady", steady)] },
        settings: if token == "Staking" { vec![] } else { vec![pick("sort", "Sort", sort, SORTS[0].0, &sorts, &[])] },
        ..Default::default()
    };
    bar.html()
}

fn page_of(qm: &HashMap<String, String>) -> usize {
    q(qm, "page").parse().unwrap_or(1).clamp(1, 1000)
}

fn parse_filters(qm: &HashMap<String, String>) -> (&'static str, &'static str, &'static str, &'static str, &'static str, &'static str, bool) {
    let token = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(q(qm, "token"))).copied().unwrap_or("");
    let chain = CHAINS.iter().map(|c| c.0).find(|c| *c == q(qm, "chain")).unwrap_or("");
    let kind = KINDS.iter().map(|k| k.0).find(|k| *k == q(qm, "kind")).unwrap_or("");
    let protocol = PROTOCOLS.iter().map(|p| p.0).find(|p| *p == q(qm, "protocol")).unwrap_or("");
    let sort = SORTS.iter().map(|s| s.0).find(|s| *s == q(qm, "sort")).unwrap_or("tvl");
    let min = MINS.iter().map(|m| m.0).find(|m| *m == q(qm, "min")).unwrap_or("0");
    let steady = q(qm, "steady") == "1";
    (token, chain, kind, protocol, sort, min, steady)
}

async fn build_rows(app: &App, token: &str, chain: &str, kind: &str, protocol: &str, sort: &str, min: &str, steady: bool, page: usize) -> (String, Option<(f64, String, String, String)>, usize) {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String, Option<(f64, String, String, String)>, usize)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    let min_tvl: f64 = min.parse().unwrap_or(0.0);
    let ck = format!("{token}|{chain}|{kind}|{protocol}|{sort}|{min}|{steady}|{page}");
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
                table(&list.iter().map(staking_row).collect::<String>(), count, "")
            }
            Err(e) => note(&e, true),
        }
    } else {
        let ask = |sort: &str, tvl: f64, limit: usize, skip: usize| {
            let kinds = if kind.is_empty() { json!(["lend", "vault", "savings", "fixed"]) } else { json!([kind]) };
            let mut a = args(&[("token", json!(if token.is_empty() { "all" } else { token })), ("chain", json!(chain)), ("limit", json!(limit)), ("offset", json!(skip)), ("minTvlUsd", json!(tvl)), ("sortBy", json!(sort)), ("kinds", kinds)]);
            if !protocol.is_empty() {
                a.insert("protocol".into(), json!(protocol));
            }
            if steady {
                a.insert("stableOnly".into(), json!(true));
            }
            api(app, "compare_yield", a)
        };
        let from = (page - 1) * PER_PAGE;
        // The best rate named in the title comes from markets of real size, whatever the list is sorted by.
        let (list, top) = futures::join!(ask(sort, min_tvl, PER_PAGE, from), ask("apy", min_tvl.max(1_000_000.0), 1, 0));
        best = top.ok().and_then(|v| v["markets"].get(0).cloned()).map(|m| (num(&m["totalApyPct"]).max(num(&m["baseApyPct"])), s(&m, "protocol").to_string(), s(&m, "chain").to_string(), usd(num(&m["tvlUsd"]))));
        match list {
            Err(e) => note(&e, true),
            Ok(v) => {
                let items = v["markets"].as_array().cloned().unwrap_or_default();
                count = v["matches"].as_u64().unwrap_or(0) as usize;
                if items.is_empty() {
                    table(r#"<tr><td colspan="6" class="muted">Nothing matches. Try fewer filters.</td></tr>"#, count, "")
                } else {
                    table(&items.iter().map(row).collect::<String>(), count, &format!("{} to {} · ", from + 1, from + items.len()))
                }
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

async fn render_earn_page(app: &App, token: &'static str, chain: &'static str, kind: &'static str, protocol: &'static str, sort: &'static str, min: &'static str, steady: bool, page: usize, canon_override: Option<&str>) -> Response {
    let (rows_html, best, count) = build_rows(app, token, chain, kind, protocol, sort, min, steady, page).await;
    let is_staking = token == "Staking";
    let named = if token.is_empty() { "Crypto" } else { token };
    let (title_s, desc_s, h1_s, summary_s) = match &best {
        Some((apy, proto, ch, tvl)) if is_staking => (
            format!("Best Crypto Staking Yields Today (Up to {} APY)", pc(*apy)),
            format!("Live crypto liquid staking yields across {count} protocols. Top staking rate today is {} on {proto} ({ch}, {tvl} TVL). Compare ETH, SOL, and multi-chain staking on BTB.", pc(*apy)),
            "Best crypto staking yields today".to_string(),
            format!("Top live staking rate today is {} on {} ({}, {} TVL) across {} tracked staking options.", pc(*apy), esc(proto), esc(ch), esc(tvl), count),
        ),
        Some((apy, proto, ch, tvl)) => (
            format!("Best Place to Earn {named} Yield Today (Up to {} APY)", pc(*apy)),
            format!("Compare {count} live {named} DeFi yields across Aave, Morpho, Compound, Pendle, Euler, and Kamino. Top live {named} rate today is {} on {proto} ({ch}, {tvl} TVL). Deposit directly on BTB.", pc(*apy)),
            format!("Best place to earn {named} yield today"),
            format!("Top live {named} yield today is {} on {} ({}, {} TVL). Compare {} live lending, vault, fixed-rate, and savings rates here and deposit in one click.", pc(*apy), esc(proto), esc(ch), esc(tvl), count),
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
    let mut pg = Page::new(&title_s, "earn", None);
    pg.desc = Some(&desc_s);
    if let Some(c) = canon_override {
        pg.canonical = Some(c);
    }
    pg.tools.extend(["compare_yield", "staking_rates", "build_lend", "build_vault_deposit"]);
    let ask_q = if is_staking { "What are the safest crypto staking yields today?".to_string() } else { format!("What is the best place to earn {named} yield today?") };
    let pages = if is_staking { 1 } else { count.div_ceil(PER_PAGE) };
    let link = |p: usize, label: &str| format!(r#"<a class="btn" href="/earn?{}">{label}</a>"#, esc(&super::qs(&[("token", token.into()), ("chain", chain.into()), ("kind", kind.into()), ("protocol", protocol.into()), ("sort", sort.into()), ("min", min.into()), ("steady", if steady { "1".into() } else { String::new() }), ("page", p.to_string())])));
    let pager = if pages > 1 { format!(r#"<div class="pager">{}<span class="muted">Page {page} of {pages}</span>{}</div>"#, if page > 1 { link(page - 1, "Previous") } else { String::new() }, if page < pages { link(page + 1, "Next") } else { String::new() }) } else { String::new() };
    let others: String = TOKENS.iter().filter(|t| **t != token).map(|t| format!(r#"<a href="/earn/{}">{t}</a>"#, t.to_lowercase())).collect::<Vec<_>>().join(" · ");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{}</script><section class="bar"><h1 class="sr">{}</h1>{}</section>{rows_html}{pager}<p class="muted" style="font-size:var(--t-foot);max-width:90ch">{summary_s} Rates move all the time; "rate moved lately" marks one that changed a lot. Also: {others} · <a href="/pools">Liquidity pools</a> · <a href="/ask?q={}">Ask BTB</a></p>"#,
        faq_ld.to_string().replace('<', "\\u003c"),
        esc(&h1_s),
        filters_bar(token, chain, kind, protocol, sort, min, steady),
        urlenc(&ask_q),
    );
    ok(pg.render(&body), "public, max-age=60")
}

/// `/earn`: server-rendered live yields (instant for humans, Google, Gemini, ChatGPT, and Perplexity).
pub async fn earn(State(app): State<App>, Query(qm): Q) -> Response {
    let (token, chain, kind, protocol, sort, min, steady) = parse_filters(&qm);
    let canon = if token.is_empty() { "/earn".to_string() } else { format!("/earn/{}", token.to_lowercase()) };
    render_earn_page(&app, token, chain, kind, protocol, sort, min, steady, page_of(&qm), Some(&canon)).await
}

/// `/earn/{asset}`: dedicated SEO & AI-search landing page (e.g. `/earn/usdc`, `/earn/eth`, `/earn/staking`).
pub async fn earn_asset(State(app): State<App>, Path(asset): Path<String>, Query(qm): Q) -> Response {
    let Some(token) = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(&asset)).copied() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (_, chain, kind, protocol, sort, min, steady) = parse_filters(&qm);
    let canon = format!("/earn/{}", token.to_lowercase());
    render_earn_page(&app, token, chain, kind, protocol, sort, min, steady, page_of(&qm), Some(&canon)).await
}

/// `/earn/data`: the ranked rows as a fragment (cached 60s per filter combo).
pub async fn data(State(app): State<App>, Query(qm): Q) -> Response {
    let (token, chain, kind, protocol, sort, min, steady) = parse_filters(&qm);
    super::swap_page::fragment(build_rows(&app, token, chain, kind, protocol, sort, min, steady, page_of(&qm)).await.0)
}

/// `/earn/deposit?kind=&chain=&token=&protocol=&vault=`: one market's deposit, opened in the side panel. The rate, the
/// balances and what can be spent are read by the server.
pub async fn deposit(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Deposit", "earn", None);
    pg.noindex = true;
    pg.tools.extend(["compare_yield", "build_lend", "build_vault_deposit"]);
    let (kind, chain, token) = (q(&qm, "kind"), q(&qm, "chain"), q(&qm, "token"));
    let missing = |pg: &Page| (StatusCode::NOT_FOUND, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], pg.render(&format!(r#"<section class="bar"><h1>Market not found</h1></section>{}<a class="btn" href="/earn">All rates</a>"#, note("This market is not in the live list right now.", true)))).into_response();
    let Some(id) = chain.parse::<i64>().ok().filter(|_| matches!(kind, "lend" | "vault")) else { return missing(&pg) };
    let kinds = if kind == "lend" { json!(["lend"]) } else { json!(["vault", "savings"]) };
    let same = |m: &&Value| deposit_of(m).is_some_and(|(k, c, p, v)| k == kind && c == chain && p == q(&qm, "protocol") && v.eq_ignore_ascii_case(q(&qm, "vault")) && s(m, "token").eq_ignore_ascii_case(token));
    let mut found = None;
    for skip in [0, 50, 100, 150] {
        let r = api_uncounted(&app, "compare_yield", args(&[("token", json!(token)), ("chain", json!(chain)), ("limit", json!(50)), ("offset", json!(skip)), ("sortBy", json!("tvl")), ("minTvlUsd", json!(0)), ("kinds", kinds.clone())])).await;
        let l = r.ok().and_then(|v| v["markets"].as_array().cloned()).unwrap_or_default();
        found = l.iter().find(same).cloned();
        if found.is_some() || l.len() < 50 {
            break;
        }
    }
    let Some(m) = found else { return missing(&pg) };
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let mut pay = match (&wallet, m["tokenAddress"].as_str()) {
        (Some(w), Some(a)) => crate::builders::payable(&app.http, id, a, s(&m, "token"), w).await,
        _ => vec![],
    };
    // Aave V4 takes the token only.
    if q(&qm, "protocol") == "aave-v4" {
        pay.retain(|p| p.0 == s(&m, "token"));
    }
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
    let earn: String = [100.0, 1_000.0, 10_000.0].iter().map(|x| format!("<div><span>{} a year</span><b>{}</b></div>", usd(*x), super::portfolio_page::dollars(x * apy / 100.0))).collect();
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
    pg.tools.extend(["build_withdraw", "build_vault_withdraw"]);
    let fail = |pg: &Page, m: &str| bad(pg.render(&format!(r#"<section class="bar"><h1>Withdraw</h1></section>{}<a class="btn" href="/portfolio">Portfolio</a>"#, note(m, true))));
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return fail(&pg, "Connect your wallet first.") };
    let r = match take_back(&app, &qm, &wallet, "max").await {
        Ok(r) => r,
        Err(e) => return fail(&pg, &e),
    };
    let (p, sym) = (&r["position"], s(&r["token"], "symbol"));
    let have = p["suppliedNow"].as_str().or(p["worthNow"].as_str()).unwrap_or("0");
    let now = p["withdrawableNow"].as_str().filter(|x| x.parse::<f64>().is_ok()).unwrap_or(have);
    let name = if s(&r, "vaultName").is_empty() { format!("{sym} on Aave") } else { s(&r, "vaultName").to_string() };
    let query = format!("kind={}&chain={}&token={}&vault={}", urlenc(q(&qm, "kind")), urlenc(q(&qm, "chain")), urlenc(q(&qm, "token")), urlenc(q(&qm, "vault")));
    let amount = |x: &str| x.parse::<f64>().unwrap_or(0.0);
    // All of it can leave: "All" then takes the interest of the last seconds too.
    let whole = amount(now) >= amount(have);
    let parts: String = [25u32, 50, 75].iter().map(|c| format!(r#"<button type="button" data-part="{}">{c}%</button>"#, esc(&short_amount(&format!("{:.8}", amount(now) * *c as f64 / 100.0))))).collect();
    let warn: String = r["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).map(|w| note(w, false)).collect();
    let body = format!(
        r#"{}{PANEL_STYLE}<section class="bar"><h1 style="margin:0;font-size:var(--t-title2)">{}</h1><p class="muted" style="margin:4px 0 0">You have {} {}</p></section>
<div class="edep" id="ed" data-q="{}" data-pay="{}" data-do="Withdraw"><section class="ecard"><div class="ehd"><b>Withdraw</b></div><div class="ein"><div class="l"><label for="ed-amt">Amount</label><span><i id="ed-bal" style="font-style:normal">Available {}</i><button type="button" id="ed-max" data-max="{}" data-all="{}">Max</button></span></div><div class="w"><input id="ed-amt" inputmode="decimal" autocomplete="off" placeholder="0"><b id="ed-sym">{}</b></div></div>
<div class="epay">{parts}<button type="button" data-part="all">All</button></div>
<button type="button" id="ed-go" class="btn go" style="height:52px;width:100%" disabled>Enter an amount</button><div id="ed-msg" class="swmsg" role="status" aria-live="polite"></div></section>{warn}</div>"#,
        super::swap_page::STYLE, esc(&name), esc(&short_amount(have)), esc(sym), esc(&query), esc(sym), esc(&short_amount(now)), esc(now), if whole { "1" } else { "" }, esc(sym)
    );
    pg.extra_js = Some(JS);
    ok(pg.render(&body), "no-store")
}

/// The withdrawal of a lent token or a vault share, built for the wallet.
async fn take_back(app: &App, qm: &HashMap<String, String>, wallet: &str, amount: &str) -> Result<Value, String> {
    let base = [("chain", json!(q(qm, "chain"))), ("wallet", json!(wallet)), ("amount", json!(amount))];
    let mut a = args(&base);
    if q(qm, "kind") == "unlend" {
        a.insert("token".into(), json!(q(qm, "token")));
        api_uncounted(app, "build_withdraw", a).await
    } else {
        a.insert("vault".into(), json!(q(qm, "vault")));
        api_uncounted(app, "build_vault_withdraw", a).await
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
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    let amount = q(&qm, "amount");
    if !super::swap_page::valid_amount(amount) && amount != "max" {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let chain = q(&qm, "chain");
    let pay = if q(&qm, "pay").is_empty() { q(&qm, "token") } else { q(&qm, "pay") };
    let r = match q(&qm, "kind") {
        "lend" => api_uncounted(&app, "build_lend", args(&[("chain", json!(chain)), ("token", json!(pay)), ("protocol", json!(q(&qm, "protocol"))), ("wallet", json!(wallet)), ("amount", json!(amount))])).await,
        "vault" => api_uncounted(&app, "build_vault_deposit", args(&[("chain", json!(chain)), ("vault", json!(q(&qm, "vault"))), ("wallet", json!(wallet)), ("amount", json!(amount)), ("payWith", json!(pay))])).await,
        "unlend" | "unvault" => take_back(&app, &qm, &wallet, amount).await,
        _ => Err("Unknown deposit.".to_string()),
    };
    match r {
        // Too little in the wallet: say so here, before any wallet popup.
        Ok(r) if r["warnings"][0].as_str().is_some_and(|w| w.starts_with("Not enough")) => reply(StatusCode::BAD_REQUEST, json!({ "error": r["warnings"][0] })),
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
  if(P.fallback){window.parent.location.href=P.fallback;return}
  await window.btbRun(P,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go(DO==='Deposit'?'Deposited':'Withdrawn',true);say(DO==='Deposit'?'Done. It will show in Portfolio.':'Done. It is in your wallet.','ok');fetch('/swap/done',{credentials:'same-origin'})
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
        for want in ["Aave V3 USDC", "3.08%", "$165.12M", ">Deposit</a>", "/earn/deposit?kind=lend", "protocol=aave-v3"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!row(&aave).contains("Open app"));
        let fluid = json!({ "kind": "lend", "protocol": "Fluid", "source": "btb", "name": "Fluid USDC", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9, "baseApyPct": 4.9, "rewardApyPct": 2.0, "steady": false });
        let h = row(&fluid);
        assert!(!h.contains("/earn/deposit") && h.contains("rate moved lately") && h.contains("rewards"));
        let vault = json!({ "kind": "vault", "protocol": "Morpho", "chain": "Base", "chainId": 8453, "token": "USDC", "address": "0xa238dd80c259a72e81d7e4664a9801593f98d1c5", "totalApyPct": 5.0, "baseApyPct": 5.0 });
        assert!(row(&vault).contains("kind=vault") && row(&vault).contains("vault=0xa238"));
        let v4 = json!({ "kind": "lend", "protocol": "Aave V4", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9 });
        assert!(deposit_of(&v4).is_none());
    }

    #[test]
    fn other_apps_get_a_link() {
        let kamino = json!({ "kind": "lend", "protocol": "Kamino", "name": "Main", "chain": "Solana", "token": "USDC", "totalApyPct": 3.0, "tvlUsd": 4e7 });
        assert!(row(&kamino).contains("https://kamino.com/earn/lend") && row(&kamino).contains("Open app"));
        let pendle = json!({ "kind": "fixed", "protocol": "Pendle", "name": "sUSDe fixed until 2027-03-26", "chain": "Ethereum", "token": "USDE", "totalApyPct": 9.1, "url": "https://app.pendle.finance/trade/markets/0xabc/swap?chain=ethereum" });
        let h = row(&pendle);
        assert!(h.contains("Fixed rate") && h.contains("9.10%") && h.contains("app.pendle.finance") && !h.contains("Deposit"));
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
        assert!(h.contains("/swap?chain=ethereum&amp;from=ETH&amp;to=stETH") && h.contains("4.02%") && h.matches("Get ").count() == 1);
        let f = filters_bar("USDC", "base", "vault", "morpho", "tvl", "1000000", true);
        assert!(f.contains(r#"name="token" value="USDC""#) && f.contains(r#"name="chain" value="base""#) && f.contains(r#"name="protocol" value="morpho""#) && f.contains("checked"));
        assert!(!filters_bar("Staking", "", "", "", "apy", "100000", false).contains(r#"name="chain""#));
        let all = filters_bar("", "", "", "", "tvl", "0", false);
        assert!(!all.contains("tbf on") && !all.contains("tb-reset"), "nothing is filtered by default");
        assert_eq!(parse_filters(&HashMap::new()), ("", "", "", "", "tvl", "0", false));
        assert_eq!(slug("BNB Chain"), "bnb");
        assert_eq!((short_amount("0.006379720094754202"), short_amount("5.000000001"), short_amount("12"), short_amount("")), ("0.00637972".into(), "5".into(), "12".into(), "0".into()));
    }
}
