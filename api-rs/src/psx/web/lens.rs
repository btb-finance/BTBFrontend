//! The app shell for every PSX Lens page: header (nav, search, theme, sign in), footer and the phone tab bar.
//! Keeps the hooks app.js uses: [data-psx-search], [data-psx-theme] with [data-psx-theme-icon], and
//! [data-psx-auth] with [data-psx-avatar] and [data-psx-authlabel].

const NAV: [(&str, &str); 7] = [
    ("/", "Today"),
    ("/screener", "Stocks"),
    ("/dividends", "Dividends"),
    ("/sectors", "Sectors"),
    ("/compare", "Compare"),
    ("/learn", "Learn"),
    ("/ask", "Ask"),
];

const TABS: [(&str, &str, &str); 5] = [
    ("/", "Today", "M3 11l9-8 9 8M5 9.5V21h14V9.5"),
    ("/screener", "Stocks", "M4 19V5M4 19h16M8 15l4-4 3 3 5-6"),
    ("/dividends", "Dividends", "M12 3v18M17 7H9.5a3.5 3.5 0 0 0 0 7h5a3.5 3.5 0 0 1 0 7H6"),
    ("/ask", "Ask", "M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"),
    ("/portfolio", "Portfolio", "M4 7h16v12H4zM9 7V5h6v2"),
];

fn current(href: &str, active: &str) -> &'static str {
    if href == active { r#" aria-current="page""# } else { "" }
}

/// Markup before and after a page's body. `@@CHIP@@` and `@@CHIPSTRIP@@` are filled with the market status.
pub fn shell(active: &str) -> (String, String) {
    let mut pre = String::from(r#"<div class="lx-app"><header class="lx-top"><div class="lx-wrap lx-topin"><a href="/" class="lx-brand" aria-label="PSX Lens, home"><span class="lx-mark"><img src="/brand-mark.png" alt="" width="28" height="28"></span><span>PSX Lens</span></a><nav class="lx-nav" aria-label="Main">"#);
    for (href, label) in NAV {
        pre.push_str(&format!(r#"<a href="{href}"{}>{}</a>"#, current(href, active), label.replace('&', "&amp;")));
    }
    pre.push_str(r#"</nav><button type="button" class="lx-search" data-psx-search aria-label="Search companies and pages" title="Search ( / or Ctrl K )"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg><span>Search a company</span><kbd>/</kbd></button><span class="lx-chip">@@CHIP@@</span><button type="button" class="lx-icon" data-psx-theme aria-label="Colour theme" title="Colour theme"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" data-psx-theme-icon><circle cx="12" cy="12" r="9"/><path d="M12 3a9 9 0 0 1 0 18Z" fill="currentColor"/></svg></button><div data-psx-auth="1" style="position:relative"><button type="button" class="lx-icon" aria-label="Sign in with Google" title="Sign in with Google"><span class="lx-av" data-psx-avatar="1"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/></svg></span><span class="lx-authl" data-psx-authlabel="1">Sign in</span></button></div><a href="/portfolio" class="lx-btn lx-cta">My portfolio</a></div></header><main class="lx-main">"#);

    let mut post = String::from(r#"<footer class="lx-foot"><div class="lx-wrap"><a href="/" class="lx-brand" aria-label="PSX Lens, home"><span class="lx-mark"><img src="/brand-mark.png" alt="" width="28" height="28" loading="lazy"></span><span>PSX Lens</span></a><nav aria-label="Footer"><a href="/market-wrap">PSX today</a><a href="/market-summary">Market summary</a><a href="/indices/KSE100">KSE-100</a><a href="/indices/KMI30">KMI-30</a><a href="/screener">Find stocks</a><a href="/dividends">Dividends</a><a href="/sectors">Sectors</a><a href="/compare">Compare</a><a href="/portfolio">Portfolio</a><a href="/learn">Learn</a></nav><nav aria-label="More"><a href="/api-access">API &amp; AI</a><a href="/developers">Developers</a><a href="https://api.psxlens.com/openapi.json">OpenAPI</a><a href="/license">Licence</a><a href="/about">About</a><a href="/contact">Contact</a><a href="/privacy">Privacy policy</a><a href="/terms">Terms &amp; disclaimer</a><a href="mailto:hello@btb.finance">hello@btb.finance</a></nav><p style="margin-top:20px">Prices are delayed. Not investment advice. A data service by BTB Finance.</p></div></footer></main><nav class="lx-tabs" aria-label="Sections">"#);
    for (href, label, icon) in TABS {
        post.push_str(&format!(
            r#"<a href="{href}"{}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="{icon}"/></svg>{label}</a>"#,
            current(href, active)
        ));
    }
    post.push_str("</nav></div>");
    (pre, post)
}

#[cfg(test)]
mod tests {
    #[test]
    fn shell_marks_the_active_section_and_keeps_script_hooks() {
        let (pre, post) = super::shell("/dividends");
        assert!(pre.contains(r#"<a href="/dividends" aria-current="page">Dividends</a>"#));
        assert!(post.contains(r#"<a href="/dividends" aria-current="page">"#));
        for hook in ["data-psx-search", "data-psx-theme", "data-psx-theme-icon", "data-psx-auth", "data-psx-avatar", "data-psx-authlabel", "@@CHIP@@"] {
            assert!(pre.contains(hook), "{hook}");
        }
        assert!(pre.ends_with(r#"<main class="lx-main">"#));
        assert_eq!(pre.matches("<main").count(), 1);
        assert!(post.contains("</main>"));
    }
}
