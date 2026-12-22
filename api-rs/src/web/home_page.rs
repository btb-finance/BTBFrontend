//! `/`: the API and the AI connection. The app's own pages (pools, earn, portfolio) are one tap away in the menu, so
//! they are not repeated here. Every number is an answer of an API tool; the page only lays it out.

use super::*;

const STYLE: &str = r#"<style>
.ho{display:flex;flex-direction:column;gap:clamp(36px,5vw,64px);padding:clamp(12px,3vw,40px) 0 32px}
.ho h2{font-size:var(--t-title);letter-spacing:var(--tight);line-height:1.15;margin:0}.ho-h{display:flex;justify-content:space-between;align-items:baseline;gap:16px;margin:0 2px 14px}.ho-h a{font-size:var(--t-sub);font-weight:600;white-space:nowrap}
.ho-top{display:grid;grid-template-columns:minmax(0,1.05fr) minmax(0,1fr);gap:clamp(20px,4vw,56px);align-items:center}
.ho h1{font-size:var(--t-hero);line-height:1.04;letter-spacing:var(--tight);font-weight:600;margin:0;text-wrap:balance}
.ho-sub{font-size:var(--t-title3);line-height:1.5;color:var(--soft);margin:16px 0 22px;max-width:520px;text-wrap:pretty}
.ho-links{display:flex;flex-wrap:wrap;gap:8px;margin-top:12px}
.ho-card{background:var(--card);border:1px solid var(--line);border-radius:20px;overflow:hidden;min-width:0}
.ho-n{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));border:1px solid var(--line);border-radius:20px;background:var(--card);overflow:hidden}.ho-n div{padding:18px 20px;border-left:1px solid var(--line)}.ho-n div:first-child{border-left:0}.ho-n b{display:block;font-size:var(--t-title);letter-spacing:var(--tight);font-variant-numeric:tabular-nums}.ho-n span{font-size:var(--t-sub);color:var(--mute)}
.ho-do{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px}.ho-do a{display:flex;flex-direction:column;gap:5px;padding:18px;border:1px solid var(--line);border-radius:20px;background:var(--card);color:var(--text);transition:border-color .12s,transform .12s}.ho-do a:hover{border-color:var(--green);transform:translateY(-2px);color:var(--text)}
.ho-do svg{width:22px;height:22px;color:var(--green);margin-bottom:8px}.ho-do b{font-size:var(--t-title3);letter-spacing:var(--tight)}.ho-do span{font-size:var(--t-sub);line-height:1.45;color:var(--mute)}
.ho-steps{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px;counter-reset:s}.ho-steps div{counter-increment:s;padding:18px;border:1px solid var(--line);border-radius:20px;background:var(--card)}.ho-steps div:before{content:counter(s);display:grid;place-items:center;width:28px;height:28px;border-radius:50%;background:var(--green-soft);color:var(--green);font-size:var(--t-sub);font-weight:600;margin-bottom:12px}.ho-steps b{font-size:var(--t-title3)}.ho-steps p{margin:4px 0 0;font-size:var(--t-sub);color:var(--mute)}
.ho-top .hm-endbar{margin-top:16px;max-width:520px}.ho-top .ho-links{margin-top:0}
.ho-code{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1.15fr);gap:clamp(18px,4vw,48px);align-items:center}.ho-code p{font-size:var(--t-head);line-height:1.5;color:var(--soft);margin:12px 0 18px}
.ho-code pre{margin:0;padding:14px 18px;font-family:var(--mono);font-size:var(--t-foot);line-height:1.6;white-space:pre-wrap;overflow-wrap:anywhere;color:var(--text)}.ho-code pre+pre{border-top:1px solid var(--line);color:var(--soft)}.ho-code pre i{font-style:normal;color:var(--green)}
.ho-price{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px}.ho-price a{display:block;padding:18px;border:1px solid var(--line);border-radius:20px;background:var(--card);color:var(--text)}.ho-price a:hover{border-color:var(--green);color:var(--text)}.ho-price span{font-size:var(--t-sub);color:var(--mute)}.ho-price b{display:block;font-size:var(--t-title);letter-spacing:var(--tight);margin:4px 0}
.ho .faq summary{font-size:var(--t-head)}.ho .faq p{font-size:var(--t-sub)}
@media (max-width:900px){.ho-top,.ho-code,.ho-steps,.ho-price{grid-template-columns:minmax(0,1fr)}.ho-steps div{display:grid;grid-template-columns:28px minmax(0,1fr);column-gap:12px;padding:13px 15px}.ho-steps div:before{grid-row:1/3;margin:0}.ho-n,.ho-do{grid-template-columns:repeat(2,minmax(0,1fr))}.ho-n div:nth-child(3){border-left:0}.ho-n div:nth-child(n+3){border-top:1px solid var(--line)}.ho-do a{padding:15px}.ho-price a{padding:14px 15px}.ho-sub{font-size:var(--t-body)}}
</style>"#;

