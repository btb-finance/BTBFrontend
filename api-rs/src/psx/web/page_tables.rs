// Generated: maps guide slugs to their pre-rendered article HTML.
fn learn_html(slug: &str) -> Option<&'static str> {
    Some(match slug {
        "how-to-start-investing-in-psx" => include_str!("pages/learn_how-to-start-investing-in-psx.html"),
        "cdc-accounts-explained" => include_str!("pages/learn_cdc-accounts-explained.html"),
        "how-psx-dividends-work" => include_str!("pages/learn_how-psx-dividends-work.html"),
        "dividend-percentage-face-value" => include_str!("pages/learn_dividend-percentage-face-value.html"),
        "dividend-yield-explained" => include_str!("pages/learn_dividend-yield-explained.html"),
        "how-to-read-pe-ratio" => include_str!("pages/learn_how-to-read-pe-ratio.html"),
        "what-is-beta" => include_str!("pages/learn_what-is-beta.html"),
        "kse-100-index-explained" => include_str!("pages/learn_kse-100-index-explained.html"),
        "market-cap-volume-liquidity" => include_str!("pages/learn_market-cap-volume-liquidity.html"),
        "price-limits-and-corporate-actions" => include_str!("pages/learn_price-limits-and-corporate-actions.html"),
        "shariah-investing-kmi-30" => include_str!("pages/learn_shariah-investing-kmi-30.html"),
        "how-to-use-the-psx-lens-screener" => include_str!("pages/learn_how-to-use-the-psx-lens-screener.html"),
        "how-to-read-financial-results" => include_str!("pages/learn_how-to-read-financial-results.html"),
        "bonus-and-right-shares" => include_str!("pages/learn_bonus-and-right-shares.html"),
        "interest-rates-and-the-psx" => include_str!("pages/learn_interest-rates-and-the-psx.html"),
        "how-to-read-the-market-wrap" => include_str!("pages/learn_how-to-read-the-market-wrap.html"),
        "tax-on-psx-investing-basics" => include_str!("pages/learn_tax-on-psx-investing-basics.html"),
        _ => return None,
    })
}
fn dev_guide_html(slug: &str) -> Option<&'static str> {
    Some(match slug {
        "psx-stock-prices-python" => include_str!("pages/devguide_psx-stock-prices-python.html"),
        "psx-prices-google-sheets" => include_str!("pages/devguide_psx-prices-google-sheets.html"),
        "psx-data-excel-power-query" => include_str!("pages/devguide_psx-data-excel-power-query.html"),
        "psx-api-javascript" => include_str!("pages/devguide_psx-api-javascript.html"),
        _ => return None,
    })
}
