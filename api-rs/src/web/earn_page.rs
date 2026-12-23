//! The Earn page (`/earn`): every place a token earns (lending on every chain, Morpho and Yearn vaults, savings, Pendle fixed
//! rates, Kamino on Solana) ranked by yield, and liquid staking tokens. Liquidity pools live on the Pools page, not here. A lending or vault row has a Deposit button that builds the steps and sends them to your own wallet.
//!
//! Numbers come from `compare_yield` and `staking_rates`; deposits are built by `build_lend` and `build_vault_deposit`.
//! The ranking, the filters and the choice of which rows can be deposited in one tap are all done here, not in the script.

use super::*;

const TOKENS: [&str; 8] = ["USDC", "USDT", "USDe", "DAI", "ETH", "WBTC", "SOL", "Staking"];
const CHAINS: [(&str, &str); 9] = [("", "All chains"), ("ethereum", "Ethereum"), ("base", "Base"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism"), ("bnb", "BNB"), ("polygon", "Polygon"), ("avalanche", "Avalanche"), ("solana", "Solana")];
const KINDS: [(&str, &str); 5] = [("", "All types"), ("lend", "Lending"), ("vault", "Vaults"), ("fixed", "Fixed rate"), ("savings", "Savings")];
const PROTOCOLS: [(&str, &str); 13] = [("", "All protocols"), ("aave", "Aave"), ("morpho", "Morpho"), ("compound", "Compound"), ("fluid", "Fluid"), ("euler", "Euler"), ("spark", "Spark"), ("moonwell", "Moonwell"), ("venus", "Venus"), ("kamino", "Kamino"), ("jupiter", "Jupiter Lend"), ("pendle", "Pendle"), ("yearn", "Yearn")];
const SORTS: [(&str, &str); 3] = [("apy", "Base APY"), ("totalApy", "Total APY"), ("tvl", "TVL")];
const MINS: [(&str, &str); 4] = [("100000", "$100K+"), ("1000000", "$1M+"), ("10000000", "$10M+"), ("0", "Any")];

const STYLE: &str = r#"<style>
.erow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:10px 14px;border-bottom:1px solid var(--line);align-items:baseline}.erow:last-child{border-bottom:0}
.erow .a{font-weight:600;overflow-wrap:anywhere}.erow .v{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600;color:var(--text)}.erow .b{color:var(--mute);font-size:var(--t-foot);overflow-wrap:anywhere}.erow .c{text-align:right;color:var(--mute);font-size:var(--t-foot)}
.erow .act{grid-column:1/-1;display:flex;gap:8px;margin-top:8px}.erow .act .btn{height:36px;flex:1}.erow .dep{grid-column:1/-1;display:none;gap:8px;margin-top:8px}.erow.open .dep{display:flex}.erow.open .act{display:none}.erow .dep input{flex:1;min-width:0;height:40px;border-radius:10px;border:1px solid var(--line2);background:var(--card2);color:var(--text);padding:0 12px;font-size:var(--t-head)}.erow .dep .btn{height:40px}
.esec{display:flex;align-items:baseline;gap:10px;flex-wrap:wrap;margin:14px 4px 6px}.esec b{font-size:var(--t-head)}.esec .muted{font-size:var(--t-foot)}.erow .warn{color:var(--amber)}.emsg{margin:10px 2px;min-height:18px}
@media (max-width:640px){.erows{border-radius:0!important;border-left:0!important;border-right:0!important;margin-left:-6px;margin-right:-6px}}
</style>"#;

/// At most `n` rows per protocol (and chain), best first, so one protocol with many markets does not hide the others.
fn per_protocol(rows: Vec<Value>, n: usize) -> Vec<Value> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    rows.into_iter().filter(|m| { let c = seen.entry(format!("{}|{}", s(m, "protocol"), s(m, "chain"))).or_insert(0); *c += 1; *c <= n }).collect()
}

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

