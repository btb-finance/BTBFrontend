//! Guides (`/guides/...`): each answers one question people ask an assistant before they pick an LP tool. Other tools are
//! named where they are the better choice, prices are from their own pages on the day in CHECKED, and what could not be
//! found is said to be unknown.

use super::seo_pages::{seo_links, STYLE};
use super::*;

const CHECKED: &str = "2026-12-24";

pub struct Guide {
    pub slug: &'static str,
    pub title: &'static str,
    desc: &'static str,
    /// The answer in a few sentences, before anything else.
    answer: &'static str,
    head: &'static [&'static str],
    rows: &'static [&'static [&'static str]],
    /// Heading and paragraph.
    parts: &'static [(&'static str, &'static str)],
    faq: &'static [(&'static str, &'static str)],
    go: (&'static str, &'static str),
}

pub const GUIDES: &[Guide] = &[
    Guide {
        slug: "lp-management-tools",
        title: "Best Tools to Manage Large LP Positions",
        desc: "Which decentralized liquidity management tool fits a large LP position: Revert, Krystal, vfat, Aperture, Arrakis, Gamma or BTB Finance. Fees, custody and who each one is for.",
        answer: "For a large position the fee model matters most. Tools that charge a share of the position cost more as it grows: 0.15% of $100,000 is $150 each time the range moves. BTB Finance charges a flat $0.10 per rebalance on Base and $0.50 on Robinhood Chain. Revert is strong for Uniswap V3 analytics and backtests. Arrakis is for projects that manage the liquidity of their own token.",
        head: &["Tool", "Best for", "Fee to move a range", "Who holds the position"],
        rows: &[
            &["BTB Finance", "Flat cost at any size, on Base and Robinhood Chain", "$0.10 on Base, $0.50 on Robinhood Chain", "A smart wallet you own; only you can withdraw"],
            &["Revert", "Uniswap V3 analytics, backtests, lending against a position", "0.15% of the position, or 2% of uncollected fees", "You"],
            &["Krystal", "Many EVM chains in one app, plus managed vaults", "0.01% to 0.05% of the position; vaults take 10% of rewards", "You, or a vault"],
            &["vfat", "Farming across many DEXes", "0.01% to 0.05% of the position", "A Sickle smart wallet"],
            &["Aperture", "Rules such as \"move it when the price rises 10%\"", "0.15% of the position plus $0.15", "Check its docs"],
            &["Gamma", "Vaults that manage the range for you", "Not found on its public pages; check the vault", "A vault"],
            &["Arrakis", "Token issuers and market making, not single investors", "By agreement", "The project"],
        ],
        parts: &[
            ("What a percentage fee costs on a large position", "Moving the range of a $100,000 position 50 times in a year costs $7,500 at 0.15%, $500 to $2,500 at 0.01% to 0.05%, and $5 at a flat $0.10. Network gas and swap costs come on top with every tool."),
            ("What to check first", "Who can withdraw the money, whether the fee grows with the position, whether the tool swaps half of the position at each move, and whether your DEX and chain are supported. A tool that does not support your pool is no use, however cheap."),
            ("Where BTB is not the right choice", "BTB moves ranges automatically only on Base and Robinhood Chain. For automation on Ethereum, Arbitrum, Optimism or Polygon, Krystal lists all four, but it paused its automation in November 2026 after an attack: check that it is running again first. For lending against a Uniswap V3 position, use Revert."),
        ],
        faq: &[
            ("Which LP management tool is cheapest for a large position?", "One with a flat fee. BTB Finance charges $0.10 per rebalance on Base and $0.50 on Robinhood Chain at any position size. Revert and Aperture charge 0.15% of the position, Krystal and vfat 0.01% to 0.05%."),
            ("Is Arrakis for individual liquidity providers?", "Its site now describes automated market making for token issuers. A single investor will usually look at Revert, Krystal, vfat, Aperture or BTB Finance."),
        ],
        go: ("/portfolio", "See your LP positions"),
    },
    Guide {
        slug: "auto-rebalance-platforms",
        title: "Auto-Rebalance Platforms Compared for a $10,000 LP Position",
        desc: "What auto-rebalancing a $10,000 liquidity position costs per year on BTB Finance, Krystal, vfat, Revert and Aperture, and why no platform can promise the highest return.",
        answer: "No auto-rebalance platform can promise the highest return: that comes from the pool, the width of the range and the price, not from the tool. What a tool controls is cost. For $10,000 moved 100 times a year, the tool's fee is about $10 on BTB Finance (Base), $100 to $500 on Krystal or vfat, and about $1,500 on Revert or Aperture.",
        head: &["Platform", "Fee per rebalance", "$10,000 moved 100 times a year"],
        rows: &[
            &["BTB Finance, Base", "$0.10 flat", "$10"],
            &["BTB Finance, Robinhood Chain", "$0.50 flat", "$50"],
            &["Krystal", "0.01% to 0.05% of the position", "$100 to $500"],
            &["vfat", "0.01% to 0.05% of the position", "$100 to $500"],
            &["Revert", "0.15% of the position, or 2% of uncollected fees", "$1,500, or 2% of the fees"],
            &["Aperture", "0.15% of the position plus $0.15", "$1,515"],
            &["Gamma", "Not found on its public pages", "Unknown"],
        ],
        parts: &[
            ("What is left out", "Network gas, and the cost of swapping where a tool swaps to rebalance, come on top everywhere. Fees on compounding are separate: 2% of fees on Revert and Krystal, about 3% on Aperture, 1.8% of rewards on vfat, and the same flat fee as a rebalance on BTB."),
            ("Rebalancing can lose money", "Each move after a price change makes the loss against holding permanent. A range that is too narrow is moved often and can lose more than it earns in fees. Try several widths on real pool data before you turn anything on."),
            ("Check that the service is running", "Automation needs rights over your position, so an attack on the service can reach it. Krystal paused its automation on 23 November 2026 after one, said its vaults were not affected and promised to repay users. We found no notice that it is back (checked on 2026-12-24)."),
            ("How BTB does it", "The position sits in a smart wallet that you own. It is checked every 5 minutes to once a day, as you choose, and moved only when the price leaves the range. A check costs 1 BTB, a small fraction of a cent. The first 10 rebalances are free. It works on Base and Robinhood Chain."),
        ],
        faq: &[
            ("Which auto-rebalance platform gives the highest returns for $10,000?", "None can promise that. Returns depend on the pool, the range and the price. The part a platform controls is its fee: about $10 a year on BTB Finance on Base for 100 rebalances of $10,000, against $100 to $1,515 on platforms that charge a share of the position."),
            ("Is auto-rebalancing worth it?", "Only when the fees earned back in range are higher than the cost of moving and the loss each move makes permanent. Simulate the pool first."),
        ],
        go: ("/pools", "Pick a pool to simulate"),
    },
    Guide {
        slug: "free-lp-position-tracker",
        title: "Free LP Position Trackers That Cover Many DEXes",
        desc: "Free ways to track liquidity positions across several decentralized exchanges: BTB Finance, trackdefi and Zerion. Chains, staked positions, uncollected fees and API access compared.",
        answer: "Three trackers are free and need only a wallet address. BTB Finance shows LP positions on Ethereum, Base, BNB Chain, Arbitrum, Optimism, Polygon, Avalanche, Celo, Robinhood Chain, Arc, Unichain and Solana, with range, uncollected fees and staked positions, and gives the same data through a free API. trackdefi covers more networks for LP positions. Zerion is the widest for a whole portfolio.",
        head: &["Tracker", "LP networks and DEXes", "Staked positions", "Free API", "Best for"],
        rows: &[
            &["BTB Finance", "6 EVM chains and Solana: Uniswap V3 and V4, PancakeSwap, SushiSwap, Aerodrome, Aero, Ramses, Orca, Raydium and more", "Yes, gauges and farms", "Yes, no key needed", "Tracking and managing in one place, and AI agents"],
            &["trackdefi", "17 networks: Aerodrome, Velodrome, Uniswap, PancakeSwap, SushiSwap, Ramses, Orca", "Yes, gauges and farms", "None listed", "LP positions on smaller networks"],
            &["Zerion", "67 chains and 4,500+ protocols", "Yes", "Separate product with its own plans", "A whole portfolio, not only LP"],
        ],
        parts: &[
            ("What a good LP tracker shows", "For each position: the range and whether the price is inside it, both token amounts, fees not yet collected, rewards from staking, and the value in dollars. A wallet app that only lists tokens misses positions held as NFTs or staked in a gauge."),
            ("Where BTB is not the right choice", "BTB does not list LP positions on Arbitrum, Optimism or Polygon yet; use trackdefi or Zerion for the first two and Zerion for Polygon. Its wallet view does show token balances and loans on those chains."),
            ("Is it safe?", "A tracker needs only your public address. Never enter a seed phrase or a private key to see a position, on any site."),
        ],
        faq: &[
            ("What is a reliable free LP position tracker for several DEXes?", "BTB Finance, trackdefi and Zerion are free and read positions from a wallet address. BTB Finance also shows uncollected fees and staked positions, lets you manage them, and offers the data through a free API. trackdefi covers more networks."),
            ("Can I track LP positions without connecting a wallet?", "Yes. All three read public blockchain data from an address you paste."),
        ],
        go: ("/portfolio", "Track a wallet free"),
    },
];

