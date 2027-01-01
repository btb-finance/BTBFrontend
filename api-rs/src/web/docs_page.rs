//! The Docs page (`/docs`): a manual with an index on the left and search, one section per feature, an FAQ, and at the end the
//! list of every call generated from the service itself. Set up steps are on `/developers`, prices on `/pricing`.

use super::*;

struct Section {
    group: &'static str,
    id: &'static str,
    title: &'static str,
    body: &'static str,
}

const MANUAL: &[Section] = &[
    Section { group: "Start here", id: "overview", title: "What BTB Finance is", body: r##"
<p>BTB Finance helps you find liquidity pools, judge their risk, add liquidity, manage positions, swap and bridge. Everything runs on live data, and every number on the site comes from the same tools that AI agents call over the API.</p>
<p>BTB never holds your funds or your keys. Every action is built as transactions and a sign link, and you confirm in your own wallet.</p>"## },
    Section { group: "Start here", id: "getting-started", title: "Getting started", body: r##"
<ol>
<li>Open <a href="/pools">Pools</a>. You can browse, filter and simulate without a wallet.</li>
<li>Press Connect at the top to use your own wallet. Browser wallets and WalletConnect both work. You can also paste any address to look at its positions.</li>
<li>Pick a pool and press Add LP, or open Portfolio to see what you hold.</li>
</ol>
<p>Signing always happens in your wallet. If your wallet is a Safe, BTB gives you a sign link that proposes the transaction to the Safe, and the other owners sign there.</p>"## },
    Section { group: "Start here", id: "quick-start", title: "Quick start for the API", body: r##"
<h3>1. Make a call</h3>
<p>You need no key to try it:</p>
<div class="copybox"><pre class="code" id="qs1">curl -s "{BASE}/api/v1/token/onchain_price?chain=base&amp;token=WETH"</pre><button data-copy="qs1">Copy</button></div>
<h3>2. See the answer</h3>
<pre class="code dans">{ANSWER}</pre>
<p>This example is shortened. Every answer is JSON.</p>
<h3>3. Get a free key</h3>
<p>Without a key you can make 20 calls a minute, with a free key 120. Make one on <a href="/account">your account page</a> and send it with each call:</p>
<div class="copybox"><pre class="code" id="qs2">curl -s {BASE}/api/v1/pool/top \
  -H 'content-type: application/json' -H 'x-api-key: btb_...' \
  -d '{"chain": "base", "sortBy": "fees", "maxRisk": "B", "limit": 5}'</pre><button data-copy="qs2">Copy</button></div>
<h3>If something is wrong</h3>
<p>The answer has an <code>error</code> with a <code>message</code> that says what to change. Code 429 or 402 means too many calls in this minute: wait as long as the message says, or use a key.</p>
<h3>Next</h3>
<ul>
<li>Use it in Claude, ChatGPT or Cursor: <a href="/developers">add BTB to your AI app</a>.</li>
<li>Get new prices sent to your server: <a href="#webhooks">Webhooks</a>.</li>
<li>Look up a call: <a href="#tools">Every call</a>.</li>
</ul>"## },
    Section { group: "Start here", id: "chains-dexes", title: "Supported chains and DEXes", body: r##"
<table><thead><tr><th>Action</th><th>Where</th></tr></thead><tbody>
<tr><td>Browse pools and risk</td><td>50+ chains, with live prices for pools that have $10K or more in liquidity.</td></tr>
<tr><td>Add and manage liquidity</td><td>Uniswap V3 and its forks (PancakeSwap, SushiSwap, Giga), Aero (formerly Aerodrome) and Slipstream, UP and Ramses, on Ethereum, Base, BNB Chain, Arbitrum, Optimism, Polygon, Avalanche, Unichain, Robinhood Chain and Arc.</td></tr>
<tr><td>Swap</td><td>KyberSwap on EVM chains, Jupiter on Solana.</td></tr>
<tr><td>Bridge</td><td>LI.FI, from one chain to another in one signature.</td></tr>
</tbody></table>
<p>A few kinds of pools, such as Alandale's, are listed with their data but cannot be added to here yet. Those pools have no Add LP button.</p>"## },
    Section { group: "How to", id: "revoke", title: "Take back token permissions", body: r##"
<p>When you use an app, it gets permission to spend a token from your wallet. Old permissions stay until you take them back.</p>
<ol>
<li>Open <a href="/portfolio">Portfolio</a> with your wallet and open <b>Who can spend my tokens</b>, near the bottom.</li>
<li>Each network has its own box. Tick the permissions you want to end, or tick none to end all of them.</li>
<li>Press the Revoke button of that network and sign. One signature holds up to 40.</li>
</ol>
<p>With a Safe, all of them become one Safe transaction on that network, and the other owners sign it there. Your tokens do not move. An app asks for permission again the next time you use it.</p>
<p>Some tokens give an app access in their own code. Nobody can take that back, so they are not in the list.</p>
<h3>With the API</h3>
<div class="copybox"><pre class="code" id="hw1">curl -s {BASE}/api/v1/build/revoke \
  -H 'content-type: application/json' \
  -d '{"chain": "base", "wallet": "0xYourWallet", "all": true}'</pre><button data-copy="hw1">Copy</button></div>
<p>The answer has a <code>signLink</code>. Open it to check and sign.</p>"## },
    Section { group: "How to", id: "check-lp", title: "Check if your LP earns fees", body: r##"
<p>A position earns fees only while the price is inside its range.</p>
<ol>
<li>Open <a href="/lp-check">LP check</a> and paste a wallet address. You do not need to connect.</li>
<li>Press <b>Check</b>. You see which positions are out of range, how much money earns nothing, and how far the price must move to come back.</li>
<li>For a message when it happens again, set an <a href="/alerts">alert</a>.</li>
</ol>
<h3>With the API</h3>
<div class="copybox"><pre class="code" id="hw2">curl -s {BASE}/api/v1/wallet/positions \
  -H 'content-type: application/json' \
  -d '{"wallet": "0xYourWallet", "chain": "base"}'</pre><button data-copy="hw2">Copy</button></div>
<p>Each position has <code>inRange</code>, and <code>totals</code> has <code>outOfRange</code> and <code>outOfRangeUsd</code>.</p>"## },
    Section { group: "How to", id: "see-wallet", title: "See everything in a wallet", body: r##"
<ol>
<li>Open <a href="/portfolio">Portfolio</a> and connect, or paste any address.</li>
<li>You see tokens, pools, deposits, loans and rewards to collect, on all networks together.</li>
</ol>
<h3>With the API</h3>
<div class="copybox"><pre class="code" id="hw3">curl -s {BASE}/api/v1/wallet/overview \
  -H 'content-type: application/json' \
  -d '{"wallet": "0xYourWallet"}'</pre><button data-copy="hw3">Copy</button></div>
<p>A wallet is read in full once an hour, and <code>dataAge</code> says how old that read is. Use <code>wallet/tokens</code> for the tokens only.</p>"## },
    Section { group: "How to", id: "best-yield", title: "Find the best rate for a token", body: r##"
<ol>
<li>Open <a href="/earn">Earn</a> and pick your token and network.</li>
<li>Look at the 30 day rate too, not only the rate of today. A high rate often falls back.</li>
<li>Where BTB can build the deposit, press Deposit and sign.</li>
</ol>
<h3>With the API</h3>
<div class="copybox"><pre class="code" id="hw4">curl -s {BASE}/api/v1/yield/compare \
  -H 'content-type: application/json' \
  -d '{"token": "USDC", "chain": "base", "limit": 5}'</pre><button data-copy="hw4">Copy</button></div>
<p><code>baseApyPct</code> is paid in the token itself. <code>rewardApyPct</code> is paid in another token and can stop. <code>steady</code> is false when the rate jumped.</p>"## },
    Section { group: "Pools and liquidity", id: "pools", title: "Pools", body: r##"
<p>The list can be filtered by chain, DEX, risk, minimum TVL, stable pairs and real world assets, and sorted by fees, APR or TVL. Each pool card shows APR, TVL and 24 hour fees.</p>
<ul>
<li><b>Risk grade</b>, from A (lowest risk) to E, built from liquidity, age, token safety and how the APR is made. Open a pool to see the reasons.</li>
<li><b>APR</b> is a yearly percentage. "Measured range APR" is what a range of plus or minus 5% really earned over recent days. Prefer it to the base APR, and treat anything above 200% as unlikely to last.</li>
<li><b>Add LP</b> opens the deposit page. <b>Simulate</b> opens the simulator next to the list: what each range width would earn for an amount.</li>
</ul>"## },
    Section { group: "Pools and liquidity", id: "add-liquidity", title: "Add liquidity", body: r##"
<ol>
<li><b>Choose a range.</b> Pick a preset (plus or minus 1%, 2%, 5%, 10%, 25% or Full), or type your own minimum and maximum price. Each preset shows the fee APR it should earn.</li>
<li><b>Enter an amount.</b> Type either token and the other is filled in for the range. Balances and dollar values show next to each box.</li>
<li><b>Review the estimate.</b> Fees per day, month and year for your deposit, with time in range and the loss at a typical price move under Risk and details.</li>
<li><b>Confirm.</b> The approvals and the deposit go to your wallet together where it supports batching, otherwise one after another.</li>
</ol>
<p>If your wallet lacks the second token, the button reads Swap and add liquidity and does both steps. If your tokens are on another chain, use Bring funds from another chain to bridge them first.</p>
<p>A narrow range earns more while the price stays inside it and earns nothing when it leaves. A wider range earns less and moves out of range more slowly. A single sided deposit is only possible when the range sits on one side of the current price.</p>"## },
    Section { group: "Pools and liquidity", id: "manage", title: "Manage positions", body: r##"
<p>In Portfolio, press Manage next to a position. A side panel opens; close it with the X, Esc or a click outside. Taking out liquidity and closing a position each take one confirmation in your wallet.</p>
<ul>
<li><b>Collect fees</b> without touching the liquidity.</li>
<li><b>Remove</b> 25%, 50% or 75%, or <b>remove all and close</b>. The minimum you receive is worked out from a dry run of the removal.</li>
<li><b>Claim and unstake</b> for positions staked in a gauge.</li>
</ul>
<p>Management works for Uniswap V3 style, Slipstream, QuickSwap and Metric positions. Positions held by a smart wallet, and Ramses, Alandale, Uniswap V4 and Giga farm positions, show no buttons yet. Tokens come back as the wrapped token, such as WETH. To rebalance, remove everything and add liquidity again at a new range.</p>"## },
    Section { group: "Pools and liquidity", id: "earn", title: "Earn", body: r##"
<p>Pick a token and a chain and Earn ranks lending markets, vaults, savings and staking, with pools after them. Where a one tap deposit exists (Aave V3 and V4, Morpho and other vaults) the Deposit button builds the steps for your wallet. Other markets show their rate only.</p>"## },
    Section { group: "Swap and tokens", id: "swap", title: "Swap and bridge", body: r##"
<ul>
<li><b>Swap</b> finds the best KyberSwap price on the chain you hold the token on. The 1% BTB fee is already taken from what you receive and is shown under Fees and network. The price is refreshed when you sign, and the approval and the swap are sent together where your wallet supports it.</li>
<li><b>Bridge</b> sells a token on one chain and delivers any token on another through LI.FI, in one signature. The page shows what arrives, the minimum, the fees and the estimated time.</li>
<li>On Solana, swaps run through Jupiter.</li>
</ul>"## },
    Section { group: "Swap and tokens", id: "scan", title: "Token check", body: r##"
<p>Paste a name or address in <a href="/scan">Token check</a>. The check looks for honeypots, taxes and what the owner can do, and shows the newest full scan if one ran in the last 24 hours. A clean result lowers the risk, it does not remove it.</p>"## },
    Section { group: "Swap and tokens", id: "allocate", title: "Aero votes", body: r##"
<p><a href="/allocate">Aero votes</a> ranks Aero gauges for an amount of sAERO, or for the sAERO in your wallet, and shows the best split with the APR and dollars per day for each. You can change your votes there and claim what they earned.</p>"## },
    Section { group: "BTB", id: "mine", title: "Weekly rewards", body: r##"
<p>BTB shares the revenue from its fees with the people who use the app. XP earned during a week sets your share, paid in BTB every Friday. See yours in <a href="/mine">Rewards</a>.</p>
<p>You earn XP with a daily check in (with $1 or more in a pool), 1 XP a day for every 100 BTB in your wallet on Ethereum (from your second check in day in a row, at most 10,000 XP a day), and 100 XP for each swap, bridge or other transaction, up to 20 a day. You also get 10% of the XP of friends you invite.</p>
<p>From January 1, 2027, a wallet also gets 10 XP a day when its portfolio is looked up, here, in the API or in an AI app. BTB is sent once your balance reaches 1,000 BTB; smaller amounts are kept and grow week by week. If a whole week passes without a check in or any XP of your own, the balance that is still waiting goes back to everyone.</p>
<p>Mining BTB is not open yet.</p>"## },
    Section { group: "BTB", id: "ask", title: "Ask BTB", body: r##"
<p><a href="/ask">Ask BTB</a> answers any question in plain words. For pools, tokens, prices, positions and swaps it uses the same tools as the API, so the numbers are real, and it says which model is answering if you ask.</p>
<ul>
<li><b>Charts</b> are drawn from the tools' own data: pools ranked by fees or APR, yields, lending rates, what a wallet holds, and how a range holds up against price moves. Each has Copy data and a link to the page behind it.</li>
<li><b>Approval cards</b> appear when you ask for a swap, bridge, deposit or loan. They show what will change in your wallet, the fees, the timing and the dry run, then Cancel or Sign in wallet. The agent never signs anything itself.</li>
<li><b>My wallet</b> lets the agent use your connected wallet. Switch it off to ask without sharing it.</li>
<li>It runs on free AI models, so an answer can take a little longer, and a busy model is replaced automatically. The ring shows how much of the model's memory the chat has used.</li>
<li>Chats are saved for 90 days on your wallet account if you signed in, or on this device if you did not. Delete one or all in History. Free models may log questions, so do not paste private keys or seed phrases.</li>
</ul>"## },
    Section { group: "BTB", id: "fees-security", title: "Fees and security", body: r##"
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
    ("Where does the data come from?", "Pool state is read from the chain through a pool of public nodes, and pool lists come from public indexes. Prices come from on chain pools."),
];

/// One call of each group with what it really answered, fields left out to keep it short.
#[derive(serde::Deserialize)]
struct Example { group: String, path: String, body: String, answer: String }
static EXAMPLES: std::sync::LazyLock<Vec<Example>> = std::sync::LazyLock::new(|| serde_json::from_str(include_str!("../../assets/doc_examples.json")).expect("doc_examples.json"));

pub async fn docs(h: HeaderMap) -> Response {
    static BODY_CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, String>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    // The same page for everyone: it is cached as public, so nothing about the caller's wallet may be in it.
    let mut pg = Page::new("BTB Docs: App Guide, DeFi API and MCP Server", "docs", None);
    pg.desc = Some("How to use BTB: check your LP, find the best yield, read any wallet, and call the DeFi API or MCP server from your app or AI. With examples to copy.");
    pg.tools.extend(["GET /api/v1", "tools/list"]);
    pg.extra_js = Some(JS);
    let base = crate::base_url(&h);
    if let Some(hit) = BODY_CACHE.read().ok().and_then(|g| g.get(&base).cloned()) {
        return ok(pg.render(&hit), "public, max-age=60");
    }
    let cat = crate::rest_catalog(&base);
    let route_of: HashMap<String, Vec<String>> = cat["routes"].as_array().into_iter().flatten().fold(HashMap::new(), |mut m, r| {
        m.entry(s(r, "tool").to_string()).or_default().push(s(r, "path").to_string());
        m
    });

    // Every call once, in its group: its address, its arguments, and its other names.
    let mut tools = String::from(r##"<p>Call them over MCP, or with GET or POST at the address shown. Send your key as <span class="mono">x-api-key</span>. The same list as JSON: <a href="/api/v1/tools">/api/v1/tools</a>.</p><i id="routes"></i><i id="older-names"></i><label for="tq" class="vh">Find a call</label><input id="tq" class="tq" type="search" placeholder="Find a call: swap, pool, wallet" autocomplete="off">"##);
    for g in crate::registry_tools::GROUPS {
        tools.push_str(&format!(r#"<details class="fg" id="tool-{}"><summary>{}</summary>"#, g.name, esc(g.title)));
        if let Some(x) = EXAMPLES.iter().find(|x| x.group == g.name) {
            tools.push_str(&format!(
                r#"<div class="copybox"><pre class="code" id="eg-{0}">curl -s {1}/api/v1/{2} \
  -H 'content-type: application/json' \
  -d '{3}'</pre><button data-copy="eg-{0}">Copy</button></div><p class="muted">A real answer of January 1, 2027, shortened:</p><pre class="code dans">{4}</pre><h3>Calls</h3>"#,
                g.name, esc(&base), x.path, esc(&x.body), esc(&x.answer),
            ));
        } else if g.name == "manage" {
            tools.push_str(r##"<p>These calls save something in your account, so they need your key. <a href="#webhooks">Webhooks</a> has an example.</p>"##);
        }
        for a in crate::registry_tools::group_actions(g.name) {
            let schema = crate::registry_tools::legacy_schema(a.legacy);
            let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            let mut params = String::new();
            for (p, d) in schema["properties"].as_object().into_iter().flatten() {
                let ty = d["type"].as_str().map(String::from).or_else(|| d["enum"].as_array().map(|_| "enum".into())).unwrap_or_else(|| "any".into());
                let choices = d["enum"].as_array().map(|e| format!(" ({})", e.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))).unwrap_or_default();
                params.push_str(&format!(r#"<tr><td class="mono">{}</td><td class="muted">{}{}{}</td><td class="wrap muted">{}</td></tr>"#, esc(p), esc(&ty), esc(&choices), if required.contains(&p.as_str()) { ", required" } else { "" }, esc(s(d, "description"))));
            }
            let also: String = std::iter::once(format!("/api/v1/tools/{}", a.legacy)).chain(route_of.get(a.legacy).into_iter().flatten().cloned()).map(|p| format!(r#"<span class="mono">{}</span>"#, esc(&p))).collect::<Vec<_>>().join(", ");
            // A call may share its name with its group; the group's heading keeps that address.
            let id = if crate::registry_tools::is_group(a.legacy) { String::new() } else { format!(r#" id="tool-{}""#, a.legacy) };
            tools.push_str(&format!(
                r#"<details class="fn"{id}><summary><b class="mono">/api/v1/{}/{}</b><span class="muted">{}</span></summary>{}<p class="muted">Also {also}</p></details>"#,
                a.group, a.action, esc(a.summary),
                if params.is_empty() { String::new() } else { format!(r#"<div class="scroll"><table><thead><tr><th>Argument</th><th>Type</th><th>What it is</th></tr></thead><tbody>{params}</tbody></table></div>"#) },
            ));
        }
        tools.push_str("</details>");
    }

    let faq: String = FAQ.iter().map(|(q, a)| format!(r#"<details class="faq"><summary>{}</summary><p>{}</p></details>"#, esc(q), esc(a))).collect();
    let contact = r##"<p>Write to <a href="mailto:hello@btb.finance">hello@btb.finance</a>. Read the <a href="/terms">Terms</a>, the <a href="/risk">Risks</a> and the <a href="/privacy">Privacy</a> page.</p>"##;

    // ---- assemble: the index, then every section ----
    struct Out<'a> { group: &'a str, id: String, title: String, body: String }
    let mut all: Vec<Out> = MANUAL.iter().map(|m| Out { group: m.group, id: m.id.into(), title: m.title.into(), body: m.body.replace("{BASE}", &esc(&base)).replace("{ANSWER}", &esc(&EXAMPLES[0].answer)) }).collect();
    all.push(Out { group: "API", id: "webhooks".into(), title: "Webhooks".into(), body: webhooks(&base) });
    all.push(Out { group: "API", id: "tools".into(), title: "Every call".into(), body: tools });
    all.push(Out { group: "Help", id: "faq".into(), title: "Questions".into(), body: faq });
    all.push(Out { group: "Help", id: "contact".into(), title: "Contact".into(), body: contact.into() });

    let mut nav = String::new();
    let mut last = "";
    let mut open = false;
    for o in &all {
        if o.group != last {
            if open { nav.push_str("</div></div>"); }
            nav.push_str(&format!(r#"<div class="dgroup"><div class="dg">{}</div><div class="dl">"#, esc(o.group)));
            last = o.group;
            open = true;
        }
        nav.push_str(&format!(r##"<a href="#{}">{}</a>"##, o.id, esc(&o.title)));
    }
    if open { nav.push_str("</div></div>"); }
    let sections: String = all.iter().map(|o| format!(r#"<section class="dsec" id="{}"><h2>{}</h2>{}</section>"#, o.id, esc(&o.title), o.body)).collect();
    let body = format!(
        r##"{STYLE}<div class="docs" id="docs"><aside class="dtoc"><label for="dq" class="vh">Search the docs</label><input id="dq" class="dq" type="search" placeholder="Search the docs" autocomplete="off"><nav class="dnav" aria-label="Docs sections">{nav}</nav></aside>
<div class="dtoc-m"><input class="dq" type="search" placeholder="Search the docs" aria-label="Search the docs" autocomplete="off"><nav class="dnav" aria-label="Docs sections mobile">{nav}</nav><p class="muted dnone" hidden>Nothing in the docs matches that.</p></div>
<article class="dbody"><h1 class="sr">BTB Documentation</h1><a class="dback" href="/docs"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="m14.5 5-7 7 7 7"/></svg>All topics</a>{sections}<p class="muted dnone" hidden>Nothing in the docs matches that.</p></article></div>"##
    );
    if let Ok(mut g) = BODY_CACHE.write() {
        if g.len() > 64 {
            g.clear();
        }
        g.insert(base, body.clone());
    }
    ok(pg.render(&body), "public, max-age=60")
}

/// Limits, prices and the list of calls come from the webhooks themselves, so this page cannot say something else.
fn webhooks(base: &str) -> String {
    let fast: Vec<String> = crate::webhooks::feeds().filter(|f| f.1 < 60).map(|f| format!("<code>{}</code>", f.0)).collect();
    let rest: Vec<String> = crate::webhooks::feeds().filter(|f| f.1 >= 60).map(|f| format!("<code>{}</code>", f.0)).collect();
    format!(r##"<p>Your server gets new prices and rates each time they change, so your app stays up to date without asking again and again.</p>
<h3>Start</h3>
<ol>
<li>Get a free key on <a href="/account">your account page</a>. Webhooks do not work without a key.</li>
<li>Name a data call, its arguments and the https address of your server:</li>
</ol>
<div class="copybox"><pre class="code" id="wh1">curl -s {base}/api/v1/webhooks \
  -H 'content-type: application/json' -H 'x-api-key: btb_...' \
  -d '{{"tool": "token/onchain_price", "args": {{"chain": "base", "token": "WETH"}}, "url": "https://your-server.com/btb", "everySeconds": 60, "minChangePct": 0.2}}'</pre><button data-copy="wh1">Copy</button></div>
<p>The first message comes at once as a test. Your server must answer with a 2xx code within 10 seconds, or the webhook is not saved. The answer holds the <code>secret</code>, shown only once: keep it.</p>
<h3>Settings</h3>
<table><thead><tr><th>Name</th><th>What it does</th></tr></thead><tbody>
<tr><td class="mono">everySeconds</td><td>The shortest time between two messages, 60 if you leave it out.</td></tr>
<tr><td class="mono">minChangePct</td><td>Leaves out moves smaller than this percentage.</td></tr>
<tr><td class="mono">watch</td><td>Only these fields count as a change, for example <code>["priceUsd"]</code>.</td></tr>
</tbody></table>
<h3>What your server gets</h3>
<div class="copybox"><pre class="code" id="wh2">{{
  "event": "data.updated",
  "webhookId": "wh_...",
  "deliveryId": "dl_...",
  "sentAt": "2027-01-01T12:00:00Z",
  "tool": "token/onchain_price",
  "args": {{"chain": "base", "token": "WETH"}},
  "data": {{ the same answer as the API call }}
}}</pre><button data-copy="wh2">Copy</button></div>
<p>To check that a message is ours, make the hex HMAC SHA-256 of the time in <code>x-btb-timestamp</code>, a dot and the body, with your secret. It must equal <code>x-btb-signature</code>. <a href="/developers/examples#webhooks">Code to copy</a></p>
<h3>What you can watch</h3>
<p><b>Every 10 seconds at most:</b> {fast}</p>
<p><b>Every 60 seconds at most:</b> {rest}</p>
<h3>Price and limits</h3>
<ul>
<li>{free} messages a day are free, for all your webhooks together. After that one message costs {price} from your balance. A message that does not arrive costs nothing.</li>
<li>One account can have {most} webhooks.</li>
<li>If your server does not answer, we try again later with new data. After 3 days without success the webhook stops.</li>
</ul>
<h3>See and delete</h3>
<p><code>GET /api/v1/webhooks</code> shows your webhooks and today's count. <code>DELETE /api/v1/webhooks/ID</code> removes one.</p>
<p>For a message in Telegram, Discord or Slack use an <a href="/alerts">alert</a> instead.</p>"##,
        base = esc(base), fast = fast.join(", "), rest = rest.join(", "), most = crate::webhooks::PER_ACCOUNT,
        free = crate::web::thousands(crate::webhooks::FREE_A_DAY as u64), price = api_pages::call_price(crate::webhooks::PRICE as u64),
    )
}

const STYLE: &str = r#"<style>
.docs{display:grid;grid-template-columns:230px minmax(0,1fr);gap:24px;align-items:start;padding:4px 0 16px}
.dtoc{position:sticky;top:68px;max-height:calc(100vh - 84px);overflow:auto;padding-bottom:12px}
.dtoc input,.dtoc-m input{width:100%;height:38px;border-radius:var(--r-in);background:var(--card);border:1px solid var(--line2);color:var(--text);padding:0 12px;font:inherit;margin-bottom:8px}
.dgroup{margin-top:12px}.dg{font-size:var(--t-foot);font-weight:600;color:var(--mute);padding:0 10px 4px}
.dnav a{display:block;padding:7px 10px;border-radius:var(--r-in);color:var(--soft);font-size:var(--t-sub);line-height:1.35}.dnav a:hover{background:var(--card);color:var(--text)}.dnav a.on{background:var(--card2);color:var(--text);font-weight:600}
.dtoc-m,.dback{display:none}
.dbody{min-width:0}
.dsec{max-width:760px;padding:0 0 16px;margin:0 0 16px;border-bottom:.5px solid var(--sep);scroll-margin-top:72px}.dsec[hidden]{display:none}
.dsec h2{font-size:var(--t-title);margin:0 0 4px;letter-spacing:var(--tight)}.dsec h3{font-size:var(--t-head);margin:14px 0 4px}
.dsec p,.dsec li{line-height:1.55;font-size:var(--t-body);color:var(--soft)}.dsec :is(p,li) b{color:var(--text);font-weight:600}.dsec p{margin:12px 0}.dsec ul,.dsec ol{margin:12px 0;padding-left:24px;display:grid;gap:8px}
.dans{margin:12px 0;padding:14px 18px;border-radius:var(--r);background:var(--card);overflow-x:auto}.fg>h3{margin:10px 0 4px}
.dsec table{width:100%;margin:12px 0;table-layout:auto}.dsec td,.dsec th{vertical-align:top;white-space:normal;overflow-wrap:anywhere}.dsec td:first-child{white-space:nowrap}.dsec .scroll table{margin:0}
.dtoc.dtoc input,.dtoc-m input,.tq{width:100%;height:var(--ctl);box-sizing:border-box;margin:0 0 10px;padding:0 16px;border:0;border-radius:999px;background:var(--fill);color:var(--text);font:inherit}.tq{margin:8px 0 14px}
.dnav{display:block}:is(.fg,.fn)[hidden]{display:none}:is(.fg,.fn,.dsec h3){scroll-margin-top:72px}
/* Calls and questions are rows of one card; a row opens under itself. */
:is(.fg,.faq){background:var(--card);padding:0 18px;border:0}:is(.fg,.faq)+:is(.fg,.faq){box-shadow:inset 0 .5px 0 var(--sep)}:is(.fg,.faq):first-of-type{border-radius:var(--r) var(--r) 0 0}:is(.fg,.faq):last-of-type{border-radius:0 0 var(--r) var(--r)}.faq:first-of-type{margin-top:14px}
:is(.fg,.faq,.fn)>summary{display:flex;align-items:center;gap:12px;min-height:52px;padding:8px 0;box-sizing:border-box;list-style:none;cursor:pointer;font-weight:600;line-height:1.35}:is(.fg,.faq,.fn)>summary::-webkit-details-marker{display:none}:is(.fg,.faq,.fn)>summary::after{content:"";flex:none;margin-left:auto;width:8px;height:8px;border:solid var(--mute);border-width:2px 2px 0 0;transform:rotate(45deg);opacity:.7}:is(.fg,.faq,.fn)[open]>summary::after{transform:rotate(135deg)}.faq p{margin:0 0 16px!important}
main .docs :is(.fg,.faq,.fn)>summary{display:flex!important;color:var(--text);padding-left:0}main .docs .fn>summary .muted{font-family:var(--font);font-weight:400}main .docs .fn{padding:0;border-bottom:0}main .docs .fn .scroll{margin:0 0 8px}main .docs .fn>p{font-size:var(--t-foot)}main .docs :is(.fg,.faq,.fn)>summary::before{content:none}.fn{border-top:.5px solid var(--sep)}.fn>summary{flex-wrap:nowrap;font-weight:400}.fn>summary b{flex:0 1 auto;font-size:var(--t-sub);overflow-wrap:anywhere}.fn>summary .muted{flex:1;min-width:0;font-size:var(--t-foot)}
@media (max-width:1000px){.docs{grid-template-columns:minmax(0,1fr);gap:0;padding-top:4px}.dtoc{display:none}.dtoc-m{display:block}.dsec td:first-child{white-space:normal}.dsec :is(th,td):first-child{overflow-wrap:break-word;min-width:5.5em}
.dtoc-m .dg{margin:0 0 7px;padding:0 18px;font-weight:400}.dtoc-m .dgroup{margin-top:22px}.dtoc-m .dl{border-radius:var(--r);background:var(--card);overflow:hidden}.dtoc-m .dnav a{display:flex;align-items:center;min-height:50px;padding:6px 18px;box-sizing:border-box;border-radius:0;background:none;color:var(--text);font-size:var(--t-body);font-weight:400}.dtoc-m .dnav a[hidden]{display:none}.dtoc-m .dnav a+a{box-shadow:inset 0 .5px 0 var(--sep)}.dtoc-m .dnav a::after{content:"";flex:none;margin-left:auto;width:8px;height:8px;border:solid var(--mute);border-width:2px 2px 0 0;transform:rotate(45deg);opacity:.7}
.dsec{border:0;margin:0}.dback{display:inline-flex;align-items:center;gap:2px;height:44px;margin:0 0 6px -6px;color:var(--blue);font-size:var(--t-body)}.dback svg{width:22px;height:22px}.fn>summary{flex-wrap:wrap;gap:2px 12px;position:relative;padding-right:22px}.fn>summary .muted{flex:1 1 100%}.fn>summary::after{position:absolute;right:2px;top:22px}}
@media (max-width:1000px) and (scripting:enabled){.docs:not(.one) .dbody,.docs.one .dtoc-m,.docs.one .dsec:not(.now){display:none}}
</style>"#;

const JS: &str = r##"(function(){var r=document.getElementById('docs');if(!r||r.dataset.init)return;r.dataset.init='1';
var qs=r.parentNode.querySelectorAll('.dq'),secs=[].slice.call(r.querySelectorAll('.dsec'));
function filter(v){v=v.toLowerCase().trim();var any=false;secs.forEach(function(s){var hit=!v||s.textContent.toLowerCase().indexOf(v)>=0;s.hidden=!hit;if(hit)any=true});
 r.parentNode.querySelectorAll('.dnav a').forEach(function(a){var s=document.getElementById(a.getAttribute('href').slice(1));a.hidden=!!(s&&s.hidden)});
 r.parentNode.querySelectorAll('.dgroup').forEach(function(g){var vis=[].some.call(g.querySelectorAll('a'),function(a){return !a.hidden});g.hidden=!vis});
 r.querySelectorAll('.dnone').forEach(function(d){d.hidden=any})}
[].forEach.call(qs,function(q){q.addEventListener('input',function(){[].forEach.call(qs,function(o){if(o!==q)o.value=q.value});filter(q.value)})});
var tq=document.getElementById('tq');if(tq)tq.addEventListener('input',function(){var v=tq.value.toLowerCase().trim();document.querySelectorAll('.fg').forEach(function(g){var n=0;g.querySelectorAll('details.fn').forEach(function(d){d.hidden=!!v&&d.textContent.toLowerCase().indexOf(v)<0;if(!d.hidden)n++});g.hidden=!n;g.open=!!v&&n>0})});
// The current section is marked in the index as you read.
function mark(id){r.parentNode.querySelectorAll('.dnav a').forEach(function(a){a.classList.toggle('on',a.getAttribute('href')==='#'+id)})}
if('IntersectionObserver' in window){var io=new IntersectionObserver(function(es){es.forEach(function(e){if(e.isIntersecting)mark(e.target.id)})},{rootMargin:'-80px 0px -70% 0px'});secs.forEach(function(s){io.observe(s)})}
// A tool link from the routes table opens that tool.
function openTool(){var h=location.hash.slice(1);if(h.indexOf('tool-')===0){var d=document.getElementById(h);if(d&&d.tagName==='DETAILS'){d.open=true;var g=d.closest('.fg');if(g)g.open=true;d.scrollIntoView()}}}
addEventListener('hashchange',openTool);openTool();
// Set up steps moved to the API page.
if(/^#(connect|claude|chatgpt|claude-code|gemini|grok|vscode|any|rest)$/.test(location.hash))location.replace('/developers'+location.hash);
// A phone shows the list of topics, then one topic at a time.
var small=matchMedia('(max-width:1000px)');
function show(){var e=null;try{e=location.hash.length>1&&document.getElementById(location.hash.slice(1))}catch(_){}var s=e&&e.closest&&e.closest('.dsec');secs.forEach(function(x){x.classList.toggle('now',x===s)});r.classList.toggle('one',!!s);if(small.matches){if(!s||e===s)scrollTo(0,0);else e.scrollIntoView()}}
addEventListener('hashchange',show);show();
r.querySelector('.dback').addEventListener('click',function(e){e.preventDefault();e.stopPropagation();history.pushState({},'','/docs');show()});
})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    /// An example that no longer fits its call would teach people a call that fails.
    #[test]
    fn every_group_has_an_example_that_fits_its_call() {
        for g in crate::registry_tools::GROUPS.iter().filter(|g| g.name != "manage") {
            let x = EXAMPLES.iter().find(|x| x.group == g.name).unwrap_or_else(|| panic!("no example for {}", g.name));
            let a = crate::registry_tools::group_actions(g.name).into_iter().find(|a| x.path == format!("{}/{}", a.group, a.action)).unwrap_or_else(|| panic!("no call {}", x.path));
            let schema = crate::registry_tools::legacy_schema(a.legacy);
            let body: Map<String, Value> = serde_json::from_str(&x.body).unwrap();
            for k in body.keys() { assert!(schema["properties"].get(k).is_some(), "{} has no argument {k}", x.path); }
            for k in schema["required"].as_array().into_iter().flatten() { assert!(body.contains_key(k.as_str().unwrap()), "{} needs {k}", x.path); }
            assert!(serde_json::from_str::<Value>(&x.answer).is_ok());
        }
    }

    #[test]
    fn calls_in_the_manual_exist() {
        for m in MANUAL {
            for p in m.body.split("{BASE}/api/v1/").skip(1) {
                let p: String = p.chars().take_while(|c| c.is_ascii_lowercase() || "_/".contains(*c)).collect();
                assert!(crate::registry_tools::ACTIONS.iter().any(|a| p == format!("{}/{}", a.group, a.action)), "{}: {p}", m.id);
            }
        }
    }
}
