//! The Docs page (`/docs`): a manual with an index on the left and search, one section per feature, an FAQ, and at the end the
//! API reference generated from the service itself (connect your AI, REST routes, every tool with its arguments).

use super::*;

struct Section {
    group: &'static str,
    id: &'static str,
    title: &'static str,
    summary: &'static str,
    body: &'static str,
}

const MANUAL: &[Section] = &[
    Section { group: "Start here", id: "overview", title: "What BTB Finance is", summary: "A liquidity app and an API for the same data.", body: r##"
<p>BTB Finance helps you find liquidity pools, judge their risk, add liquidity, manage positions, swap and bridge. Everything runs on live data, and every number on the site comes from the same tools that AI agents call over the API.</p>
<p>BTB never holds your funds or your keys. Every action is built as transactions and a sign link, and you confirm in your own wallet.</p>
<table><thead><tr><th>Page</th><th>What it does</th></tr></thead><tbody>
<tr><td><a href="/portfolio">Portfolio</a></td><td>Your tokens and LP positions across chains, with what to do next.</td></tr>
<tr><td><a href="/pools">Pools</a></td><td>Pools ranked by fees, APR and TVL, each with a risk grade, plus Add LP and Simulate.</td></tr>
<tr><td><a href="/swap">Swap</a> and <a href="/swap/bridge">Bridge</a></td><td>Best price on swaps, and transfers between chains.</td></tr>
<tr><td><a href="/earn">Earn</a></td><td>Lending, vault, savings and staking yields for a token.</td></tr>
<tr><td><a href="/scan">Scan</a></td><td>A free safety check for any token.</td></tr>
<tr><td><a href="/ask">Ask</a></td><td>Ask in plain words; the agent reads the same data and builds the steps.</td></tr>
<tr><td><a href="/mine">Mine</a></td><td>The weekly BTB payout.</td></tr>
</tbody></table>"## },
    Section { group: "Start here", id: "getting-started", title: "Getting started", summary: "Connect a wallet, or look around without one.", body: r##"
<ol>
<li>Open <a href="/pools">Pools</a>. You can browse, filter and simulate without a wallet.</li>
<li>Press Connect at the top to use your own wallet. Browser wallets and WalletConnect both work. You can also paste any address to look at its positions.</li>
<li>Pick a pool and press Add LP, or open Portfolio to see what you hold.</li>
</ol>
<p>Signing always happens in your wallet. If your wallet is a Safe, BTB gives you a sign link that proposes the transaction to the Safe, and the other owners sign there.</p>"## },
    Section { group: "Start here", id: "chains-dexes", title: "Supported chains and DEXes", summary: "Where you can add, manage and swap.", body: r##"
<table><thead><tr><th>Action</th><th>Where</th></tr></thead><tbody>
<tr><td>Browse pools and risk</td><td>50+ chains, with live prices for pools that have $10K or more in liquidity.</td></tr>
<tr><td>Add and manage liquidity</td><td>Uniswap V3 and its forks (PancakeSwap, SushiSwap, Giga), Aero (formerly Aerodrome) and Slipstream, UP and Ramses, on Ethereum, Base, BNB Chain, Arbitrum, Optimism, Polygon, Avalanche, Unichain, Robinhood Chain and Arc.</td></tr>
<tr><td>Swap</td><td>KyberSwap on EVM chains, Jupiter on Solana.</td></tr>
<tr><td>Bridge</td><td>LI.FI, from one chain to another in one signature.</td></tr>
</tbody></table>
<p>Uniswap V4 and Algebra pools are listed with their data, but BTB cannot build a deposit for them yet.</p>"## },
    Section { group: "Pools and liquidity", id: "pools", title: "Pools", summary: "Ranked, graded and filterable.", body: r##"
<p>The list can be filtered by chain, DEX, risk, minimum TVL, stable pairs and real world assets, and sorted by fees, APR or TVL. Each pool card shows APR, TVL and 24 hour fees.</p>
<ul>
<li><b>Risk grade</b>, from A (lowest risk) to E, built from liquidity, age, token safety and how the APR is made. Open a pool to see the reasons.</li>
<li><b>APR</b> is a yearly percentage. "Measured range APR" is what a range of plus or minus 5% really earned over recent days. Prefer it to the base APR, and treat anything above 200% as unlikely to last.</li>
<li><b>Add LP</b> opens the deposit page. <b>Simulate</b> opens the simulator next to the list: what each range width would earn for an amount.</li>
</ul>"## },
    Section { group: "Pools and liquidity", id: "add-liquidity", title: "Add liquidity", summary: "A range, both tokens, one confirmation.", body: r##"
<ol>
<li><b>Choose a range.</b> Pick a preset (plus or minus 1%, 2%, 5%, 10%, 25% or Full), or type your own minimum and maximum price. Each preset shows the fee APR it should earn.</li>
<li><b>Enter an amount.</b> Type either token and the other is filled in for the range. Balances and dollar values show next to each box.</li>
<li><b>Review the estimate.</b> Fees per day, month and year for your deposit, with time in range and the loss at a typical price move under Risk and details.</li>
<li><b>Confirm.</b> The approvals and the deposit go to your wallet together where it supports batching, otherwise one after another.</li>
</ol>
<p>If your wallet lacks the second token, the button reads Swap and add liquidity and does both steps. If your tokens are on another chain, use Bring funds from another chain to bridge them first.</p>
<p>A narrow range earns more while the price stays inside it and earns nothing when it leaves. A wider range earns less and moves out of range more slowly. A single sided deposit is only possible when the range sits on one side of the current price.</p>"## },
    Section { group: "Pools and liquidity", id: "manage", title: "Manage positions", summary: "Collect, remove, close, claim.", body: r##"
<p>In Portfolio, press Manage next to a position. A side panel opens; close it with the X, Esc or a click outside. Taking out liquidity and closing a position each take one confirmation in your wallet.</p>
<ul>
<li><b>Collect fees</b> without touching the liquidity.</li>
<li><b>Remove</b> 25%, 50% or 75%, or <b>remove all and close</b>. The minimum you receive is worked out from a dry run of the removal.</li>
<li><b>Claim and unstake</b> for positions staked in a gauge.</li>
</ul>
<p>Management works for Uniswap V3 style and Slipstream positions. Positions held by a smart wallet, and Ramses, Algebra, V4 and Giga farm positions, show no buttons yet. Tokens come back as the wrapped token, such as WETH. To rebalance, remove everything and add liquidity again at a new range.</p>"## },
    Section { group: "Pools and liquidity", id: "earn", title: "Earn", summary: "Yields for a token, side by side.", body: r##"
<p>Pick a token and a chain and Earn ranks lending markets, vaults, savings and staking, with pools after them. Where a one tap deposit exists (Aave V3 and V4, Morpho and other vaults) the Deposit button builds the steps for your wallet. Other markets show their rate only.</p>"## },
    Section { group: "Swap and tokens", id: "swap", title: "Swap and bridge", summary: "Best price, one tap.", body: r##"
<ul>
<li><b>Swap</b> finds the best KyberSwap price on the chain you hold the token on. The 1% BTB fee is already taken from what you receive and is shown under Fees and network. The price is refreshed when you sign, and the approval and the swap are sent together where your wallet supports it.</li>
<li><b>Bridge</b> sells a token on one chain and delivers any token on another through LI.FI, in one signature. The page shows what arrives, the minimum, the fees and the estimated time.</li>
<li>On Solana, swaps run through Jupiter.</li>
</ul>"## },
    Section { group: "Swap and tokens", id: "scan", title: "Scan a token", summary: "A free safety check.", body: r##"
<p>Paste a token name or address in <a href="/scan">Scan</a>. The check looks for honeypots, taxes and what the owner can do, and shows the newest full scan if one ran in the last 24 hours. A clean result lowers the risk, it does not remove it.</p>"## },
    Section { group: "Swap and tokens", id: "allocate", title: "Allocate", summary: "Where staked AERO earns the most.", body: r##"
<p><a href="/allocate">Allocate</a> ranks Aero gauges for an amount of sAERO, or for the sAERO in your wallet, and shows the best split with the APR and dollars per day for each. The allocation itself is made on Aerodrome.</p>"## },
    Section { group: "BTB", id: "mine", title: "Weekly payout and mining", summary: "BTB shared with the people who use the app.", body: r##"
<p>BTB shares the revenue from its fees with the people who use the app. Points earned during a week set your share of that week's pot, and the pot is paid in BTB every Friday. The <a href="/mine">Mine</a> page shows the current pot, when it pays, your points and your estimated share.</p>
<p>Mining BTB is not open yet.</p>"## },
    Section { group: "BTB", id: "ask", title: "Ask", summary: "An agent you can ask anything.", body: r##"
<p><a href="/ask">Ask</a> answers any question in plain words. For pools, tokens, prices, positions and swaps it uses the same tools as the API, so the numbers are real, and it says which model is answering if you ask.</p>
<ul>
<li><b>Charts</b> are drawn from the tools' own data: pools ranked by fees or APR, yields, lending rates, what a wallet holds, and how a range holds up against price moves. Each has Copy data and a link to the page behind it.</li>
<li><b>Plan</b> shows the steps of a bigger job as a card and ticks them off as it works. Turn the Plan chip on to always see one. Press Stop to end a run.</li>
<li><b>Approval cards</b> appear when you ask for a swap, bridge, deposit or loan. They show what will change in your wallet, the fees, the timing and the dry run, then Cancel or Sign in wallet. The agent never signs anything itself.</li>
<li><b>My wallet</b> lets the agent use your connected wallet. Switch it off to ask without sharing it.</li>
<li>It runs on free AI models, so an answer can take a little longer, and a busy model is replaced automatically. The ring shows how much of the model's memory the chat has used.</li>
<li>Chats are saved for 90 days on your wallet account if you signed in, or on this device if you did not. Delete one or all in History. Free models may log questions, so do not paste private keys or seed phrases.</li>
</ul>"## },
    Section { group: "BTB", id: "fees-security", title: "Fees and security", summary: "What you pay, what BTB holds.", body: r##"
<ul>
<li>The tools are free. BTB takes a 1% fee on swaps, included in the quote.</li>
<li>BTB holds nothing for you. Positions stay in the DEX or in your own wallet.</li>
<li>Every build is dry run step by step, and no sign link is made when a step would fail. Approvals are for the exact amount, never unlimited.</li>
<li>Sign links are valid for 15 minutes and only for the wallet they were made for.</li>
</ul>
<p>Nothing here is financial advice. Pools can lose money, and tokens can be unsafe even when a check looks clean.</p>"## },
];

const FAQ: &[(&str, &str)] = &[
    ("Why is there no Add LP button on a pool?", "BTB can only build deposits for Uniswap V3 style, Slipstream, UP and Ramses pools on the supported chains. Other pools show their data and a link to the DEX."),
    ("My swap says the price moved.", "The price is refreshed when you sign. Raise the slippage on the sign page or try a smaller amount."),
    ("My staked position does not show.", "Staked positions are read from the gauge, not your wallet, and load a moment after the wallet's tokens."),
    ("Which wallet should I use?", "Any browser wallet or WalletConnect wallet. A Safe works through its sign link."),
    ("Is BTB free?", "Yes. The tools are free to use. BTB earns a 1% fee on swaps."),
    ("Where does the data come from?", "Pool state is read from the chain through a pool of public nodes, and pool lists come from public indexes. Prices come from on chain pools."),
];

fn dev_chips(read: bool) -> &'static str {
    if read { "read" } else { "build" }
}

pub async fn docs(State(app): State<App>, h: HeaderMap) -> Response {
    static BODY_CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, String>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    // The same page for everyone: it is cached as public, so nothing about the caller's wallet may be in it.
    let mut pg = Page::new("Docs", "docs", None);
    pg.tools.extend(["GET /api/v1", "tools/list"]);
    pg.extra_js = Some(JS);
    let base = crate::base_url(&h);
    if let Some(hit) = BODY_CACHE.read().ok().and_then(|g| g.get(&base).cloned()) {
        return ok(pg.render(&hit), "public, max-age=60");
    }
    let cat = crate::rest_catalog(&base);
    let list = crate::handle_rpc(&app, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} })).await;
    let mut tools_list: Vec<Value> = list.and_then(|v| v["result"]["tools"].as_array().cloned()).unwrap_or_default();
    tools_list.sort_by(|a, b| s(a, "name").cmp(s(b, "name")));
    let mcp = s(&cat, "mcp").to_string();
    let rest = s(&cat, "base").to_string();
    let route_of: HashMap<String, Vec<String>> = cat["routes"].as_array().into_iter().flatten().fold(HashMap::new(), |mut m, r| {
        m.entry(s(r, "tool").to_string()).or_default().push(s(r, "path").to_string());
        m
    });
    let builds = crate::registry_tools::group_actions("build").len();

    // ---- the generated sections ----
    let code = |id: &str, text: &str| format!(r#"<div class="cblock"><pre id="{id}">{}</pre><button type="button" class="cbtn" data-copy="{id}">Copy</button></div>"#, esc(text));
    let enc = |x: &str| x.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    let (claude, cursor, vscode) = {
        use base64::Engine;
        (
            format!("https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=BTB%20Finance&connectorUrl={}", enc(&mcp)),
            format!("cursor://anysphere.cursor-deeplink/mcp/install?name=btb-finance&config={}", enc(&base64::engine::general_purpose::STANDARD.encode(json!({ "url": mcp }).to_string()))),
            format!("vscode:mcp/install?{}", enc(&json!({ "name": "btb-finance", "type": "http", "url": mcp }).to_string())),
        )
    };
    let mut connect = format!(
        r#"<p>No sign up. Read tools are open, and build tools return transactions for the person to sign. The MCP address is below; the REST base is <span class="mono">{}</span>.</p><div class="ais left" style="margin:12px 0 20px"><a class="btn go" href="{}">Add to Claude</a><a class="btn" href="{}">Add to Grok Build (Cursor)</a><a class="btn" href="{}">Add to VS Code</a></div>"#,
        esc(&rest), esc(&claude), esc(&cursor), esc(&vscode)
    );
    let apps: Vec<(&str, &str, String)> = vec![
        ("claude", "Claude", format!("{mcp}")),
        ("chatgpt", "ChatGPT", format!("{mcp}")),
        ("claude-code", "Claude Code", format!("claude mcp add --transport http btb {mcp}")),
        ("gemini", "Gemini CLI", format!(r#"{{ "mcpServers": {{ "btb": {{ "httpUrl": "{mcp}" }} }} }}"#)),
        ("grok", "Grok Build (formerly Cursor)", format!(r#"{{ "mcpServers": {{ "btb": {{ "url": "{mcp}" }} }} }}"#)),
        ("vscode", "VS Code", format!(r#"{{ "servers": {{ "btb": {{ "type": "http", "url": "{mcp}" }} }} }}"#)),
        ("any", "Any agent", format!(r#"curl -s {mcp} -H 'content-type: application/json' -d '{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"top_pools","arguments":{{"chain":"base","limit":5}}}}}}'"#)),
        ("rest", "REST", format!("curl -s '{rest}/pools?chain=base&sortBy=apr&limit=5'")),
    ];
    let how: HashMap<&str, &str> = HashMap::from([
        ("claude", "claude.ai, desktop and mobile: Settings, Connectors, Add custom connector, then paste the address."),
        ("chatgpt", "Settings, Apps and Connectors: add a custom connector (developer mode) with this address."),
        ("claude-code", "In a terminal:"),
        ("gemini", "In ~/.gemini/settings.json:"),
        ("grok", "In ~/.cursor/mcp.json (the config file kept its name):"),
        ("vscode", "In .vscode/mcp.json:"),
        ("any", "JSON-RPC over HTTP: tools/list, then tools/call."),
    ]);
    for (id, name, text) in &apps {
        let line = if *id == "rest" { s(&cat, "howToCall").to_string() } else { how.get(id).copied().unwrap_or("").to_string() };
        connect.push_str(&format!(r#"<h3 id="{id}">{}</h3><p class="muted">{}</p>{}"#, esc(name), esc(&line), code(&format!("c-{id}"), text)));
    }
    let limits = format!("{} requests a minute without a key, {} a minute with a free key (sign in at /account).", cat["limits"]["anonymousPerMinute"].as_u64().unwrap_or(0), cat["limits"]["withFreeKeyPerMinute"].as_u64().unwrap_or(0));
    connect.push_str(&format!(r#"<p class="muted" style="margin-top:20px">Limits: {}</p>"#, esc(&limits)));

    let mut routes = format!(r##"<p class="muted">{} routes. Machine readable: <a href="/api/v1">GET /api/v1</a>. Every route answers with the same JSON as the MCP tool.</p><div class="scroll"><table><thead><tr><th>Path</th><th>Methods</th><th>Tool</th></tr></thead><tbody>"##, cat["routes"].as_array().map(|r| r.len()).unwrap_or(0));
    for r in cat["routes"].as_array().into_iter().flatten() {
        routes.push_str(&format!(r##"<tr><td class="mono">/api/v1{}</td><td class="muted">GET, POST</td><td><a href="#tool-{}" class="mono">{}</a></td></tr>"##, esc(s(r, "path").trim_start_matches("/api/v1")), esc(s(r, "tool")), esc(s(r, "tool"))));
    }
    routes.push_str("</tbody></table></div>");

    let mut tools = format!(r#"<p class="muted">{} tools: {} build transactions or links to sign, the rest read data.</p><label for="tq" class="vh">Filter tools</label><input id="tq" class="tq" type="search" placeholder="Filter tools: swap, pool, wallet" autocomplete="off">"#, tools_list.len(), builds);
    for t in &tools_list {
        let name = s(t, "name");
        let desc = s(t, "description");
        let build = name == "build" || name.starts_with("build_");
        let schema = &t["inputSchema"];
        let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let mut params = String::new();
        for (p, d) in schema["properties"].as_object().into_iter().flatten() {
            let ty = d["type"].as_str().map(String::from).or_else(|| d["enum"].as_array().map(|_| "enum".into())).unwrap_or_else(|| "any".into());
            let choices = d["enum"].as_array().map(|e| format!(" ({})", e.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))).unwrap_or_default();
            params.push_str(&format!(r#"<tr><td class="mono">{}</td><td class="muted">{}{}</td><td>{}</td><td class="wrap muted">{}</td></tr>"#, esc(p), esc(&ty), esc(&choices), if required.contains(&p.as_str()) { "required" } else { "" }, esc(s(d, "description"))));
        }
        let routes_of = route_of.get(name).map(|r| r.iter().map(|p| format!(r#"<span class="mono">{}</span>"#, esc(p))).collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "MCP tools/call".into());
        tools.push_str(&format!(
            r#"<details class="fn" id="tool-{}"><summary><span class="tk">{}</span><b class="mono">{}</b><span class="muted">{}</span></summary><p class="muted" style="margin:8px 0;white-space:pre-wrap">{}</p><div class="muted" style="font-size:var(--t-foot);margin-bottom:8px">REST: {routes_of}</div>{}</details>"#,
            esc(name), dev_chips(!build), esc(name), esc(s(t, "title")), esc(desc),
            if params.is_empty() { String::new() } else { format!(r#"<div class="scroll"><table><thead><tr><th>Argument</th><th>Type</th><th></th><th>What it is</th></tr></thead><tbody>{params}</tbody></table></div>"#) },
        ));
    }

    let compat_html = r#"<p>Existing tool names (such as <span class="mono">search_pools</span>, <span class="mono">gas_prices</span>, or <span class="mono">build_swap</span>) still work over MCP and at <span class="mono">/api/v1/tools/{name}</span> with the same output. New features are added as grouped actions only; use <span class="mono">find_tool</span> or <span class="mono">GET /api/v1/tools</span> to see every group and action.</p>"#.to_string();

    let faq: String = FAQ.iter().map(|(q, a)| format!(r#"<details class="faq"><summary>{}</summary><p>{}</p></details>"#, esc(q), esc(a))).collect();
    let contact = r##"<p>Write to <a href="mailto:hello@btb.finance">hello@btb.finance</a>. Read the <a href="/terms">Terms</a>, the <a href="/risk">Risks</a> and the <a href="/privacy">Privacy</a> page.</p>"##;

    // ---- assemble: the index, then every section ----
    struct Out<'a> { group: &'a str, id: String, title: String, summary: String, body: String }
    let mut all: Vec<Out> = MANUAL.iter().map(|m| Out { group: m.group, id: m.id.into(), title: m.title.into(), summary: m.summary.into(), body: m.body.into() }).collect();
    all.push(Out { group: "For developers and AI", id: "connect".into(), title: "Connect your AI".into(), summary: "One address, any app that speaks MCP.".into(), body: connect });
    all.push(Out { group: "For developers and AI", id: "routes".into(), title: "REST routes".into(), summary: "The same tools over plain HTTP.".into(), body: routes });
    all.push(Out { group: "For developers and AI", id: "tools".into(), title: "Tools".into(), summary: "Grouped tools and find_tool.".into(), body: tools });
    all.push(Out { group: "For developers and AI", id: "older-names".into(), title: "Older names still work".into(), summary: "Compatible names over MCP and /api/v1/tools/{name}.".into(), body: compat_html });
    all.push(Out { group: "Help", id: "faq".into(), title: "Questions".into(), summary: String::new(), body: faq });
    all.push(Out { group: "Help", id: "contact".into(), title: "Contact".into(), summary: String::new(), body: contact.into() });

    let mut nav = String::new();
    let mut last = "";
    let mut open = false;
    for o in &all {
        if o.group != last {
            if open { nav.push_str("</div>"); }
            nav.push_str(&format!(r#"<div class="dgroup"><div class="dg">{}</div>"#, esc(o.group)));
            last = o.group;
            open = true;
        }
        nav.push_str(&format!(r##"<a href="#{}">{}</a>"##, o.id, esc(&o.title)));
    }
    if open { nav.push_str("</div>"); }
    let sections: String = all.iter().map(|o| format!(r#"<section class="dsec" id="{}"><h2>{}</h2>{}{}</section>"#, o.id, esc(&o.title), if o.summary.is_empty() { String::new() } else { format!(r#"<p class="lead">{}</p>"#, esc(&o.summary)) }, o.body)).collect();
    let body = format!(
        r##"{STYLE}<div class="docs" id="docs"><aside class="dtoc"><label for="dq" class="vh">Search the docs</label><input id="dq" class="dq" type="search" placeholder="Search the docs" autocomplete="off"><nav class="dnav" aria-label="Docs sections">{nav}</nav></aside>
<details class="dtoc-m"><summary>Sections</summary><input class="dq" type="search" placeholder="Search the docs" aria-label="Search the docs" autocomplete="off"><nav class="dnav" aria-label="Docs sections mobile">{nav}</nav></details>
<article class="dbody"><h1 class="vh">BTB Documentation</h1>{sections}<p id="dnone" class="muted" hidden>Nothing in the docs matches that.</p></article></div>"##
    );
    if let Ok(mut g) = BODY_CACHE.write() {
        if g.len() > 64 {
            g.clear();
        }
        g.insert(base, body.clone());
    }
    ok(pg.render(&body), "public, max-age=60")
}

const STYLE: &str = r#"<style>
.docs{display:grid;grid-template-columns:230px minmax(0,1fr);gap:24px;align-items:start;padding:12px 0 24px}
.dtoc{position:sticky;top:68px;max-height:calc(100vh - 84px);overflow:auto;padding-bottom:12px}
.dtoc input,.dtoc-m input{width:100%;height:38px;border-radius:10px;background:var(--card);border:1px solid var(--line2);color:var(--text);padding:0 12px;font:inherit;margin-bottom:8px}
.dgroup{margin-top:12px}.dg{font-size:var(--t-foot);font-weight:600;color:var(--mute);padding:0 10px 4px}
.dnav a{display:block;padding:7px 10px;border-radius:8px;color:var(--soft);font-size:var(--t-sub);line-height:1.35}.dnav a:hover{background:var(--card);color:var(--text)}.dnav a.on{background:var(--card2);color:var(--text);font-weight:600}
.dtoc-m{display:none;background:var(--card);border:1px solid var(--line);border-radius:12px;padding:0 12px;margin:0 0 12px}.dtoc-m summary{display:flex;justify-content:space-between;align-items:center;height:44px;cursor:pointer;list-style:none;font-weight:600}.dtoc-m summary::-webkit-details-marker{display:none}.dtoc-m[open] summary{border-bottom:1px solid var(--line);margin-bottom:8px}.dtoc-m .dnav{max-height:50vh;overflow:auto;padding-bottom:8px}
.dbody{min-width:0}
.dsec{padding:0 0 20px;margin:0 0 20px;border-bottom:1px solid var(--line);scroll-margin-top:72px}.dsec[hidden]{display:none}
.dsec h2{font-size:var(--t-title2);margin:0 0 4px;letter-spacing:var(--tight)}.dsec h3{font-size:var(--t-head);margin:24px 0 4px}
.dsec .lead{color:var(--soft);margin:0 0 16px;font-size:var(--t-head)}
.dsec p,.dsec li{line-height:1.65;font-size:var(--t-head)}.dsec p{margin:12px 0}.dsec ul,.dsec ol{margin:12px 0;padding-left:24px;display:grid;gap:8px}
.dsec table{width:100%;margin:12px 0;table-layout:auto}.dsec td,.dsec th{vertical-align:top;white-space:normal;overflow-wrap:anywhere}.dsec td:first-child{white-space:nowrap}.dsec .scroll table{margin:0}
.cblock{position:relative;margin:8px 0}.cblock pre{margin:0;padding:12px 76px 12px 16px;background:var(--card);border:1px solid var(--line);border-radius:12px;overflow-x:auto;font-family:var(--mono);font-size:var(--t-sub);line-height:1.5;white-space:pre-wrap;overflow-wrap:anywhere}
.cbtn{position:absolute;right:8px;top:8px;height:30px!important;padding:0 12px;border-radius:8px;background:var(--card2);border:1px solid var(--line2);color:var(--text);font:inherit;font-size:var(--t-foot);font-weight:600;cursor:pointer}
.tq{width:100%;height:42px;border-radius:12px;background:var(--card);border:1px solid var(--line2);color:var(--text);padding:0 12px;font:inherit;margin:8px 0 12px}
.fn{border:1px solid var(--line);border-radius:12px;padding:0 16px;margin:8px 0;background:var(--card)}.fn[hidden]{display:none}.fn summary{display:flex;flex-wrap:wrap;gap:4px 12px;align-items:baseline;padding:12px 0;cursor:pointer;list-style:none}.fn summary::-webkit-details-marker{display:none}.fn summary b{font-size:var(--t-sub)}.fn[open] summary{border-bottom:1px solid var(--line);margin-bottom:8px}
.tk{font-size:var(--t-foot);font-weight:600;color:var(--mute);background:var(--card2);padding:2px 8px;border-radius:6px}
.faq{border-bottom:1px solid var(--line);padding:0}.faq summary{padding:16px 0;cursor:pointer;font-weight:600;list-style:none}.faq summary::-webkit-details-marker{display:none}.faq p{margin:0 0 16px}
@media (max-width:1000px){.docs{grid-template-columns:minmax(0,1fr);gap:0}.dtoc{display:none}.dtoc-m{display:block}.dsec h2{font-size:var(--t-title2)}.dsec td:first-child{white-space:normal}.dsec :is(th,td):first-child{overflow-wrap:break-word;min-width:5.5em}.dtoc-m .dnav{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 12px}}
</style>"#;

const JS: &str = r##"(function(){var r=document.getElementById('docs');if(!r||r.dataset.init)return;r.dataset.init='1';
var qs=r.parentNode.querySelectorAll('.dq'),secs=[].slice.call(r.querySelectorAll('.dsec'));
function filter(v){v=v.toLowerCase().trim();var any=false;secs.forEach(function(s){var hit=!v||s.textContent.toLowerCase().indexOf(v)>=0;s.hidden=!hit;if(hit)any=true});
 r.parentNode.querySelectorAll('.dnav a').forEach(function(a){var s=document.getElementById(a.getAttribute('href').slice(1));a.hidden=!!(s&&s.hidden)});
 r.parentNode.querySelectorAll('.dgroup').forEach(function(g){var vis=[].some.call(g.querySelectorAll('a'),function(a){return !a.hidden});g.hidden=!vis});
 document.getElementById('dnone').hidden=any}
[].forEach.call(qs,function(q){q.addEventListener('input',function(){[].forEach.call(qs,function(o){if(o!==q)o.value=q.value});filter(q.value)})});
var tq=document.getElementById('tq');if(tq)tq.addEventListener('input',function(){var v=tq.value.toLowerCase().trim();document.querySelectorAll('details.fn').forEach(function(d){d.hidden=!!v&&d.textContent.toLowerCase().indexOf(v)<0})});
// The current section is marked in the index as you read.
function mark(id){r.parentNode.querySelectorAll('.dnav a').forEach(function(a){a.classList.toggle('on',a.getAttribute('href')==='#'+id)})}
if('IntersectionObserver' in window){var io=new IntersectionObserver(function(es){es.forEach(function(e){if(e.isIntersecting)mark(e.target.id)})},{rootMargin:'-80px 0px -70% 0px'});secs.forEach(function(s){io.observe(s)})}
// A tool link from the routes table opens that tool.
function openTool(){var h=location.hash.slice(1);if(h.indexOf('tool-')===0){var d=document.getElementById(h);if(d&&d.tagName==='DETAILS'){d.open=true;d.scrollIntoView()}}}
addEventListener('hashchange',openTool);openTool();
// Picking a section from the phone index closes it.
r.parentNode.querySelectorAll('.dtoc-m .dnav a').forEach(function(a){a.addEventListener('click',function(){var d=document.querySelector('.dtoc-m');if(d)d.open=false})});
})();"##;