/// Every market except liquidity pools (those are on the Pools page), best yield first as the tool ranks them.
fn ordered(markets: &Value) -> Vec<Value> {
    markets.as_array().cloned().unwrap_or_default().into_iter().filter(|m| s(m, "kind") != "lp").collect()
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

fn row(m: &Value, wallet: bool) -> String {
    let kind = s(m, "kind");
    let apy = num(&m["totalApyPct"]);
    let name = if s(m, "name").is_empty() { s(m, "protocol") } else { s(m, "name") };
    let reward = if num(&m["rewardApyPct"]) > 0.0 { format!(" · {} base + {} rewards", pc(num(&m["baseApyPct"])), pc(num(&m["rewardApyPct"]))) } else { String::new() };
    let steady = if m["steady"].as_bool() == Some(false) { r#" · <span class="warn">rate moved lately</span>"# } else { "" };
    let tvl = m["tvlUsd"].as_f64().map(|t| format!(" · TVL {}", usd(t))).unwrap_or_default();
    let kind_label = match kind { "lend" => "Lending", "vault" => "Vault", "savings" => "Savings", "fixed" => "Fixed rate", other => other };
    let mut h = format!(
        r#"<div class="erow"><div class="a">{}</div><div class="v">{}</div><div class="b">{} · {} · {}{}{}{}</div><div class="c"></div>"#,
        esc(name), pc(apy), esc(s(m, "protocol")), esc(kind_label), esc(&cap_first(s(m, "chain"))), esc(&tvl), esc(&reward), steady
    );
    if let Some((k, chain, protocol, vault)) = deposit_of(m) {
        let token = s(m, "token");
        let q = format!("kind={k}&chain={}&token={}&protocol={protocol}&vault={}", urlenc(&chain), urlenc(token), urlenc(&vault));
        if wallet {
            h.push_str(&format!(r#"<div class="act"><button type="button" class="btn go" data-open="1">Deposit {}</button></div><div class="dep"><input inputmode="decimal" placeholder="Amount" autocomplete="off"><button type="button" class="btn" data-max="1">Max</button><button type="button" class="btn go" data-q="{}">Deposit</button></div>"#, esc(token), esc(&q)));
        } else {
            h.push_str(&format!(r#"<div class="act">{}</div>"#, super::swap_page::connect_button("Connect wallet to deposit")));
        }
    } else if let Some(url) = app_url(m) {
        h.push_str(&format!(r#"<div class="act"><a class="btn" href="{}" target="_blank" rel="noopener noreferrer">Open {}</a></div>"#, esc(&url), esc(s(m, "protocol"))));
    }
    h.push_str("</div>");
    h
}

/// The staking tokens from `staking_rates`, each with a swap link on EVM chains.
fn staking_rows(v: &Value) -> String {
    let list = v["staking"].as_array().cloned().unwrap_or_default();
    let rows: String = list.iter().map(|x| {
        let chain = s(x, "chain");
        let evm = !chain.eq_ignore_ascii_case("solana");
        let act = if evm { format!(r#"<div class="act"><a class="btn go" href="/swap?chain={}&amp;from=ETH&amp;to={}">Get {}</a></div>"#, esc(&urlenc(&slug(chain))), esc(&urlenc(s(x, "token"))), esc(s(x, "token"))) } else { String::new() };
        format!(
            r#"<div class="erow"><div class="a">{} <span class="muted">{}</span></div><div class="v">{}</div><div class="b">{} · 30 day {} · TVL {}</div><div class="c"></div>{act}</div>"#,
            esc(s(x, "token")), esc(s(x, "protocol")), pc(num(&x["stakingApyPct"])), esc(chain), pc(num(&x["avg30dApyPct"])), usd(num(&x["tvlUsd"]))
        )
    }).collect();
    rows
}

fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(v, l)| ((*v).to_string(), (*l).to_string())).collect()
}

fn filters_bar(token: &str, chain: &str, kind: &str, protocol: &str, sort: &str, min: &str, steady: bool) -> String {
    let pills: String = TOKENS
        .iter()
        .map(|t| {
            let href = format!("/earn/{}", t.to_lowercase());
            format!(r#"<a class="{}" href="{href}">{t}</a>"#, if t.eq_ignore_ascii_case(token) { "on" } else { "" })
        })
        .collect();
    let pick = |name, title, cur, none, opts| ui::Pick { name, title, cur, none, opts, logos: &[] };
    let token = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(token)).copied().unwrap_or(token);
    // The token is chosen with the pills above; the filters keep it.
    let extra = format!(r#"<input type="hidden" name="token" value="{}">"#, esc(token));
    let (chains, kinds, protocols, sorts, mins) = (opts(&CHAINS), opts(&KINDS), opts(&PROTOCOLS), opts(&SORTS), opts(&MINS));
    let bar = if token.eq_ignore_ascii_case("staking") {
        ui::Bar::default()
    } else {
        ui::Bar {
            action: "/earn",
            extra,
            filters: vec![pick("chain", "Chain", chain, CHAINS[0].0, &chains), pick("kind", "Type", kind, KINDS[0].0, &kinds), pick("protocol", "Protocol", protocol, PROTOCOLS[0].0, &protocols), pick("min", "TVL", min, MINS[0].0, &mins)],
            toggles: vec![("steady", "Steady", steady)],
            settings: vec![pick("sort", "Sort", sort, SORTS[0].0, &sorts)],
            ..Default::default()
        }
    };
    format!(r#"<section class="bar"><div class="picks">{pills}</div>{}</section>"#, if bar.action.is_empty() { String::new() } else { bar.html() })
}

fn parse_filters(qm: &HashMap<String, String>) -> (&'static str, &'static str, &'static str, &'static str, &'static str, &'static str, bool) {
    let token = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(q(qm, "token"))).copied().unwrap_or("USDC");
    let chain = CHAINS.iter().map(|c| c.0).find(|c| *c == q(qm, "chain")).unwrap_or("");
    let kind = KINDS.iter().map(|k| k.0).find(|k| *k == q(qm, "kind")).unwrap_or("");
    let protocol = PROTOCOLS.iter().map(|p| p.0).find(|p| *p == q(qm, "protocol")).unwrap_or("");
    let sort = SORTS.iter().map(|s| s.0).find(|s| *s == q(qm, "sort")).unwrap_or("apy");
    let min = MINS.iter().map(|m| m.0).find(|m| *m == q(qm, "min")).unwrap_or("100000");
    let steady = q(qm, "steady") == "1";
    (token, chain, kind, protocol, sort, min, steady)
}

async fn build_rows(app: &App, token: &str, chain: &str, kind: &str, protocol: &str, sort: &str, min: &str, steady: bool, wallet: bool) -> (String, Option<(f64, String, String, String)>, usize) {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String, Option<(f64, String, String, String)>, usize)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    let min_tvl: f64 = min.parse().unwrap_or(100_000.0);
    let ck = format!("{token}|{chain}|{kind}|{protocol}|{sort}|{min}|{steady}|{wallet}");
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&ck).filter(|(t, _, _, _)| t.elapsed().as_secs() < 60).map(|(_, s, top, n)| (s.clone(), top.clone(), *n))) {
        return hit;
    }
    let mut best: Option<(f64, String, String, String)> = None;
    let mut count = 0usize;
    let html = if token == "Staking" {
        match api(app, "staking_rates", Map::new()).await {
            Ok(v) => {
                let list = v["rates"].as_array().cloned().unwrap_or_default();
                count = list.len();
                for x in &list {
                    let apy = num(&x["stakingApyPct"]);
                    if best.as_ref().map(|b| apy > b.0).unwrap_or(true) {
                        best = Some((apy, format!("{} {}", s(x, "token"), s(x, "protocol")), s(x, "chain").to_string(), usd(num(&x["tvlUsd"]))));
                    }
                }
                format!(r#"<div class="rows erows">{}</div>"#, staking_rows(&v))
            }
            Err(e) => note(&e, true),
        }
    } else {
        let ask = |k: &str, limit: u32| {
            let mut a = args(&[("token", json!(token)), ("chain", json!(chain)), ("limit", json!(limit)), ("minTvlUsd", json!(min_tvl)), ("sortBy", json!(sort)), ("kinds", json!([k]))]);
            if !protocol.is_empty() {
                a.insert("protocol".into(), json!(protocol));
            }
            if steady {
                a.insert("stableOnly".into(), json!(true));
            }
            api(app, "compare_yield", a)
        };
        let mut out = String::new();
        let mut failed: Option<String> = None;
        let per_cap = |default_cap: usize| if !protocol.is_empty() || !kind.is_empty() { 25 } else { default_cap };
        let mut render_sec = |out: &mut String, failed: &mut Option<String>, title: &str, sub: &str, per: usize, r: Result<Value, String>| match r {
            Ok(v) => {
                let items = per_protocol(ordered(&v["markets"]), per);
                count += items.len();
                for m in &items {
                    let apy = num(&m["totalApyPct"]).max(num(&m["baseApyPct"]));
                    if best.as_ref().map(|b| apy > b.0).unwrap_or(true) {
                        best = Some((apy, s(m, "protocol").to_string(), s(m, "chain").to_string(), usd(num(&m["tvlUsd"]))));
                    }
                }
                let rows: String = items.iter().map(|m| row(m, wallet)).collect();
                if !rows.is_empty() {
                    out.push_str(&format!(r#"<div class="esec"><b>{title}</b><span class="muted">{sub}</span></div><div class="rows erows">{rows}</div>"#));
                }
            }
            Err(e) => *failed = Some(e),
        };
        match kind {
            "lend" => render_sec(&mut out, &mut failed, "Lending", "Money markets: Aave, Compound, Spark, Fluid, Euler, Moonwell, Venus, Kamino and more", per_cap(3), ask("lend", 50).await),
            "vault" => render_sec(&mut out, &mut failed, "Vaults", "Morpho and Yearn vaults", per_cap(6), ask("vault", 50).await),
            "fixed" => render_sec(&mut out, &mut failed, "Fixed rate", "Pendle: the rate is locked if held to maturity", per_cap(6), ask("fixed", 25).await),
            "savings" => render_sec(&mut out, &mut failed, "Savings", "Savings rates", per_cap(6), ask("savings", 25).await),
            _ => {
                let (lend, vault, savings, fixed) = futures::join!(ask("lend", 50), ask("vault", 50), ask("savings", 10), ask("fixed", 10));
                for (title, sub, per, r) in [
                    ("Lending", "Money markets: Aave, Compound, Spark, Fluid, Euler, Moonwell, Venus, Kamino and more", per_cap(3), lend),
                    ("Vaults", "Morpho and Yearn vaults", per_cap(6), vault),
                    ("Fixed rate", "Pendle: the rate is locked if held to maturity", per_cap(6), fixed),
                    ("Savings", "Savings rates", per_cap(6), savings),
                ] {
                    render_sec(&mut out, &mut failed, title, sub, per, r);
                }
            }
        }
        if out.is_empty() { failed.map(|e| note(&e, true)).unwrap_or_else(|| r#"<div class="pad muted">Nothing found. Try fewer filters.</div>"#.to_string()) } else { out }
    };
    if let Ok(mut g) = CACHE.write() {
        if g.len() > 256 {
            g.retain(|_, (t, _, _, _)| t.elapsed().as_secs() < 60);
        }
        g.insert(ck, (std::time::Instant::now(), html.clone(), best.clone(), count));
    }
    (html, best, count)
}

async fn render_earn_page(app: &App, h: &HeaderMap, token: &'static str, chain: &'static str, kind: &'static str, protocol: &'static str, sort: &'static str, min: &'static str, steady: bool, canon_override: Option<&str>) -> Response {
    let wallet = cookie_wallet(h).filter(|w| is_evm(w)).is_some();
    let (rows_html, best, count) = build_rows(app, token, chain, kind, protocol, sort, min, steady, wallet).await;
    let is_staking = token == "Staking";
    let (title_s, desc_s, h1_s, summary_s) = match &best {
        Some((apy, proto, ch, tvl)) if is_staking => (
            format!("Best Crypto Staking Yields Today (Up to {} APY)", pc(*apy)),
            format!("Live crypto liquid staking yields across {count} protocols. Top staking rate today is {} on {proto} ({ch}, {tvl} TVL). Compare ETH, SOL, and multi-chain staking on BTB.", pc(*apy)),
            "Best crypto staking yields today".to_string(),
            format!("Top live staking rate today is {} on {} ({}, {} TVL) across {} tracked staking options.", pc(*apy), esc(proto), esc(ch), esc(tvl), count),
        ),
        Some((apy, proto, ch, tvl)) => (
            format!("Best Place to Earn {token} Yield Today (Up to {} APY)", pc(*apy)),
            format!("Compare {count} live {token} DeFi yields across Aave, Morpho, Compound, Pendle, Euler, and Kamino. Top live {token} rate today is {} on {proto} ({ch}, {tvl} TVL). Deposit directly on BTB.", pc(*apy)),
            format!("Best place to earn {token} yield today"),
            format!("Top live {token} yield today is {} on {} ({}, {} TVL). Compare {} live lending, vault, fixed-rate, and savings rates below and deposit in one click.", pc(*apy), esc(proto), esc(ch), esc(tvl), count),
        ),
        None if is_staking => (
            "Best Crypto Staking Yields Today (ETH, SOL & Liquid Staking)".to_string(),
            "Compare live liquid staking yields for ETH, SOL, and major proof-of-stake tokens across DeFi on BTB.".to_string(),
            "Best crypto staking yields today".to_string(),
            "Compare live liquid staking rates across Ethereum, Solana, and major chains.".to_string(),
        ),
        None => (
            format!("Best Place to Earn {token} Yield Today (Live DeFi APY)"),
            format!("Compare live {token} yields across lending markets, vaults, Pendle fixed rates, and savings protocols on BTB."),
            format!("Best place to earn {token} yield today"),
            format!("Compare live {token} lending, vault, Pendle fixed-rate, and savings yields across chains."),
        ),
    };
    let faq_ld = json!({
        "@context": "https://schema.org",
        "@type": "FAQPage",
        "mainEntity": [{
            "@type": "Question",
            "name": if is_staking { "Where can I earn the highest crypto staking yield today?".to_string() } else { format!("Where is the best place to earn {token} yield today?") },
            "acceptedAnswer": { "@type": "Answer", "text": summary_s }
        }]
    });
    let mut pg = Page::new(&title_s, "earn", None);
    pg.desc = Some(&desc_s);
    if let Some(c) = canon_override {
        pg.canonical = Some(c);
    }
    pg.tools.extend(["compare_yield", "staking_rates", "build_lend", "build_vault_deposit"]);
    pg.extra_js = Some(JS);
    let ask_q = if is_staking { "What are the safest crypto staking yields today?".to_string() } else { format!("What is the best place to earn {token} yield today?") };
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{}</script><section class="bar" style="padding-bottom:6px"><h1 style="margin:0 0 6px;font-size:var(--t-title)">{}</h1><p class="muted" style="margin:0 0 10px;max-width:76ch;line-height:1.5">{summary_s}</p><div class="ais left"><a class="btn" href="/ask?q={}">Ask BTB AI</a><a class="btn" href="/pools?q={}">Compare LP pools</a><a class="btn" href="/funding">Funding arb</a></div></section>{}<div id="eq" data-ssr="1">{rows_html}</div><div id="emsg" class="emsg swmsg"></div>"#,
        faq_ld.to_string().replace('<', "\\u003c"),
        esc(&h1_s),
        urlenc(&ask_q),
        urlenc(if is_staking { "ETH" } else { token }),
        filters_bar(token, chain, kind, protocol, sort, min, steady),
    );
    ok(pg.render(&body), if wallet { "no-store" } else { "public, max-age=60" })
}

/// `/earn`: server-rendered live yields (instant for humans, Google, Gemini, ChatGPT, and Perplexity).
pub async fn earn(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let (token, chain, kind, protocol, sort, min, steady) = parse_filters(&qm);
    let canon = if qm.is_empty() { "/earn".to_string() } else { format!("/earn/{}", token.to_lowercase()) };
    render_earn_page(&app, &h, token, chain, kind, protocol, sort, min, steady, Some(&canon)).await
}

/// `/earn/{asset}`: dedicated SEO & AI-search landing page (e.g. `/earn/usdc`, `/earn/eth`, `/earn/staking`).
pub async fn earn_asset(State(app): State<App>, h: HeaderMap, Path(asset): Path<String>, Query(qm): Q) -> Response {
    let Some(token) = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(&asset)).copied() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (_, chain, kind, protocol, sort, min, steady) = parse_filters(&qm);
    let canon = format!("/earn/{}", token.to_lowercase());
    render_earn_page(&app, &h, token, chain, kind, protocol, sort, min, steady, Some(&canon)).await
}

/// `/earn/data`: the ranked rows as a fragment (cached 60s per filter combo).
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let (token, chain, kind, protocol, sort, min, steady) = parse_filters(&qm);
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w)).is_some();
    let (html, _, _) = build_rows(&app, token, chain, kind, protocol, sort, min, steady, wallet).await;
    super::swap_page::fragment(html)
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
    let r = match q(&qm, "kind") {
        "lend" => api_uncounted(&app, "build_lend", args(&[("chain", json!(chain)), ("token", json!(q(&qm, "token"))), ("protocol", json!(q(&qm, "protocol"))), ("wallet", json!(wallet)), ("amount", json!(amount))])).await,
        "vault" => api_uncounted(&app, "build_vault_deposit", args(&[("chain", json!(chain)), ("vault", json!(q(&qm, "vault"))), ("wallet", json!(wallet)), ("amount", json!(amount))])).await,
        _ => Err("Unknown deposit.".to_string()),
    };
    match r {
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

const JS: &str = r##"(function(){var r=document.getElementById('eq');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},busy=false;
function say(t,c){var m=$('emsg');m.textContent=t||'';m.className='emsg swmsg'+(c?' '+c:'')}
if(r.dataset.u&&!r.dataset.ssr)fetch(r.dataset.u,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.text()}).then(function(h){r.innerHTML=h}).catch(function(){r.innerHTML=''});
r.addEventListener('click',async function(e){
 var o=e.target.closest('[data-open]');if(o){o.closest('.erow').classList.add('open');var i=o.closest('.erow').querySelector('input');if(i&&!/Mobi|Android|iPhone/.test(navigator.userAgent))i.focus();return}
 var m=e.target.closest('[data-max]');if(m){m.closest('.erow').querySelector('input').value='max';return}
 var b=e.target.closest('button[data-q]');if(!b||busy)return;var inp=b.closest('.erow').querySelector('input'),v=(inp.value||'').trim();
 if(!/^(\d+(\.\d+)?|max)$/.test(v)){inp.setAttribute('aria-invalid','true');inp.focus();say('Enter an amount.','err');return}
 busy=true;var orig=b.textContent,done=false;say('');var go=function(t){b.textContent=t};
 try{go('Preparing...');var x=await fetch('/earn/build?'+b.dataset.q+'&amount='+encodeURIComponent(v),{credentials:'same-origin',cache:'no-store'});var P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){location.href=P.fallback;return}
  await window.btbRun(P,{go:go,say:say});done=true;say('Done. It will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;b.textContent=done?'Done':orig}})})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_deposit_kinds() {
        let aave = json!({ "kind": "lend", "protocol": "Aave V3", "source": "aave", "name": "Aave V3 USDC", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 3.08, "baseApyPct": 3.08, "rewardApyPct": 0, "tvlUsd": 165124708, "steady": true });
        let h = row(&aave, true);
        for want in ["Aave V3 USDC", "3.08%", "TVL $165.12M", "Deposit USDC", "kind=lend", "protocol=aave-v3"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(row(&aave, false).contains("Connect wallet to deposit") && !row(&aave, false).contains("data-q"));
        let fluid = json!({ "kind": "lend", "protocol": "Fluid", "source": "llama", "name": "Fluid USDC", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9, "baseApyPct": 4.9, "rewardApyPct": 2.0, "steady": false });
        let h = row(&fluid, true);
        assert!(!h.contains("Deposit USDC") && h.contains("rate moved lately") && h.contains("rewards"));
        let vault = json!({ "kind": "vault", "protocol": "Morpho", "chain": "Base", "chainId": 8453, "token": "USDC", "address": "0xa238dd80c259a72e81d7e4664a9801593f98d1c5", "totalApyPct": 5.0, "baseApyPct": 5.0 });
        assert!(row(&vault, true).contains("kind=vault") && row(&vault, true).contains("vault=0xa238"));
        let v4 = json!({ "kind": "lend", "protocol": "Aave V4", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9 });
        assert!(deposit_of(&v4).is_none());
    }

    #[test]
    fn one_protocol_cannot_fill_the_list() {
        let m = |p: &str, c: &str, n: u32| json!({ "protocol": p, "chain": c, "name": n.to_string() });
        let out = per_protocol(vec![m("Kamino", "Solana", 1), m("Kamino", "Solana", 2), m("Kamino", "Solana", 3), m("Aave V3", "Base", 4), m("Kamino", "Solana", 5)], 2);
        assert_eq!(out.iter().map(|x| s(x, "name")).collect::<Vec<_>>(), vec!["1", "2", "4"]);
        assert_eq!(per_protocol(vec![m("Aave V3", "Base", 1), m("Aave V3", "Ethereum", 2)], 1).len(), 2);
    }

    #[test]
    fn pools_are_left_out_and_other_apps_get_a_link() {
        let o = ordered(&json!([{ "kind": "lp", "name": "A" }, { "kind": "lend", "name": "B" }, { "kind": "fixed", "name": "C" }]));
        assert_eq!((o.len(), s(&o[0], "name"), s(&o[1], "name")), (2, "B", "C"));
        let kamino = json!({ "kind": "lend", "protocol": "Kamino", "name": "Main", "chain": "Solana", "token": "USDC", "totalApyPct": 3.0, "tvlUsd": 4e7 });
        assert!(row(&kamino, true).contains("https://kamino.com/earn/lend") && row(&kamino, true).contains("Open Kamino"));
        let pendle = json!({ "kind": "fixed", "protocol": "Pendle", "name": "sUSDe fixed until 2027-03-26", "chain": "Ethereum", "token": "USDE", "totalApyPct": 9.1, "url": "https://app.pendle.finance/trade/markets/0xabc/swap?chain=ethereum" });
        let h = row(&pendle, true);
        assert!(h.contains("Fixed rate") && h.contains("9.10%") && h.contains("Open Pendle") && !h.contains("Deposit"));
        let yearn = json!({ "kind": "vault", "protocol": "Yearn", "name": "Yearn USDC vault", "chain": "Ethereum", "token": "USDC", "totalApyPct": 4.27, "url": "https://yearn.fi/vaults" });
        assert!(row(&yearn, true).contains("Open Yearn"));
    }

    #[test]
    fn staking_and_filters() {
        let h = staking_rows(&json!({ "staking": [{ "protocol": "Lido", "token": "stETH", "chain": "Ethereum", "stakingApyPct": 4.02, "avg30dApyPct": 3.9, "tvlUsd": 1e10 }, { "protocol": "Jupiter", "token": "JupSOL", "chain": "Solana", "stakingApyPct": 5.19, "avg30dApyPct": 5.12, "tvlUsd": 2.8e8 }] }));
        assert!(h.contains("/swap?chain=ethereum&amp;from=ETH&amp;to=stETH") && h.contains("4.02%") && h.matches("Get ").count() == 1);
        let f = filters_bar("USDC", "base", "vault", "morpho", "tvl", "1000000", true);
        assert!(f.contains(r#"name="token" value="USDC""#) && f.contains(r#"name="chain" value="base""#) && f.contains(r#"name="protocol" value="morpho""#) && f.contains("checked"));
        assert!(!filters_bar("Staking", "", "", "", "apy", "100000", false).contains(r#"name="chain""#));
        assert_eq!(slug("BNB Chain"), "bnb");
    }
}
