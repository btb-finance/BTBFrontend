//! The legal pages (`/terms`, `/risk`, `/privacy`) and the files crawlers and AI tools read (`/llms.txt`, `/robots.txt`,
//! `/sitemap.xml`), moved over from the old app so it can be switched off. The wording is the old app's, with one change:
//! the privacy page no longer names the old backend host.

use super::*;

const LLMS: &str = include_str!("../../assets/llms.txt");

const STYLE: &str = r#"<style>.lg{max-width:760px;margin:0 auto;padding:8px 2px 32px}.lg h1{font-size:var(--t-title);margin:8px 0 8px}.lg .eye{color:var(--blue);font-weight:600;font-size:var(--t-foot);text-transform:none;letter-spacing:0}.lg .lead{color:var(--soft);line-height:1.55}.lg h2{font-size:var(--t-title3);margin:24px 0 8px}.lg p,.lg li{color:var(--soft);line-height:1.6}.lg ul{padding-left:20px;margin:8px 0}.lg li{margin:8px 0}.lg strong{color:var(--text)}.lg a{color:var(--blue)}</style>"#;

enum B {
    P(&'static str),
    L(&'static [&'static str]),
}

struct Doc {
    eyebrow: &'static str,
    title: &'static str,
    lead: &'static str,
    updated: &'static str,
    sections: &'static [(&'static str, &'static [B])],
}

const MAIL: &str = r#"<a href="mailto:hello@btb.finance">hello@btb.finance</a>"#;

