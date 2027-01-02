//! The menu, once: the sidebar, the phone's bar and More sheet, the search palette, the pills on top of a section and the
//! page name in the top bar all read these lists, so a page has one name and one place everywhere.

/// Address, name, the page's id (its icon too), what a person gets there, the key after G, and other words it is searched by.
pub struct Item(pub &'static str, pub &'static str, pub &'static str, pub &'static str, pub &'static str, pub &'static str);

/// The pages in two quiet groups: your own money first, then what you look up. No headings, nothing folds.
pub const GROUPS: [&[Item]; 2] = [
    &[
        Item("/pools", "Pools", "pools", "Earn trading fees", "P", "liquidity lp apr yield farm range"),
        Item("/portfolio", "Portfolio", "portfolio", "What you own", "H", "wallet balance positions net worth home"),
        Item("/swap", "Swap", "swap", "Trade any token", "X", "buy sell exchange convert"),
        Item("/earn", "Earn", "earn", "Interest on what you hold", "E", "lend lending borrow loan vault savings staking apy yield"),
        Item("/mine", "Rewards", "mine", "Play daily, earn BTB on Fridays", "R", "mine mining xp points check in checkin streak weekly claim invite"),
    ],
    &[
        Item("/ask", "Ask BTB", "ask", "Any question, plain answers", "A", "chat ai agent bear help"),
        Item("/scan", "Token check", "scan", "Is this token safe?", "C", "scan safety honeypot rug scam tax"),
        Item("/tokenized-stocks", "Stocks", "tokenized-stocks", "Shares, gold, bonds and funds", "S", "tokenized rwa real assets treasury etf nvidia tesla"),
        Item("/market", "Market", "market", "Mood, signals and funding", "M", "fear greed sentiment prices news"),
        Item("/developers", "API", "developers", "For your app or your AI", "D", "mcp developers connect claude chatgpt cursor rest openapi key"),
    ],
];

/// A page inside one of them: address, name, the page's id, the menu entry it belongs to, words it is searched by.
pub struct Sub(pub &'static str, pub &'static str, pub &'static str, pub &'static str, pub &'static str);

/// Pages that have no menu entry of their own. The menu marks the entry they belong to, and the search finds them by name.
pub const SUBS: &[Sub] = &[
    Sub("/aero-staking", "Aero staking", "aero-staking", "pools", "stake gauge aerodrome velodrome"),
    Sub("/dexes", "DEXes", "dexes", "pools", "exchanges uniswap pancake"),
    Sub("/lp-check", "LP check", "lp-check", "pools", "in range out of range position check my lp wallet"),
    Sub("/smart-lps", "Smart LPs", "smart-lps", "pools", "best providers copy"),
    Sub("/followed", "Followed", "followed", "pools", "followed pools watchlist follow following saved favorites"),
    Sub("/simulate", "Simulator", "simulate", "pools", "simulate backtest range"),
    Sub("/swap/bridge", "Bridge", "bridge", "swap", "chain move transfer cross"),
    Sub("/sell", "Sell many tokens", "sell", "swap", "dust batch"),
    Sub("/portfolio/auto", "Auto rebalance", "auto", "portfolio", "auto manage range move compound top up btb balance"),
    Sub("/earn/pendle", "Pendle fixed rates", "pendle", "earn", "pt fixed rate lock maturity"),
    Sub("/earn/staking", "Staking", "staking", "earn", "stake eth sol lst liquid"),
    Sub("/borrow", "Borrow", "borrow", "earn", "borrow loan collateral debt credit cheapest against"),
    Sub("/loop", "Loops", "loop", "earn", "leverage borrow short wsteth loop"),
    Sub("/allocate", "Aero votes", "allocate", "earn", "votes voting allocate veaero saero"),
    Sub("/nft", "Bears", "bears", "mine", "bear nft mint stake btbb pixel"),
    Sub("/market", "Funding", "funding", "market", "funding rates perp perps"),
    Sub("/market", "Live signals", "scanners", "market", "signals scanners price gaps depeg peg liquidations listings arbitrage"),
    Sub("/market", "Gas and hacks", "intel", "market", "intel gas fees hacks stablecoin flows predictions mood"),
    Sub("/tokenized-stocks", "Real assets", "rwa", "tokenized-stocks", "rwa gold bonds funds treasuries"),
    Sub("/docs", "Docs", "docs", "developers", "help manual guide faq questions"),
    Sub("/try", "Try it", "try", "developers", "playground test call"),
    Sub("/data", "Data", "data", "developers", "datasets protocols coverage"),
    Sub("/pricing", "Pricing", "pricing", "developers", "price cost plans free x402 limits"),
    Sub("/alerts", "Alerts", "alerts", "developers", "alert notify notification telegram price range apr spike warn message remind"),
    Sub("/account", "API keys", "account", "developers", "api key balance usage top up alerts"),
];

/// Sections whose pages sit side by side: the one row of pills on top of each of them (address, name, id).
type View = (&'static str, &'static str, &'static str);
const VIEWS: &[(&str, &[View])] = &[
    ("Earn", &[("/earn", "All", "earn"), ("/earn/pendle", "Pendle", "pendle"), ("/earn/staking", "Staking", "staking"), ("/borrow", "Borrow", "borrow"), ("/loop", "Loops", "loop"), ("/allocate", "Aero votes", "allocate")]),
    ("Rewards", &[("/mine", "Mining", "mine"), ("/nft", "Bears", "bears")]),
    ("API", &[("/developers", "Connect", "developers"), ("/account", "Keys", "account"), ("/docs", "Docs", "docs"), ("/try", "Try it", "try"), ("/data", "Data", "data"), ("/pricing", "Pricing", "pricing")]),
];

/// The pages with their own button in the phone's bottom bar, Portfolio in the center; More holds the rest.
pub const TABS: [&str; 4] = ["pools", "swap", "portfolio", "mine"];

pub fn items() -> impl Iterator<Item = &'static Item> {
    GROUPS.iter().flat_map(|g| g.iter())
}

/// The menu entry a page belongs to: its own, or the one it is a part of.
pub fn find(id: &str) -> Option<&'static Item> {
    let id = SUBS.iter().find(|s| s.2 == id).map_or(id, |s| s.3);
    items().find(|i| i.2 == id)
}

