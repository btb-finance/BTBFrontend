//! The Widgets page (`/widgets`): how to put BTB data on a phone's Home Screen with Claude widgets, with ready prompts.
//! Widgets read the same tools as the MCP connector and the REST API (`/api/v1/tools/{name}`, no key).

use super::*;

/// (title, what it shows, prompt)
const PROMPTS: &[(&str, &str, &str)] = &[
    ("Prices", "ETH, BTC and BTB in dollars", "Make a Home Screen widget from the BTB Finance connector. Call price for ETH, BTC and BTB and show each with its dollar price in large type. Show the data directly on refresh, without a Claude summary."),
    ("Best USDC yield", "Top places to earn on USDC", "Make a Home Screen widget from the BTB Finance connector. Call compare_yield for USDC and show the top 3: protocol, chain and APY, highest first. Add a small risk label when the result has one."),
    ("My wallet", "Total value and today's change", "Make a Home Screen widget from the BTB Finance connector. Call wallet_overview for my wallet 0xYOUR_ADDRESS and show the total value in dollars at the top, then the three biggest holdings. Mark the money values as private."),
    ("My LP positions", "In range or out of range", "Make a Home Screen widget from the BTB Finance connector. Call wallet_positions for 0xYOUR_ADDRESS and list each liquidity position: pair, chain, value and whether it is in range, with out of range ones first in red. On Android, let me scroll the list."),
    ("Gas now", "Ethereum and Base gas", "Make a Home Screen widget from the BTB Finance connector. Call gas_prices and show the current gas on Ethereum and Base, with the cost of a simple swap in dollars."),
    ("BTB weekly payout", "Your points and Friday's split", "Make a Home Screen widget from the BTB Finance connector. Call btb_rewards for 0xYOUR_ADDRESS and show my points this week, the time left until Friday's payout, and what I received last week."),
];

pub async fn widgets() -> Response {
    let pg = Page::new("Widgets", "widgets", None);
    let mut cards = String::new();
    for (i, (title, what, prompt)) in PROMPTS.iter().enumerate() {
        cards.push_str(&format!(
            r#"<li class="wgc"><div class="wgh"><b>{}</b><button type="button" data-copy="wp{i}">Copy</button></div><span class="wgs">{}</span><p class="wgq" id="wp{i}">{}</p></li>"#,
            esc(title),
            esc(what),
            esc(prompt)
        ));
    }
    let body = format!(
        r#"<style>
.wg{{display:flex;flex-direction:column;gap:20px;padding:8px 0 32px}}
.wgx{{background:var(--card);border:1px solid var(--line);border-radius:18px;padding:20px;display:flex;flex-direction:column;gap:10px}}
.wgx h1{{margin:0;font-size:28px;font-weight:800;letter-spacing:-.02em}}.wgx>p{{margin:0;color:var(--soft);font-size:15px;line-height:1.55}}
.wge{{font-size:12px;font-weight:800;letter-spacing:.06em;text-transform:uppercase;color:var(--gold)}}
.wgx ol,.wgx ul{{margin:4px 0 0;padding-left:20px;display:flex;flex-direction:column;gap:8px;color:var(--soft);font-size:14.5px;line-height:1.55}}
.wgx code{{font:600 13px "JetBrains Mono",ui-monospace,monospace;background:var(--card2);border:1px solid var(--line);border-radius:8px;padding:2px 6px;color:var(--text);overflow-wrap:anywhere}}
.wgx h2{{margin:0;font-size:18px;font-weight:700}}
.wgl{{list-style:none;margin:0;padding:0;display:grid;gap:12px;grid-template-columns:repeat(auto-fill,minmax(300px,1fr))}}
.wgc{{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:16px;display:flex;flex-direction:column;gap:6px}}
.wgh{{display:flex;justify-content:space-between;align-items:center;gap:8px}}.wgh b{{font-size:16px}}
.wgh button,.wgx button{{height:32px;padding:0 12px;border-radius:10px;border:1px solid var(--line2);background:var(--card2);color:var(--text);font:inherit;font-size:13px;font-weight:600;cursor:pointer}}
.wgs{{color:var(--mute);font-size:13px}}.wgq{{margin:2px 0 0;color:var(--mute);font-size:13px;line-height:1.5;display:-webkit-box;-webkit-line-clamp:4;-webkit-box-orient:vertical;overflow:hidden}}
.wgx a{{color:var(--gold);font-weight:600}}.wgm a{{font:600 13px "JetBrains Mono",ui-monospace,monospace;overflow-wrap:anywhere}}
</style><div class="wg">
<section class="wgx"><span class="wge">New: Claude widgets</span><h1>BTB on your Home Screen</h1><p>Ask Claude for a widget and it builds one from BTB data: prices, the best yields, your wallet and your LP positions. It keeps itself up to date.</p>
<ol><li><b>Connect BTB Finance in Claude.</b> Settings, Connectors, Add custom connector, then paste <code id="wgurl">https://mcp.btb.finance/mcp</code> <button type="button" data-copy="wgurl">Copy</button></li>
<li><b>Ask for a widget</b> in the Claude app on your phone. Copy a prompt below and put in your wallet address, or describe your own.</li>
<li><b>Add it to your Home Screen.</b> On Android pick a size in the chat and tap Add to home screen. On iPhone, edit the Home Screen, add a widget and choose Claude.</li></ol></section>
<ul class="wgl">{cards}</ul>
<section class="wgx"><h2>How refresh works</h2><ul>
<li><b>Every 15 to 60 minutes.</b> Your phone decides when. Android refreshes less while idle, and only when you tap with Battery Saver on.</li>
<li><b>Open Claude once a week.</b> If the app is not opened for about a week, widgets pause until you do.</li>
<li><b>Data straight from BTB.</b> The prompts ask the widget to show our numbers directly, so a refresh does not spend a Claude answer. A widget that asks Claude to summarise counts toward your plan, up to 30 times a day per widget.</li>
<li><b>Beta.</b> For Claude Pro, Max and Ultra, on iPhone and iPad with iOS 26.4 or later and Android 12 or later. Android widgets can scroll and take typing; iPhone widgets show and tap.</li>
<li><b>Read only.</b> A widget shows data. Swaps and deposits still open a sign link in your own wallet.</li></ul></section>
<section class="wgx wgm"><h2>For builders</h2><p>Every tool is also a plain URL with no key, the same data the connector serves:</p><ul>
<li><a href="/api/v1/tools/price?symbol=ETH">/api/v1/tools/price?symbol=ETH</a></li>
<li><a href="/api/v1/tools/compare_yield?token=USDC">/api/v1/tools/compare_yield?token=USDC</a></li>
<li><a href="/api/v1/tools/gas_prices">/api/v1/tools/gas_prices</a></li>
<li><a href="/api/v1/tools">/api/v1/tools</a> lists them all</li></ul><p>More in the <a href="/docs">docs</a>.</p></section></div>"#
    );
    ok(pg.render(&body), "public, max-age=300")
}