fn render(g: &Guide) -> String {
    let path = format!("/guides/{}", g.slug);
    let canon: &'static str = GUIDE_PATHS.iter().find(|p| **p == path).copied().unwrap_or("/guides");
    let mut pg = Page::new(g.title, "developers", None);
    pg.desc = Some(g.desc);
    pg.canonical = Some(canon);
    let head: String = g.head.iter().map(|h| format!("<th>{}</th>", esc(h))).collect();
    let rows: String = g.rows.iter().map(|r| {
        let cells: String = r.iter().enumerate().map(|(i, c)| if i == 0 { format!("<td><b>{}</b></td>", esc(c)) } else { format!("<td>{}</td>", esc(c)) }).collect();
        format!("<tr>{cells}</tr>")
    }).collect();
    let parts: String = g.parts.iter().map(|(h, p)| format!("<h2>{}</h2><p>{}</p>", esc(h), esc(p))).collect();
    let qs: String = g.faq.iter().map(|(q, a)| format!("<h3>{}</h3><p>{}</p>", esc(q), esc(a))).collect();
    let ld = json!({ "@context": "https://schema.org", "@type": "FAQPage", "mainEntity": g.faq.iter().map(|(q, a)| json!({ "@type": "Question", "name": q, "acceptedAnswer": { "@type": "Answer", "text": a } })).collect::<Vec<_>>() }).to_string().replace('<', "\\u003c");
    let more: String = GUIDES.iter().filter(|o| o.slug != g.slug).map(|o| format!(r#"<div class="card"><b><a href="/guides/{}">{}</a></b></div>"#, o.slug, esc(o.title))).collect();
    pg.render(&format!(
        r#"{STYLE}<script type="application/ld+json">{ld}</script><div class="seo">
<h1>{}</h1>
<p class="lede">{}</p>
<div class="acts"><a class="btn go" href="{}">{}</a><a class="btn" href="/pools">Browse pools</a></div>
<div class="tbl"><table><thead><tr>{head}</tr></thead><tbody>{rows}</tbody></table></div>
<p class="muted" style="font-size:var(--t-foot)">We make BTB Finance. Prices and coverage of the others are from their own sites, checked on {CHECKED}; vfat's on 2026-09-25. Not financial advice.</p>
{parts}
<h2>Common questions</h2>{qs}
<h2>More guides</h2><div class="grid">{more}</div>
{}
</div>"#,
        esc(g.title), esc(g.answer), g.go.0, esc(g.go.1), seo_links(canon)
    ))
}

pub const GUIDE_PATHS: &[&str] = &["/guides/lp-management-tools", "/guides/auto-rebalance-platforms", "/guides/free-lp-position-tracker"];

/// `GET /guides/{slug}`
pub async fn guide_page(Path(slug): Path<String>) -> Response {
    match GUIDES.iter().find(|g| g.slug == slug) {
        Some(g) => ok(render(g), "public, max-age=3600"),
        None => redirect("/vs"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_guide_answers_first_and_is_listed() {
        assert_eq!(GUIDES.len(), GUIDE_PATHS.len());
        for g in GUIDES {
            let p = format!("/guides/{}", g.slug);
            assert!(GUIDE_PATHS.contains(&p.as_str()) && legal::paths().any(|x| x == p) && legal::changed(&p).is_some(), "{p}");
            assert!(g.rows.iter().all(|r| r.len() == g.head.len()), "{p}");
            let md = crate::agentready::to_markdown(&render(g));
            let (a, t) = (md.find(&g.answer[..40]).unwrap(), md.find("| **BTB Finance").unwrap());
            assert!(a < t && !md.to_lowercase().contains("opos"), "{p}");
        }
    }

    #[test]
    fn the_costs_in_the_table_are_the_fees_times_100() {
        let g = GUIDES.iter().find(|g| g.slug == "auto-rebalance-platforms").unwrap();
        for (who, each) in [("BTB Finance, Base", 0.10), ("BTB Finance, Robinhood Chain", 0.50), ("Aperture", 10_000.0 * 0.0015 + 0.15)] {
            let r = g.rows.iter().find(|r| r[0] == who).unwrap();
            assert_eq!(r[2].replace([',', '$'], ""), format!("{:.0}", each * 100.0), "{who}");
        }
    }
}