/// The name in the top bar. A page with pills shows its section there, the pills say the rest.
pub fn name(id: &str) -> Option<&'static str> {
    if let Some((section, _)) = VIEWS.iter().find(|(_, v)| v.iter().any(|p| p.2 == id)) {
        return Some(section);
    }
    items().find(|i| i.2 == id).map(|i| i.1).or_else(|| SUBS.iter().find(|s| s.2 == id).map(|s| s.1))
}

/// The row of pills for a page that is one of several in its section, or nothing.
pub fn pills(id: &str) -> String {
    let Some((section, views)) = VIEWS.iter().find(|(_, v)| v.iter().any(|p| p.2 == id)) else { return String::new() };
    let links: String = views.iter().map(|(href, name, vid)| format!(r#"<a href="{href}"{}>{name}</a>"#, if *vid == id { r#" class="on" aria-current="page""# } else { "" })).collect();
    format!(r#"<nav class="slc sect" aria-label="{section}">{links}</nav>"#)
}

/// Every place the search palette can go, as JavaScript: the menu first, then the pages inside them (`sub`).
pub fn goto_js(icon: impl Fn(&str) -> String) -> String {
    let main = items().map(|i| serde_json::json!({ "l": i.1, "d": i.3, "u": i.0, "w": i.5, "k": i.4, "s": icon(i.2) }));
    let subs = SUBS.iter().map(|s| serde_json::json!({ "l": s.1, "d": find(s.2).map_or("", |i| i.1), "u": s.0, "w": s.4, "k": "", "s": icon(s.3), "sub": 1 }));
    format!("window.__goto={};", serde_json::Value::Array(main.chain(subs).collect()))
}

/// Words people should not have to know. Any column title or label that is exactly one of these explains itself
/// when tapped or pointed at (`ui.rs`). Lower case.
pub const WORDS: &[(&str, &str)] = &[
    ("apr", "What a year would pay at this pace, without adding earnings back in. It changes every day."),
    ("if moved daily", "What the range earned when put back around the price every day, before the cost of moving it."),
    ("fee apr", "What a year of trading fees would pay at today's pace. It changes every day."),
    ("staked", "What you earn a year if you stake the position: AERO rewards in place of the trading fees."),
    ("not certain", "The rewards came in a jump, or hardly anybody staked here. Any figure could be far off."),
    ("total apr", "Trading fees and extra rewards together, as a yearly rate at today's pace."),
    ("median apr", "The middle pool: half pay more than this, half pay less."),
    ("tvl-weighted apr", "The average rate, where bigger pools count for more."),
    ("apy", "What a year would pay if the earnings were added back in as they come."),
    ("supply apy", "What you earn in a year by lending this token out, at today's rate."),
    ("total apy", "The base rate and extra rewards together, over a year at today's rate."),
    ("tvl", "Total value locked: how much money is in it now. More money usually means steadier prices."),
    ("liquidity", "How much money is there to trade against. With little of it, a big trade moves the price."),
    ("fees 24h", "What traders paid in the last 24 hours. Liquidity providers share it."),
    ("fees, 24h", "What traders paid in the last 24 hours. Liquidity providers share it."),
    ("volume 24h", "How much was traded in the last 24 hours."),
    ("24h volume", "How much was traded in the last 24 hours."),
    ("vs hold", "How providing liquidity did against simply keeping the two tokens. Below zero, keeping them was better."),
    ("net vs hold", "How providing liquidity did against simply keeping the two tokens. Below zero, keeping them was better."),
    ("risk", "From A, the lowest risk, to E, the highest. It is a guide, not a promise."),
    ("range", "The prices between which the position earns fees. Outside them it earns nothing until the price is back."),
    ("time in range", "How much of the time the price was inside the range, earning fees."),
    ("open interest", "The value of all perp bets that are open now."),
    ("market cap", "The price of one token times how many there are."),
    ("issuer", "The company that makes the token and holds what is behind it."),
    ("venue", "The exchange or pool where it trades."),
    ("slippage", "How far the price may move against you before the trade stops."),
    ("price impact", "How much your own trade moves the price."),
    ("in defi", "Money you have put to work: lent out, staked or in pools."),
    ("in protocols", "Money you have lent out, staked or put in a vault."),
    ("to collect", "Fees and rewards you earned and can take out."),
    ("composition", "How your money is split between your wallet and what it is working in."),
];

/// The words as a JavaScript object, for `ui.rs`.
pub fn words_js() -> String {
    format!("window.__words={};", serde_json::Value::Object(WORDS.iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_plain() {
        let all: Vec<&Item> = items().collect();
        assert_eq!(all.len(), 10);
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| a.0 != b.0 && a.1 != b.1 && a.2 != b.2 && a.4 != b.4), "{} twice", a.1);
            assert!(a.3.len() <= 32, "{} says too much for a phone", a.1);
        }
        assert!(TABS.iter().all(|t| all.iter().any(|i| i.2 == *t)));
        assert!(WORDS.iter().all(|(k, _)| *k == k.to_lowercase()));
    }

    #[test]
    fn every_page_marks_its_menu_entry() {
        for (page, entry) in [("aero-staking", "Pools"), ("allocate", "Earn"), ("bears", "Rewards"), ("docs", "API"), ("account", "API"), ("rwa", "Stocks"), ("funding", "Market"), ("pools", "Pools")] {
            assert_eq!(find(page).map(|i| i.1), Some(entry), "{page}");
        }
        assert!(SUBS.iter().all(|s| find(s.2).is_some() && !items().any(|i| i.2 == s.2)));
        assert!(find("home").is_none() && name("home").is_none());
        assert_eq!([name("bears"), name("try"), name("allocate"), name("swap")], [Some("Rewards"), Some("API"), Some("Earn"), Some("Swap")]);
        assert_eq!(pills("docs").matches("class=\"on\"").count(), 1);
        assert!(pills("pools").is_empty() && pills("account").contains("aria-current=\"page\">Keys"));
    }

    /// Old names people know still lead somewhere in the search.
    #[test]
    fn old_names_are_found() {
        for (word, to) in [("funding", "/market"), ("gas", "/market"), ("scanners", "/market"), ("bears", "/nft"), ("votes", "/allocate"), ("mine", "/mine"), ("rwa", "/tokenized-stocks"), ("playground", "/try"), ("bridge", "/swap/bridge"), ("api key", "/account")] {
            let hit = |l: &str, w: &str| l.to_lowercase().contains(word) || w.contains(word);
            assert!(items().any(|i| i.0 == to && hit(i.1, i.5)) || SUBS.iter().any(|s| s.0 == to && hit(s.1, s.4)), "{word}");
        }
    }

    /// The menu, the pills, the sitemap and the footer only name pages this server has, and none that only redirects.
    #[test]
    fn links_and_pages_agree() {
        let src = include_str!("../web.rs");
        let route = |p: &str| src.lines().find(|l| l.contains(&format!(r#".route("{p}", "#)));
        let footer = src.split("<footer>").nth(1).and_then(|x| x.split("</footer>").next()).unwrap();
        let foot: Vec<&str> = footer.split("href=\"").skip(1).filter_map(|x| x.split('"').next()).filter(|h| h.starts_with('/')).collect();
        assert!(foot.len() > 3 && foot.iter().all(|f| !items().any(|i| i.0 == *f) && !SUBS.iter().any(|s| s.0 == *f)), "the footer repeats the menu");
        let views = VIEWS.iter().flat_map(|v| v.1.iter().map(|p| p.0));
        for p in items().map(|i| i.0).chain(SUBS.iter().map(|s| s.0)).chain(views).chain(foot.iter().copied()) {
            let inside = p.rsplit_once('/').is_some_and(|(dir, _)| !dir.is_empty() && src.contains(&format!(r#".route("{dir}/{{"#)));
            assert!(route(p).map_or(inside, |l| !l.contains("redirect")), "{p} has no page");
        }
        for p in super::super::public_pages().filter(|p| !p.is_empty()) {
            let known = route(p).is_some() || p.rsplit_once('/').is_some_and(|(dir, _)| src.contains(&format!(r#".route("{dir}/{{"#)));
            assert!(known && !route(p).is_some_and(|l| l.contains("redirect")), "the sitemap lists {p}");
        }
    }
}
