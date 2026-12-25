//! The menu, once: the sidebar, the phone's More sheet, the search palette and the page name in the top bar all read this
//! list, so a page has one name and one plain line about it everywhere.

/// Address, name, the page's id (its icon too), and what a person gets there.
pub struct Item(pub &'static str, pub &'static str, pub &'static str, pub &'static str);

pub const GROUPS: [(&str, &[Item]); 4] = [
    ("Your money", &[
        Item("/pools", "Pools", "pools", "Earn trading fees, each pool with a risk grade"),
        Item("/where", "Compare pools", "where", "Two tokens, every pool, side by side"),
        Item("/portfolio", "Portfolio", "portfolio", "What you own, and what needs attention"),
        Item("/swap", "Swap", "swap", "Trade tokens or move them between chains"),
        Item("/earn", "Earn", "earn", "Earn interest on tokens you hold"),
        Item("/mine", "Mine", "mine", "Weekly BTB rewards and your daily check in"),
        Item("/nft", "Bears", "bears", "Mint a bear, stake it and earn"),
        Item("/ask", "Ask BTB", "ask", "Ask anything in your own words"),
    ]),
    ("Markets", &[
        Item("/scan", "Token check", "scan", "See if a token is safe before you buy"),
        Item("/tokenized-stocks/venues", "Stocks", "tokenized-stocks", "Company shares as tokens, and where they trade"),
        Item("/rwa", "Real assets", "rwa", "Gold, bonds and funds as tokens"),
        Item("/intel", "Market mood", "intel", "Sentiment, gas fees, money flows and hacks"),
        Item("/scanners", "Live signals", "scanners", "Price gaps, lost pegs and new listings"),
    ]),
    ("Advanced", &[
        Item("/smart-lps", "Smart LPs", "smart-lps", "Liquidity providers who beat just holding"),
        Item("/dexes", "DEXes", "dexes", "What each exchange pays its providers"),
        Item("/funding", "Funding", "funding", "Funding rates that differ between perp markets"),
        Item("/aero-staking", "Aero staking", "aero-staking", "Stake or not: what each one really paid"),
        Item("/allocate", "Aero votes", "allocate", "Where staked AERO earns the most"),
    ]),
    ("Developers", &[
        Item("/developers", "API", "developers", "Connect your app or your AI"),
        Item("/try", "Try it", "try", "Run a call right in the browser"),
        Item("/docs", "Docs", "docs", "How everything works"),
        Item("/data", "Data", "data", "Every dataset, live"),
        Item("/pricing", "Pricing", "pricing", "What is free and what is paid"),
    ]),
];

pub const ACCOUNT: Item = Item("/account", "Account", "account", "Your key, balance and usage");

/// The four pages with their own button in the phone's bottom bar, Portfolio in the center; More holds the rest.
pub const TABS: [&str; 4] = ["pools", "swap", "portfolio", "mine"];

pub fn find(id: &str) -> Option<&'static Item> {
    GROUPS.iter().flat_map(|g| g.1.iter()).chain(std::iter::once(&ACCOUNT)).find(|i| i.2 == id)
}

/// Words people should not have to know. Any column title or label that is exactly one of these explains itself
/// when tapped or pointed at (`ui.rs`). Lower case.
pub const WORDS: &[(&str, &str)] = &[
    ("apr", "What a year would pay at today's pace, without adding earnings back in. It changes every day."),
    ("if moved daily", "What the range earned when put back around the price every day, before the cost of moving it."),
    ("fee apr", "What a year of trading fees would pay at today's pace. It changes every day."),
    ("staked", "What you earn a year if you stake the position: AERO rewards in place of the trading fees."),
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
        let all: Vec<&Item> = GROUPS.iter().flat_map(|g| g.1.iter()).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| a.0 != b.0 && a.1 != b.1 && a.2 != b.2), "{} twice", a.1);
            assert!(a.3.len() <= 48, "{} says too much for a phone", a.1);
        }
        assert!(TABS.iter().all(|t| find(t).is_some()));
        assert!(WORDS.iter().all(|(k, _)| *k == k.to_lowercase()));
    }
}