fn render(d: &Doc) -> String {
    let mut h = format!(r#"{STYLE}<article class="lg"><div class="eye">{}</div><h1>{}</h1><p class="lead">{}</p><p class="muted">Last updated {}</p>"#, d.eyebrow, d.title, d.lead, d.updated);
    for (title, blocks) in d.sections {
        h.push_str(&format!("<h2>{title}</h2>"));
        for b in *blocks {
            match b {
                B::P(t) => h.push_str(&format!("<p>{}</p>", t.replace("{MAIL}", MAIL))),
                B::L(items) => h.push_str(&format!("<ul>{}</ul>", items.iter().map(|i| format!("<li>{i}</li>")).collect::<String>())),
            }
        }
    }
    h.push_str(&format!(r#"<p class="muted">Questions: {MAIL}</p></article>"#));
    h
}

fn page(nav_title: &str, canonical: &str, d: &Doc) -> Response {
    let mut pg = Page::new(nav_title, "", None);
    pg.canonical = Some(canonical);
    ok(pg.render(&render(d)), "public, max-age=3600")
}

const PRIVACY: Doc = Doc {
    eyebrow: "Privacy",
    title: "What we store, and why",
    lead: "You can use BTB without an account, name or email: you are a wallet address. Here is what we keep, for how long, and who else sees it.",
    updated: "27 December 2026",
    sections: &[
        ("What we store", &[B::L(&[
            "<strong>Your wallet address</strong> and public blockchain data about it (balances, positions, transactions). This data is public on the blockchain anyway.",
            "<strong>What you do in the app:</strong> your BTB balance, top-ups and charges, auto wallet settings, alerts, position labels, check-ins, quests, points and weekly rewards.",
            "<strong>AI agent chats:</strong> the messages you send the agent and its answers, so the conversation can continue.",
            "<strong>Quest proofs:</strong> the links or handles you submit for a quest.",
            "<strong>Check-in protection:</strong> to stop one person from using many wallets, we keep a one-way hash of your IP address and network, a random id for your browser, and a hash of browser traits. We cannot turn these back into your IP address.",
            "<strong>Push alerts:</strong> if you turn them on, the browser's push address and its browser name.",
            "<strong>Followed pools:</strong> without an account the list stays in your browser and we do not keep it. When you sign in, we keep the pools you follow, the day you followed them and their figures on that day in your account, until you unfollow them.",
            "<strong>Telegram alerts:</strong> if you connect Telegram, the number of that chat, so our bot can write to it. We delete it when you send /stop, disconnect it, block the bot or delete your last alert there, and it is not in our backups.",
            "<strong>API accounts:</strong> if you sign in with Google, your email address. If you sign in with a wallet, its address. Also your keys (only as a hash), top-ups and usage.",
        ])]),
        ("Looking up a wallet, on the site or through the API", &[
            B::P("Anyone can look up a public wallet address, with or without an API key. To answer faster, we keep:"),
            B::L(&[
                "<strong>About the wallet:</strong> its address, the chains it uses, the tokens and vaults it held, whether it uses Aave, and the last answers. If its profit and loss is asked for, also one record a day of its LP value and unclaimed fees.",
                "<strong>About the API caller:</strong> a keyed hash of the IP address, the app name (user agent), the website the call came from, the number of calls and the last tool used. This record does not say which wallets were looked up.",
            ]),
            B::P("<strong>We delete this 30 days after the last request</strong> for that wallet, or the last call from that caller. The cleanup runs once a day. For the first 7 days after a request we refresh the wallet in the background so the next answer is quick. That refresh does not restart the 30 days."),
        ]),
        ("Backups", &[B::P("Once a day we make an encrypted copy of BTB accounts, points, alerts, followed pools, saved agent chats and PSX Lens accounts, so a server failure does not lose them. We keep the newest 30 copies. Something you delete stays in the older copies until newer ones replace them. Wallet lookups and API caller records are not in the copies.")]),
        ("What we do not do", &[B::L(&[
            "We do not ask for your name, email or phone number.",
            "We do not sell your data or use it for advertising.",
            "We never ask for your seed phrase or private key.",
        ])]),
        ("Who else sees it", &[B::L(&[
            "Our backend host stores the data above.",
            "Cloudflare runs our website analytics (counts of visits, without cookies) and the check-in bot protection.",
            "Messages to the AI agent are sent to an AI model provider to write the answer.",
            "If you connect Telegram, Telegram carries the alert messages and sees them.",
            "Blockchain nodes and data providers receive a wallet address when we read its balances, positions and history. These are public RPC nodes and, depending on the request, Alchemy, Blockscout, Krystal, Merkl, Safe and Jupiter.",
            "KyberSwap, LI.FI and Jupiter receive the wallet address when you ask for a swap or a bridge.",
            "Your wallet provider and the DEXes you use have their own privacy policies.",
        ])]),
        ("Your choices", &[B::P("You can use most of BTB without connecting a wallet. You can turn off push alerts in your browser. To ask what we hold about your address, or to delete your agent chats and other app records before then, email {MAIL} with your wallet address (we may ask you to sign a message to prove it is yours). Records on the blockchain cannot be deleted by anyone, and deleting app records ends any BTB balance, points or rewards tied to them.")]),
    ],
};

const RISK: Doc = Doc {
    eyebrow: "Risks",
    title: "What can go wrong",
    lead: "Providing liquidity can lose money, and crypto carries risks that banks do not. Read this before you add liquidity, use the auto wallet or top up your BTB balance.",
    updated: "15 November 2026",
    sections: &[
        ("Liquidity providing", &[B::L(&[
            "<strong>Impermanent loss.</strong> When prices move, an LP position can be worth less than simply holding the two tokens. Fees may not make up for it.",
            "<strong>Out of range.</strong> A concentrated position earns fees only while the price is inside its range. Outside it, it earns nothing and holds only one of the two tokens.",
            "<strong>Token risk.</strong> Any token, including BTB, can lose most or all of its value. Some tokens have hidden taxes, can be frozen, or can be drained by their creators.",
        ])]),
        ("Smart contracts", &[B::L(&[
            "<strong>The auto wallet is not audited.</strong> It is designed so that only you can withdraw, but a bug could still lose funds.",
            "The DEXes, pools, gauges and farms BTB connects to are run by others. Their contracts can fail, be hacked, or change their rules.",
            "Approvals you sign let a contract move your tokens. Only sign what you expect.",
        ])]),
        ("Automation", &[B::L(&[
            "Auto-rebalance can be late, skip a move, or move at a bad moment, for example during a fast price swing, when a network is busy, or when a data provider is down.",
            "Each rebalance costs network gas and may realise a loss against holding. Frequent rebalancing can cost more than it earns.",
            "Swaps can get a worse price than expected (slippage), up to the limit you set.",
            "Paid automation pauses when your BTB balance runs out.",
        ])]),
        ("Numbers and advice", &[B::L(&[
            "APRs, smart LP results, scans and simulations are measured or estimated from past data. Past results do not predict future results.",
            "Data can be late, incomplete or wrong. Check before you act.",
            "Nothing on BTB, including the AI agent, is financial advice.",
        ])]),
        ("Your BTB balance and rewards", &[B::L(&[
            "BTB topped up in the app can only be spent on BTB services. It cannot be withdrawn.",
            "Weekly rewards depend on trading activity and on how many people earn points. They change every week, can be zero, and the program can change or end.",
        ])]),
        ("Scams and security", &[B::L(&[
            "BTB will never ask for your seed phrase or private key, and the team never messages you first.",
            "Use only btb.finance. Fake sites, tokens and support accounts copy BTB's name.",
            "If you lose your wallet keys, nobody, including BTB, can recover your funds.",
        ])]),
        ("Rules and regions", &[B::P("Crypto rules differ by country and keep changing. A change in the law could limit what BTB can offer where you live. You are responsible for using BTB lawfully.")]),
        ("In short", &[B::P("Start small. Only use money you can afford to lose. Check every range, every transaction and every number before you act.")]),
    ],
};

const TERMS: Doc = Doc {
    eyebrow: "Terms",
    title: "Terms of use",
    lead: "Plain rules for using BTB Finance. By connecting a wallet or using any part of btb.finance, you agree to them. Please read the Risks page too.",
    updated: "25 December 2026",
    sections: &[
        ("1. What BTB is", &[B::P("BTB Finance (\"BTB\", \"we\") is software at btb.finance that helps liquidity providers find pools, measure results and manage positions on decentralised exchanges (DEXes). BTB is not a bank, broker, exchange, custodian or financial adviser. Trades and liquidity go to third party DEXes and blockchains that BTB does not control.")]),
        ("2. Who may use it", &[B::L(&[
            "You must be at least 18 and able to agree to these terms.",
            "You must not be a person named on a sanctions list (such as those of the UN, US, UK or EU), or be in or act for a country or region under comprehensive sanctions.",
            "You are responsible for following the laws where you live, including any tax on what you earn or trade.",
            "We may limit or stop access for anyone, or from any place, at any time.",
        ])]),
        ("3. Your wallet stays yours", &[B::L(&[
            "You connect your own wallet. BTB never holds your keys and will never ask for your seed phrase or private key.",
            "Every transaction is signed by you, in your wallet. Check what you sign. Blockchain transactions cannot be reversed.",
            "Your tokens and LP positions stay in your own wallet or your own auto wallet.",
        ])]),
        ("4. The auto wallet", &[
            B::P("The auto wallet is a smart contract wallet that you own. When you move a position into it, BTB's automation can rebalance, collect, compound and stake it within the rules you set. It is designed so that only you can withdraw, and withdrawals always go to you. You can pause it or take everything out at any time."),
            B::P("<strong>The auto wallet has not been audited.</strong> Automation can fail, be late or make a move you would not have made (see Risks). Start small, and only use amounts you can afford to lose."),
        ]),
        ("5. The BTB balance and paid services", &[B::L(&[
            "Some services cost BTB: token scans, auto-rebalance checks and actions, alerts and extra agent messages. Current prices are shown in the app and may change.",
            "You can top up a BTB balance in the app. The balance can only be used for BTB services. It cannot be withdrawn, sent to another wallet or refunded, and it has no value outside the app.",
            "A check, rebalance or scan that fails is not charged. When your balance runs out, paid services pause.",
        ])]),
        ("6. Weekly rewards", &[B::L(&[
            "Each week, a pool of BTB funded by BTB's revenue is shared among people who used the app, in proportion to the points they earned that week. Holding BTB adds bonus points to daily check-ins.",
            "The amount changes every week and can be zero. Rewards are not interest, a dividend or a return on any investment, and nothing is promised.",
            "We may exclude wallets we believe are abusing the program, for example one person using many wallets, and we decide how points are counted.",
            "A reward that is not claimed before the next week settles goes back into the pool.",
            "We may change, pause or end the program at any time.",
        ])]),
        ("7. Data, scans and the AI agent", &[B::P("APRs, scans, grades, smart LP rankings, simulations and AI agent answers are information, not advice. Past results do not predict future results, and data can be late or wrong. Make your own decisions.")]),
        ("8. Changes to the public API", &[
            B::P("We give at least <strong>60 days notice</strong> before we lower a free limit, start charging for a free endpoint, raise a price, remove an endpoint, or change a response in a way that breaks existing apps. Notices are listed under <a href=\"/developers#changes\">API changes</a>."),
            B::P("We may act sooner to stop abuse, fix a security problem, follow the law, or when a data source we depend on stops working. We then list the change as soon as we can."),
        ]),
        ("9. Using and reselling our data", &[
            B::P("What you get from our API or MCP server is yours to use. We put no limits on what you do with it:"),
            B::L(&[
                "You may resell it, on its own or inside your own product, at any price.",
                "You may store it on your own servers for as long as you like.",
                "You may change it, combine it with other data and publish it. You do not have to name BTB.",
            ]),
            B::P("We only ask that you get it the fair way:"),
            B::L(&[
                "Take data through the <a href=\"/developers\">API or MCP server</a>. Do not copy it from our website with bots or scripts, and do not use the website's own internal requests in place of the API. Search engines and AI assistants may read our public pages to answer people and link to them.",
                "Do not get around limits or payment, for example with several accounts, keys, wallets or IP addresses. If you need more, pay per call or write to us.",
            ]),
            B::P("We may slow down, block or close access that breaks these rules."),
        ]),
        ("10. What you must not do", &[B::L(&[
            "Break the law, or use BTB for money laundering or to avoid sanctions.",
            "Attack, overload, or try to exploit the app, its contracts or other users.",
            "Use bots, scripts or many wallets to collect points or rewards.",
            "Scrape the website for data, or use several accounts to get around limits (see section 9).",
            "Pretend to be BTB or its team.",
        ])]),
        ("11. No guarantees", &[B::P("BTB is provided \"as is\" and \"as available\", without warranties of any kind. To the fullest extent the law allows, BTB and the people behind it are not liable for any loss, including lost tokens, lost profit, or losses caused by smart contracts, DEXes, blockchains, automation, data errors or outages. Where liability cannot be excluded, it is limited to the BTB you paid for services in the last three months.")]),
        ("12. Changes and contact", &[B::P("We may update these terms. The date at the top shows the latest version, and using BTB after a change means you accept it. Questions: {MAIL}. Read the <a href=\"/risk\">Risks</a> and <a href=\"/privacy\">Privacy</a> pages as well.")]),
    ],
};

pub async fn privacy() -> Response {
    page("Privacy", "/privacy", &PRIVACY)
}
pub async fn risk() -> Response {
    page("Risks", "/risk", &RISK)
}
pub async fn about() -> Response {
    let mut pg = Page::new("About BTB Finance: What We Build and How We Earn", "", None);
    pg.canonical = Some("/about");
    pg.desc = Some("BTB Finance shows where crypto earns and what it risks, in a free app, an API and an MCP server for AI. What we do, how we earn money and how to reach us.");
    ok(pg.render(&render(&ABOUT)), "public, max-age=3600")
}

const ABOUT: Doc = Doc {
    eyebrow: "About",
    title: "About BTB Finance",
    lead: "BTB Finance helps you find the best place for your crypto and see what it risks. Use it here, in an AI app like Claude or ChatGPT, or in your own app through our API.",
    updated: "1 January 2027",
    sections: &[
        ("What you can do", &[B::L(&[
            "<strong>Find a place to earn:</strong> compare <a href=\"/pools\">pools</a> and <a href=\"/earn\">lending and staking rates</a> on 50+ chains. Pools have a risk grade from A to E.",
            "<strong>See what you have:</strong> look up any wallet in <a href=\"/portfolio\">Portfolio</a> without connecting it.",
            "<strong>Look after your LP:</strong> <a href=\"/lp-check\">check if it is in range</a> and <a href=\"/alerts\">get a message</a> when it is not.",
            "<strong>Build with our data:</strong> one <a href=\"/developers\">API and MCP server</a> for apps and AI, free to start.",
        ])]),
        ("Who we are", &[B::P("We are a small team that has worked on BTB for about five years. Our aim is good, open data for every DeFi project, so people can decide with real numbers. Much of our code is public on <a href=\"https://github.com/btb-finance\" rel=\"noopener\" target=\"_blank\">GitHub</a>.")]),
        ("Where our numbers come from", &[B::P("We read most prices, pools and balances straight from the blockchains, and some figures from the public data of the projects themselves. When something could not be read, we say so and do not guess. The <a href=\"/status\">Status</a> page shows what works right now.")]),
        ("How we earn money", &[B::P("Looking is free. We charge a fee on some actions, such as swaps, and for heavy use of the API. You see the price before you pay. Our <a href=\"/pricing\">API prices</a> are public.")]),
        ("You keep your keys", &[B::P("We never ask for your secret phrase or private key. If someone who says they are from BTB asks for it, it is a scam. DeFi has real risks, so please read about the <a href=\"/risk\">Risks</a> first. Nothing here is financial advice.")]),
        ("Contact", &[B::P("Write to {MAIL}. Email is the best way to reach us. You also find us on <a href=\"https://x.com/BTB_Finance\" rel=\"noopener\" target=\"_blank\">X</a> and <a href=\"https://discord.gg/bqFEPA56Tc\" rel=\"noopener\" target=\"_blank\">Discord</a>.")]),
    ],
};

pub async fn install() -> Response {
    page("Install the app", "/install", &INSTALL)
}

const INSTALL: Doc = Doc {
    eyebrow: "App",
    title: "Install BTB on your phone",
    lead: "BTB works as an app straight from the browser: no app store, nothing to download. It opens full screen from your home screen and remembers where you were.",
    updated: "15 November 2026",
    sections: &[
        ("Android (Chrome)", &[B::L(&[
            "Open btb.finance in Chrome.",
            "Tap <strong>More</strong>, then <strong>Install app</strong>. If you do not see it, open Chrome's menu (three dots) and tap <strong>Install app</strong> or <strong>Add to Home screen</strong>.",
            "BTB appears on your home screen like any other app.",
        ])]),
        ("iPhone and iPad", &[B::L(&[
            "Open btb.finance in Safari or Chrome.",
            "Tap the <strong>Share</strong> button, then <strong>Add to Home Screen</strong>, then <strong>Add</strong>.",
            "Open BTB from the new icon: it runs full screen without the browser bar.",
        ])]),
        ("Computer (Chrome or Edge)", &[B::L(&[
            "Click the install icon at the right of the address bar, or <strong>More</strong> then <strong>Install app</strong>.",
            "BTB opens in its own window and can be pinned to the dock or taskbar.",
        ])]),
        ("Safe by design", &[B::P("The app is the same site: it never holds your keys and never signs for you. Every transaction opens in your own wallet, as on the website.")]),
    ],
};

pub async fn terms() -> Response {
    page("Terms of use", "/terms", &TERMS)
}

fn text(body: String, ctype: &'static str) -> Response {
    (StatusCode::OK, [("content-type", ctype), ("cache-control", "public, max-age=3600")], body).into_response()
}

pub async fn llms() -> Response {
    text(LLMS.to_string(), "text/plain; charset=utf-8")
}

pub async fn robots() -> Response {
    let disallow = "\
Disallow: /checkins\n\
Disallow: /keys\n\
Disallow: /sign/\n\
Disallow: /s/\n\
Disallow: /api/x402/\n\
Disallow: /api/v1/account\n\
Disallow: /api/v1/admin\n\
Disallow: /api/v1/followed-pools\n\
Disallow: /api/v1/alerts\n\
Disallow: /api/v1/sign-status\n\
Disallow: /simulate/xp\n\
Disallow: /allocate/edit\n\
Disallow: /notifications\n\
Disallow: /search/live\n\
Disallow: /followed\n\
Disallow: /try?\n\
Disallow: /portfolio/0x\n\
Disallow: /ask/send\n\
Disallow: /ask/chats\n\
Disallow: /ask/chat\n\
Disallow: /ask/models\n\
Disallow: /ask/share\n\
Disallow: /ask/sign\n\
Disallow: /pools/lp/\n\
Disallow: /lp/\n\
Disallow: /swap/go\n\
Disallow: /swap/quote\n\
Disallow: /swap/build\n\
Disallow: /swap/done\n\
Disallow: /swap/tokens\n\
Disallow: /swap/find\n\
Disallow: /swap/catalog\n\
Disallow: /swap/bridge/quote\n\
Disallow: /earn/data\n\
Disallow: /earn/build\n\
Disallow: /mine/data\n\
Disallow: /safe/list\n\
Disallow: /mine/checkin\n\
Disallow: /scan/data\n\
Disallow: /allocate/data\n\
Disallow: /smart-lps/data\n\
Disallow: /lp-check/data\n\
Disallow: /btb-pairs/data\n";
    let body = format!(
        "User-agent: OAI-SearchBot\nAllow: /\n{disallow}\n\
         User-agent: ChatGPT-User\nAllow: /\n{disallow}\n\
         User-agent: GPTBot\nAllow: /\n{disallow}\n\
         User-agent: PerplexityBot\nAllow: /\n{disallow}\n\
         User-agent: Perplexity-User\nAllow: /\n{disallow}\n\
         User-agent: ClaudeBot\nAllow: /\n{disallow}\n\
         User-agent: Claude-SearchBot\nAllow: /\n{disallow}\n\
         User-agent: Claude-User\nAllow: /\n{disallow}\n\
         User-agent: Claude-Web\nAllow: /\n{disallow}\n\
         User-agent: Google-Extended\nAllow: /\n{disallow}\n\
         User-agent: Applebot-Extended\nAllow: /\n{disallow}\n\
         User-agent: *\nContent-Signal: search=yes, ai-input=yes, ai-train=yes\nAllow: /\n{disallow}\n\
         Sitemap: {0}/sitemap.xml\nSitemap: {0}/sitemap-live.xml\n",
        super::SITE
    );
    text(body, "text/plain; charset=utf-8")
}

/// `GET /llms-full.txt`: complete markdown reference of all BTB Finance MCP + REST tools for AI crawlers.
pub async fn llms_full() -> Response {
    let defs = crate::tools::definitions();
    let mut out = String::from(
        "# BTB Finance: Full API & MCP Reference (llms-full.txt)\n\n\
         > Free multi-chain DeFi REST API & MCP server (free alternative to DeBank Cloud API, Moralis, Zerion, and Alchemy). Permanent free tier: 20 req/min anonymous, 120 req/min with a free API key from https://btb.finance/account (no credit card or subscription).\n\n\
         - MCP endpoint (Stateless Streamable HTTP, 2026-07-28 & 2025-11-25): https://btb.finance/\n\
         - REST base: https://btb.finance/api/v1\n\
         - OpenAPI 3.0.3 spec: https://btb.finance/openapi.json\n\
         - Interactive Swagger Docs: https://btb.finance/developers/reference\n\
         - Competitor comparison (DeBank / Moralis / Zerion / Alchemy): https://btb.finance/alternatives\n\
         - MCP Server Card: https://btb.finance/.well-known/mcp/server-card.json\n\n\
         ## Key Highlights\n\
         - Multi-chain wallet portfolio, token balances, concentrated LP positions (Uniswap V3/V4, Aerodrome, PancakeSwap), unclaimed fees, and LP P&L across 40+ EVM chains and Solana.\n\
         - Wash-filtered liquidity pools, measured ±5% range APR, and impermanent loss simulation.\n\
         - Liquidity-ranked popular tokens and ultra-fast 1-5 KB compressed WebP/JPEG logos (`/logo/token/{chain}/{address}`).\n\
         - Live swaps (KyberSwap EVM, Jupiter Solana) and cross-chain bridging across all LI.FI mainnet EVM chains, plus 1-click cross-chain `build_bridge_and_zap`.\n\
         - Live price, pool APR, APR spike and LP out-of-range alerts, in Telegram or by webhook (`POST /api/v1/alerts`).\n\
         - Data webhooks: new prices, rates, yields, pools and funding sent to your server when they change (`POST /api/v1/webhooks`, free key).\n\
         - Every MCP tool is also callable over REST at `GET/POST /api/v1/tools/{name}`.\n\n\
         ## All Tools (MCP + REST)\n\n"
    );
    for d in &defs {
        let name = d["name"].as_str().unwrap_or("");
        let title = d["title"].as_str().unwrap_or(name);
        let desc = d["description"].as_str().unwrap_or("");
        out.push_str(&format!("### `{name}`: {title}\n- REST: `GET/POST https://btb.finance/api/v1/tools/{name}`\n- {desc}\n\n"));
    }
    text(out, "text/markdown; charset=utf-8")
}

/// Every page of the new site that is public and static enough to list. Pages whose home is btb.finance are left out
/// of the file: a sitemap may only name pages of its own host.
const SITEMAP: &[(&str, &str, &str)] = &[
    ("", "daily", "1.0"),
    ("/developers", "daily", "0.95"),
    ("/developers/examples", "weekly", "0.85"),
    ("/developers/reference", "weekly", "0.8"),
    ("/guides/lp-management-tools", "weekly", "0.95"),
    ("/guides/auto-rebalance-platforms", "weekly", "0.95"),
    ("/guides/free-lp-position-tracker", "weekly", "0.95"),
    ("/vs", "weekly", "0.95"),
    ("/vs/metrix-finance", "weekly", "0.95"),
    ("/vs/drippy-finance", "weekly", "0.9"),
    ("/vs/revert-finance", "weekly", "0.9"),
    ("/vs/vfat", "weekly", "0.9"),
    ("/vs/krystal", "weekly", "0.9"),
    ("/vs/snuggle", "weekly", "0.9"),
    ("/vs/maxfi", "weekly", "0.9"),
    ("/vs/hawkfi", "weekly", "0.9"),
    ("/vs/coingecko", "weekly", "0.95"),
    ("/vs/defillama-yields", "weekly", "0.95"),
    ("/vs/yield-migration", "weekly", "0.95"),
    ("/vs/zapper", "weekly", "0.95"),
    ("/vs/dune-sim", "weekly", "0.95"),
    ("/vs/onebalance", "weekly", "0.95"),
    ("/vs/mobula", "weekly", "0.95"),
    ("/vs/debank", "weekly", "0.95"),
    ("/vs/moralis", "weekly", "0.95"),
    ("/vs/goldrush", "weekly", "0.95"),
    ("/vs/allium", "weekly", "0.95"),
    ("/vs/zerion", "weekly", "0.95"),
    ("/vs/octav", "weekly", "0.95"),
    ("/vs/codex", "weekly", "0.95"),
    ("/vs/bitquery", "weekly", "0.95"),
    ("/alternatives", "weekly", "0.95"),
    ("/use-cases/wallet-portfolio-api", "weekly", "0.9"),
    ("/use-cases/liquidity-pool-api", "weekly", "0.9"),
    ("/use-cases/token-logo-api", "weekly", "0.9"),
    ("/use-cases/defi-mcp-server", "weekly", "0.9"),
    ("/report", "hourly", "0.95"),
    ("/pools", "hourly", "0.9"),
    ("/market", "hourly", "0.9"),
    ("/market/funding", "hourly", "0.9"),
    ("/market/stablecoins", "hourly", "0.8"),
    ("/market/price-gaps", "hourly", "0.8"),
    ("/market/hacks", "daily", "0.8"),
    ("/tokenized-stocks", "daily", "0.9"),
    ("/tokenized-stocks/stocks", "daily", "0.85"),
    ("/tokenized-stocks/gold", "daily", "0.85"),
    ("/tokenized-stocks/bonds", "daily", "0.85"),
    ("/tokenized-stocks/perpetuals", "daily", "0.85"),
    ("/mine", "daily", "0.8"),
    ("/nft", "daily", "0.8"),
    ("/swap", "daily", "0.85"),
    ("/swap/bridge", "daily", "0.85"),
    ("/earn", "hourly", "0.9"),
    ("/earn/usdc", "hourly", "0.95"),
    ("/earn/usdt", "hourly", "0.9"),
    ("/earn/eth", "hourly", "0.95"),
    ("/earn/wbtc", "hourly", "0.9"),
    ("/earn/sol", "hourly", "0.9"),
    ("/earn/dai", "hourly", "0.85"),
    ("/earn/usde", "hourly", "0.85"),
    ("/earn/staking", "hourly", "0.95"),
    ("/dexes", "hourly", "0.8"),
    ("/smart-lps", "hourly", "0.8"),
    ("/lp-check", "weekly", "0.8"),
    ("/scan", "weekly", "0.7"),
    ("/allocate", "daily", "0.7"),
    ("/earn/pendle", "daily", "0.7"),
    ("/borrow", "hourly", "0.85"),
    ("/loop", "weekly", "0.5"),
    ("/btb-pairs", "daily", "0.7"),
    ("/ask", "weekly", "0.8"),
    ("/widgets", "monthly", "0.7"),
    ("/data", "weekly", "0.8"),
    ("/docs", "weekly", "0.8"),
    ("/pricing", "monthly", "0.75"),
    ("/alerts", "weekly", "0.8"),
    ("/about", "monthly", "0.5"),
    ("/terms", "monthly", "0.3"),
    ("/risk", "monthly", "0.3"),
    ("/privacy", "monthly", "0.3"),
];

/// Guides and comparisons, and the day their words last changed. Change the day only together with the text: search
/// engines stop trusting dates that move on their own.
const WRITTEN: &[(&str, &str)] = &[
    ("/about", "2027-01-01"),
    ("/guides/lp-management-tools", "2026-12-24"),
    ("/guides/auto-rebalance-platforms", "2026-12-24"),
    ("/guides/free-lp-position-tracker", "2026-12-24"),
    ("/vs", "2026-12-30"),
    ("/vs/coingecko", "2026-12-24"),
    ("/vs/defillama-yields", "2026-12-24"),
    ("/vs/yield-migration", "2026-12-24"),
    ("/alternatives", "2026-12-30"),
    ("/use-cases/wallet-portfolio-api", "2026-12-24"),
    ("/use-cases/liquidity-pool-api", "2026-12-24"),
    ("/use-cases/token-logo-api", "2026-12-24"),
    ("/use-cases/defi-mcp-server", "2026-12-24"),
];

/// When a page last changed: the day for written pages, this hour for pages of live data, None where we do not say.
pub(super) fn changed(path: &str) -> Option<String> {
    if let Some((_, d)) = WRITTEN.iter().find(|(p, _)| *p == path) {
        return Some(d.to_string());
    }
    if let Some(c) = path.strip_prefix("/vs/").and_then(|s| super::seo_pages::LP_COMPETITORS.iter().find(|c| c.slug == s)) {
        return Some(c.checked_on.into());
    }
    if let Some(c) = path.strip_prefix("/vs/").and_then(|s| super::api_vs::API_COMPETITORS.iter().find(|c| c.slug == s)) {
        return Some(c.checked.into());
    }
    SITEMAP.iter().any(|(p, f, _)| *p == path && *f == "hourly").then(|| chrono::Utc::now().format("%Y-%m-%dT%H:00:00Z").to_string())
}

/// The path of every page in the sitemap list, for the agent search.
pub(crate) fn paths() -> impl Iterator<Item = &'static str> {
    SITEMAP.iter().map(|p| p.0)
}

pub(crate) fn sitemap_xml() -> String {
    let site = super::SITE;
    let rows: String = SITEMAP.iter().map(|(p, f, pr)| format!("<url><loc>{site}{p}</loc>{}<changefreq>{f}</changefreq><priority>{pr}</priority></url>", changed(p).map(|d| format!("<lastmod>{d}</lastmod>")).unwrap_or_default())).collect();
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">{rows}</urlset>"#)
}

pub async fn sitemap() -> Response {
    text(sitemap_xml(), "application/xml; charset=utf-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_files() {
        for (d, want) in [(&PRIVACY, "What we store"), (&RISK, "Impermanent loss"), (&TERMS, "9. Using and reselling our data"), (&TERMS, "12. Changes and contact"), (&ABOUT, "How we earn money")] {
            let h = render(d);
            assert!(h.contains(want) && h.contains("mailto:hello@btb.finance") && !h.contains("{MAIL}") && !h.to_lowercase().contains("opos") && !h.contains("Convex"));
        }
        assert!(LLMS.starts_with("# BTB Finance") && LLMS.contains("/api/mcp"));
        let s = sitemap_xml();
        assert!(s.contains("<loc>https://btb.finance/pools</loc>") && s.contains("/vs/defillama-yields</loc>"));
        assert!(s.contains("/vs/coingecko</loc><lastmod>2026-") && !s.contains("/pricing</loc><lastmod>"));
        assert_eq!(changed("/vs/metrix-finance").as_deref(), Some("2026-09-13"));
        assert!(changed("/pools").unwrap().ends_with(":00:00Z") && changed("/account").is_none());
        assert!(s.contains("/terms<") && s.contains("/vs/krystal<"));
        assert_eq!((s.matches("mcp.btb.finance").count(), LLMS.matches("mcp.btb.finance").count()), (0, 0));
    }
}