/// What the API and a connected AI can do: (title, line, icon path).
const CAN: [(&str, &str, &str); 6] = [
    ("Read any wallet", "Tokens, positions, fees, loans and rewards in one call.", r#"<rect x="3" y="6" width="18" height="14" rx="3"/><path d="M3 10h18M16 15h2"/>"#),
    ("Rank pools", "Real fees and returns, with a risk grade and fake volume left out.", r#"<path d="M12 3s6 6.4 6 11a6 6 0 0 1-12 0c0-4.6 6-11 6-11Z"/>"#),
    ("Compare yields", "Lending, vaults, staking and borrowing on the same terms.", r#"<path d="M4 18 10 12l4 4 6-8"/><path d="M15 8h5v5"/>"#),
    ("Check tokens", "Taxes, holders, locks and a safety grade before you buy.", r#"<path d="M12 3 4 6v6c0 5 3.5 8 8 9 4.5-1 8-4 8-9V6l-8-3Z"/><path d="m9 12 2 2 4-4"/>"#),
    ("Follow real world assets", "Tokenized stocks, treasuries and gold, and who can buy them.", r#"<path d="M3 10 12 4l9 6H3ZM5 10v8M10 10v8M14 10v8M19 10v8M3 20h18"/>"#),
    ("Prepare transactions", "Swap, bridge, lend and manage liquidity. You sign.", r#"<path d="M16 3l4 4-4 4M20 7H4M8 21l-4-4 4-4M4 17h16"/>"#),
];

const CHAT: &str = r#"<path d="M21 14a3 3 0 0 1-3 3H8l-5 4V6a3 3 0 0 1 3-3h12a3 3 0 0 1 3 3v8Z"/>"#;
const CODE: &str = r#"<path d="m8 7-5 5 5 5M16 7l5 5-5 5M14 4l-4 16"/>"#;
const PHONE: &str = r#"<rect x="7" y="2" width="10" height="20" rx="3"/><path d="M11 18h2"/>"#;

/// The page, and whether its live answers are all there (right after a restart some tools are still loading).
pub async fn build(app: &App, base: &str) -> (String, bool) {
    let mut pg = Page::new("DeFi API and MCP Server for AI and Apps", "home", None);
    pg.desc = Some("One API for live DeFi data and ready to sign transactions. Connect Claude, ChatGPT, Cursor or your own code. Free to start, no signup.");
    let (claude, cursor, _) = install_links(base);
    let (cov, pools, yields, borrow, rwa) = futures::join!(
        coverage(app),
        quick(app, "top_pools", args(&[("sortBy", json!("fees")), ("maxRisk", json!("B")), ("minTvlUsd", json!(1_000_000)), ("limit", json!(1))])),
        quick(app, "compare_yield", args(&[("token", json!("USDC")), ("kinds", json!(["lend", "vault"])), ("sortBy", json!("totalApy")), ("minTvlUsd", json!(10_000_000)), ("limit", json!(1))])),
        quick(app, "borrow_options", args(&[("collateral", json!("ETH")), ("borrow", json!("USDC")), ("minAvailableUsd", json!(100_000)), ("limit", json!(1))])),
        quick(app, "rwa_tokens", args(&[("query", json!("NVDA")), ("limit", json!(6))])),
    );
    pg.tools.extend(["top_pools", "compare_yield", "borrow_options", "rwa_tokens"]);
    let (npools, _, nprotos, nrwa, _, _) = cov;
    let f = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0);
    let list = |v: &Option<Value>, k: &str| v.as_ref().and_then(|v| v[k].as_array().cloned()).unwrap_or_default();
    let (pools, markets) = (list(&pools, "pools"), list(&yields, "markets"));
    let full = !pools.is_empty() && !markets.is_empty();

    // What a connected AI answers, from live calls.
    let convo: Vec<Value> = [
        ("Which lower risk pool earned the most fees in 24 hours?", "top_pools", pools.first().map(|p| format!("{} on {} ({}) earned {} in fees on {} of liquidity. Risk grade {}.", s(p, "pair"), s(p, "chain"), s(p, "dex"), usd(f(&p["fees24hUsd"])), usd(f(&p["tvlUsd"])), s(p, "risk")))),
        ("Where does USDC earn the most?", "compare_yield", markets.first().map(|m| format!("{} pays {}% APY on {}, with {} supplied.", s(m, "name"), pct_plain(f(&m["totalApyPct"])), overview_page::cap_first(s(m, "chain")), usd(f(&m["tvlUsd"]))))),
        ("Where is it cheapest to borrow USDC against ETH?", "borrow_options", list(&borrow, "markets").first().map(|m| format!("{} on {}: {}% a year, up to {}% of your ETH.", s(m, "protocol"), s(m, "chain"), pct_plain(f(&m["borrowApyPct"])), pct_plain(f(&m["maxLtvPct"]))))),
        ("Which tokenized NVIDIA stocks trade on chain?", "rwa_tokens", rwa.as_ref().map(|r| format!("{} found: {}.", r["matched"], list(&rwa, "tokens").iter().take(5).map(|t| format!("{} ({})", s(t, "symbol"), t["issuer"].as_str().unwrap_or("issuer"))).collect::<Vec<_>>().join(", ")))),
    ].into_iter().filter_map(|(q, t, a)| a.map(|a| json!({ "q": q, "tool": t, "a": a }))).collect();
    let first = convo.first().cloned().unwrap_or(json!({ "q": "What is in my wallet?", "tool": "wallet_overview", "a": "Paste any EVM or Solana address to see balances, positions and loans in one answer." }));
    pg.extra_js = Some(HOME_JS);
    let mut body = format!(
        r#"{STYLE}<div class="ho"><section class="ho-top"><div><h1>The DeFi API for AI and apps.</h1>
<p class="ho-sub">Give Claude, ChatGPT or your own code live data from 50+ chains, and transactions that are ready to sign. Free to start, no signup.</p>
<div class="ho-links"><a class="tbp go" href="{}">Add to Claude</a><a class="tbp" href="/account">Get an API key</a><a class="tbp" href="/ask">Ask BTB</a></div>
<div class="hm-endbar"><code class="mono" id="mcp">{}</code><button type="button" data-copy="mcp">Copy</button></div></div>
<div class="hm-term"><div class="msgs" id="msgs" style="height:300px;min-height:0;overflow-y:auto"><div class="msg me">{}</div><div class="toolchip"><span class="spin"></span>BTB · <span class="mono">{}</span></div><div class="msg ai">{}</div></div><div class="composer"><span id="typing" class="muted">Ask anything</span><span class="send">&#8593;</span></div></div><script type="application/json" id="convo">{}</script></section>"#,
        esc(&claude), esc(base), esc(s(&first, "q")), esc(s(&first, "tool")), esc(s(&first, "a")), Value::Array(convo).to_string().replace('<', "\\u003c")
    );
    let tile = |href: &str, t: &str, d: &str, i: &str| format!(r#"<a href="{}"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{i}</svg><b>{t}</b><span>{d}</span></a>"#, esc(href));
    let can: String = CAN.iter().map(|(t, d, i)| tile("/data", t, d, i)).collect();
    body.push_str(&format!(r#"<section><div class="ho-h"><h2>What your AI can do with it</h2><a href="/data">See all data</a></div><div class="ho-do">{can}</div></section>"#));

    // A real request and the start of its real answer.
    if let Some(p) = pools.first() {
        let line = |k: &str| format!("  <i>\"{k}\"</i>: {}", esc(&p[k].to_string()));
        let answer = ["pair", "chain", "dex", "tvlUsd", "fees24hUsd", "aprPct", "risk"].map(line).join(",\n");
        body.push_str(&format!(
            r#"<section class="ho-code"><div><h2>One call, one clear answer</h2><p>Plain REST and JSON. No key needed to try it, and the same tools work over MCP for AI agents.</p><div class="ho-links"><a class="tbp go" href="/try">Try it live</a><a class="tbp" href="/docs">Read the docs</a></div></div>
<div class="ho-card"><pre>curl "{}/api/v1/pools?sortBy=fees&amp;maxRisk=B&amp;minTvlUsd=1000000&amp;limit=1"</pre><pre>{{
{answer}
}}</pre></div></section>"#,
            esc(base)
        ));
    }
    let apps = [
        (claude.as_str(), "Claude", "Add it in one click, on web, desktop and phone.", CHAT),
        ("/docs#chatgpt", "ChatGPT", "Paste the address as a custom connector.", CHAT),
        (cursor.as_str(), "Cursor", "Install it in your editor in one click.", CODE),
        ("/docs#rest", "Your own code", "REST and JSON from any language.", CODE),
        ("/widgets", "Phone widget", "Live numbers on your Home Screen.", PHONE),
        ("/ask", "Ask BTB", "Nothing to set up. Ask right here.", CHAT),
    ].map(|(h, t, d, i)| tile(h, t, d, i)).concat();
    body.push_str(&format!(r#"<section id="apps"><div class="ho-h"><h2>Works where you work</h2></div><div class="ho-do">{apps}</div></section>"#));
    body.push_str(&format!(
        r#"<section class="ho-n" aria-label="Live coverage"><div><b>{}</b><span>Liquidity pools</span></div><div><b>{nprotos}</b><span>Protocols</span></div><div><b>{}</b><span>Real world assets</span></div><div><b>50+</b><span>Chains and Solana</span></div></section>"#,
        thousands(npools as u64), thousands(nrwa as u64)
    ));
    body.push_str(r#"<section><div class="ho-h"><h2>Safe to give to an AI</h2></div><div class="ho-steps"><div><b>Tested</b><p>Each step runs on the live chain first. If one would fail, you get no link.</p></div><div><b>Explained</b><p>What leaves your wallet, what comes back and what it costs.</p></div><div><b>Signed by you</b><p>Only your wallet can approve. BTB never holds your keys.</p></div></div></section>"#);
    body.push_str(r#"<section><div class="ho-h"><h2>Simple pricing</h2><a href="/pricing">All prices</a></div><div class="ho-price"><a href="/try"><span>No signup</span><b>Free</b><span>20 calls a minute. Enough to try everything.</span></a><a href="/account"><span>Free key</span><b>Free</b><span>120 calls a minute after one sign in.</span></a><a href="/pricing"><span>Pay as you go</span><b>From $0.01</b><span>per call, in USDC. No cap per minute, and failed calls are free.</span></a></div></section>"#);
    body.push_str(r#"<section class="faq"><div class="ho-h"><h2>Questions</h2></div>
<details><summary>Do I need an account?</summary><p>No. Connect your AI or call the API right away. A free key gives you higher limits.</p></details>
<details><summary>Can BTB or an AI move my funds?</summary><p>No. BTB only prepares transactions. You review them and approve in your own wallet.</p></details>
<details><summary>Where do the numbers come from?</summary><p>From the chains themselves, cross checked with protocol contracts and public market data. Suspicious volume is left out of rankings.</p></details>
<details><summary>Is this financial advice?</summary><p>No. BTB shows data and risk grades. Every decision is yours.</p></details></section></div>"#);
    (pg.render(&body), full)
}
