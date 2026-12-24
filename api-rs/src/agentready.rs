//! Agent discovery files that scanners such as Cloudflare's Agent Readiness check look for, beyond the cards in
//! main.rs: an RFC 9727 API catalog, an Agent Skills index (agent-skills-discovery v0.2.0) with one skill, /auth.md
//! (how an agent gets access), and Link headers on HTML pages pointing at all of it. Everything is built from the
//! request's own host, so the same files are right on mcp.btb.finance today and on btb.finance after the move.

use axum::{
    extract::Request,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

/// Sent on every HTML page of the BTB site, so an agent finds the API without reading the page.
const LINK: &str = "</.well-known/ard.json>; rel=\"ard\"; type=\"application/json\", \
</.well-known/api-catalog>; rel=\"api-catalog\", \
</openapi.json>; rel=\"service-desc\"; type=\"application/json\", \
</developers>; rel=\"service-doc\"; type=\"text/html\", \
</llms.txt>; rel=\"describedby\"; type=\"text/plain\", \
</.well-known/search>; rel=\"search\"; type=\"text/markdown\", \
</.well-known/mcp/server-card.json>; rel=\"mcp-server-card\"; type=\"application/json\", \
</.well-known/agent-card.json>; rel=\"agent-card\"; type=\"application/json\", \
</.well-known/agent-skills/index.json>; rel=\"agent-skills\"; type=\"application/json\"";

pub async fn link_header(req: Request, next: Next) -> Response {
    let mut r = next.run(req).await;
    let html = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("text/html"));
    if html && r.status().is_success() && !r.headers().contains_key(header::LINK) {
        r.headers_mut().insert(header::LINK, HeaderValue::from_static(LINK));
    }
    r
}

/// `GET /.well-known/api-catalog` (RFC 9727): where the APIs are, their specs, docs and status.
pub async fn api_catalog(h: HeaderMap) -> Response {
    let base = crate::base_url(&h);
    let body = json!({ "linkset": [
        {
            "anchor": format!("{base}/api/v1"),
            "service-desc": [{ "href": format!("{base}/openapi.json"), "type": "application/json" }],
            "service-doc": [{ "href": format!("{base}/developers"), "type": "text/html" }, { "href": format!("{base}/llms.txt"), "type": "text/plain" }],
            "status": [{ "href": format!("{base}/health"), "type": "application/json" }]
        },
        {
            "anchor": format!("{base}/mcp"),
            "service-desc": [{ "href": format!("{base}/.well-known/mcp/server-card.json"), "type": "application/json" }],
            "service-doc": [{ "href": format!("{base}/docs"), "type": "text/html" }],
            "status": [{ "href": format!("{base}/health"), "type": "application/json" }]
        },
        {
            "anchor": format!("{base}/api/x402"),
            "service-desc": [{ "href": format!("{base}/.well-known/x402.json"), "type": "application/json" }],
            "service-doc": [{ "href": format!("{base}/pricing"), "type": "text/html" }]
        }
    ]});
    let mut r = (StatusCode::OK, body.to_string()).into_response();
    let hd = r.headers_mut();
    hd.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/linkset+json; profile=\"https://www.rfc-editor.org/info/rfc9727\""));
    hd.insert(header::LINK, HeaderValue::from_static("</.well-known/api-catalog>; rel=\"api-catalog\""));
    hd.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    hd.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    r
}

const SKILL: &str = r#"---
name: btb-finance-defi
description: Read DeFi data and prepare transactions across Ethereum, Base, BNB Chain, Arbitrum, Robinhood Chain, Solana and more with the BTB Finance API. Use for wallet portfolios and LP positions, pool APRs with risk grades, yields, lending and borrowing, token safety, swaps and bridges. Builds return a sign link; nothing is ever signed for the user.
---

# BTB Finance DeFi

BTB Finance is a free DeFi data and transaction API, served two ways from the same tools:

- MCP (Streamable HTTP): `https://mcp.btb.finance/mcp`
- REST: `POST https://mcp.btb.finance/api/v1/tools/{tool}` with the arguments as a JSON body, or the GET routes listed at `https://mcp.btb.finance/api/v1`

The full tool list with schemas is in `https://mcp.btb.finance/openapi.json`; a plain text guide is at `https://mcp.btb.finance/llms.txt`.

## Access

No key is needed for light use. A free API key raises the rate limit: sign in with a wallet at `https://mcp.btb.finance/account` and send it as the `x-api-key` header. Heavy calls can also be paid per call with x402 at `https://mcp.btb.finance/api/x402/{tool}`. Details: `https://mcp.btb.finance/auth.md`.

## Good first calls

- `wallet_overview` with `wallet`: everything a wallet holds (tokens, LP positions, loans) on every supported chain.
- `top_pools` or `search_pools`: pools with APR, volume and a risk grade from A (best) to E (worst).
- `compare_yield` with a token: where it earns most, across lending, staking and LP.
- `quick_token_check` with a token address: honeypot, tax and holder warnings before buying.
- `lp_range_sim`: how a concentrated liquidity range would have done.

## Transactions

Every `build_*` tool (swap, add liquidity, borrow, bridge and more) is dry run step by step and returns a `preview` and a `signLink`. Show the user the preview first (balances before and after, fees, the dry run result), then the sign link. The user signs in their own wallet; the API never holds keys. `explain_tx` decodes any sign link or transaction before signing.

## Notes

- Answers are data, not financial advice.
- Wallet reads are refreshed about once an hour and served from that read in between; `wallet_activity` shows what changed.
"#;

static SKILL_DIGEST: LazyLock<String> = LazyLock::new(|| {
    let d: String = Sha256::digest(SKILL.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{d}")
});

/// `GET /.well-known/agent-skills/index.json`.
pub async fn skills_index() -> Response {
    let body = json!({
        "$schema": "https://schemas.agentskills.io/discovery/0.2.0/schema.json",
        "skills": [{
            "name": "btb-finance-defi",
            "type": "skill-md",
            "description": "DeFi data and sign-link transactions across EVM chains and Solana through the BTB Finance API and MCP server: wallets, pools with risk grades, yields, lending, token safety, swaps and bridges.",
            "url": "/.well-known/agent-skills/btb-finance-defi/SKILL.md",
            "digest": *SKILL_DIGEST
        }]
    });
    ([(header::CONTENT_TYPE, "application/json"), (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "public, max-age=3600")], body.to_string()).into_response()
}

/// `GET /.well-known/agent-skills/btb-finance-defi/SKILL.md`.
pub async fn skill_md() -> Response {
    ([(header::CONTENT_TYPE, "text/markdown; charset=utf-8"), (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "public, max-age=3600")], SKILL).into_response()
}

/// `GET /auth.md`: how an agent gets access, in plain markdown.
pub async fn auth_md(h: HeaderMap) -> Response {
    let base = crate::base_url(&h);
    let body = format!(
        "# Access to the BTB Finance API\n\n\
## No sign up needed\n\n\
Every read tool works without a key, rate limited per IP. Call the MCP server at `{base}/mcp` or REST at `{base}/api/v1/tools/{{tool}}`.\n\n\
## Free API key (higher rate limit)\n\n\
1. The user signs in at `{base}/account` with a wallet (a signed message, no transaction and no gas) or with Google.\n\
2. They create a key on that page and give it to the agent.\n\
3. The agent sends it on every request as the header `x-api-key: <key>`.\n\n\
Agents cannot create accounts or keys on their own: the user signs in and hands the key over, and can revoke it at any time on the same page.\n\n\
Programmatic wallet sign in, for apps acting with the user present: `GET {base}/api/v1/auth/message?wallet=<0x address>` returns a message to sign; `POST {base}/api/v1/auth/verify` with JSON `{{\"wallet\", \"signature\"}}` starts a session.\n\n\
## Pay per call (x402)\n\n\
Paid routes are at `{base}/api/x402/{{tool}}`. An unpaid call answers HTTP 402 with the price and payment details; pay in USDC and retry with the payment header. Manifest: `{base}/.well-known/x402.json`.\n\n\
## Signing transactions\n\n\
The API never signs and never asks for private keys. `build_*` tools return a sign link the user opens and signs in their own wallet.\n\n\
## Contact\n\n\
hello@btb.finance\n"
    );
    ([(header::CONTENT_TYPE, "text/markdown; charset=utf-8"), (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "public, max-age=3600")], body).into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn skill_digest_is_sha256_hex() {
        let d = &*super::SKILL_DIGEST;
        assert!(d.starts_with("sha256:") && d.len() == 7 + 64 && d[7..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn link_header_is_valid() {
        assert!(axum::http::HeaderValue::from_str(super::LINK).is_ok());
    }
}

/// Markdown for agents on psxlens.com, our own version of Cloudflare's paid toggle: a GET that asks for
/// `Accept: text/markdown` (or `?format=md`) gets the same public page converted from HTML to clean markdown.
/// Browsers keep getting HTML. The HTML underneath still comes from the shared answer cache, so a flood of
/// markdown requests costs one render plus a quick conversion each.
pub async fn markdown_pages(mut req: Request, next: Next) -> Response {
    let wants = req.method() == axum::http::Method::GET
        && (req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("text/markdown"))
            || req.uri().query().is_some_and(|q| q.split('&').any(|p| p == "format=md")));
    let path = req.uri().path().to_string();
    if !wants || path.starts_with("/portfolio") || path.starts_with("/oauth") || path.starts_with("/api/") {
        let mut r = next.run(req).await;
        if r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("text/html")) {
            r.headers_mut().append(header::VARY, HeaderValue::from_static("accept"));
        }
        return r;
    }
    // Ask for plain bytes underneath: the conversion needs the HTML, not a gzip stream.
    req.headers_mut().remove(header::ACCEPT_ENCODING);
    req.headers_mut().insert(header::ACCEPT, HeaderValue::from_static("text/html"));
    let r = next.run(req).await;
    let html = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("text/html"));
    if !html || r.headers().contains_key(header::CONTENT_ENCODING) {
        return r;
    }
    let (parts, body) = r.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 8 * 1024 * 1024).await else {
        return (StatusCode::BAD_GATEWAY, "page too large").into_response();
    };
    let md = to_markdown(&String::from_utf8_lossy(&bytes));
    let mut out = (parts.status, md).into_response();
    let h = out.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/markdown; charset=utf-8"));
    h.insert(header::VARY, HeaderValue::from_static("accept"));
    if let Some(cc) = parts.headers.get(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, cc.clone());
    }
    if let Some(v) = parts.headers.get("x-cache") {
        h.insert("x-cache", v.clone());
    }
    out
}

/// HTML page to markdown: the title as the heading, then the main content without menus, scripts or forms.
pub(crate) fn to_markdown(html: &str) -> String {
    let title = html.split_once("<title>").and_then(|(_, r)| r.split_once("</title>")).map(|(t, _)| t.trim()).unwrap_or("");
    let title = title.replace("&amp;", "&").replace("&#39;", "'").replace("&quot;", "\"");
    // Prefer <main> when the page has one: it skips the header and footer menus.
    let main = html.split_once("<main").and_then(|(_, r)| r.split_once('>')).and_then(|(_, r)| r.rsplit_once("</main>")).map(|(m, _)| m);
    let conv = htmd::HtmlToMarkdown::builder().skip_tags(vec!["script", "style", "noscript", "svg", "nav", "header", "footer", "form", "button", "head", "template", "iframe"]).build();
    let body = conv.convert(main.unwrap_or(html)).unwrap_or_default();
    // Collapse the blank runs layout markup leaves behind.
    let mut out = String::with_capacity(body.len() + title.len() + 4);
    if !title.is_empty() {
        out.push_str(&format!("# {title}\n\n"));
    }
    let mut blank = 0;
    for line in body.lines() {
        let l = line.trim_end();
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod md_tests {
    #[test]
    fn converts_main_content_only() {
        let html = "<html><head><title>OGDC Share Price &amp; Dividends</title><script>x()</script></head><body><header><nav><a href='/'>Home</a></nav></header><main><h1>OGDC</h1><p>Price <b>Rs 289</b></p><table><tr><th>A</th></tr><tr><td>1</td></tr></table></main><footer>f</footer></body></html>";
        let md = super::to_markdown(html);
        assert!(md.starts_with("# OGDC Share Price & Dividends\n"));
        assert!(md.contains("Rs 289"));
        assert!(!md.contains("x()"), "scripts dropped");
        assert!(!md.contains("Home"), "menus dropped");
        assert!(!md.lines().any(|l| l.trim() == "f"), "footer dropped");
    }
}

/// Tools a browser agent may call from a BTB page (WebMCP). All are reads; the same answers as REST and MCP.
const PAGE_TOOLS: &[&str] = &[
    "top_pools", "search_pools", "pool_details", "best_pools_for", "compare_yield", "lending_rates", "staking_rates",
    "wallet_overview", "wallet_positions", "quick_token_check", "token_price", "price", "find_token", "lp_range_sim", "btb_rewards",
];

static WEBMCP_JS: LazyLock<String> = LazyLock::new(|| {
    let defs: Vec<serde_json::Value> = crate::tools::definitions()
        .into_iter()
        .filter(|d| d["name"].as_str().is_some_and(|n| PAGE_TOOLS.contains(&n)))
        .map(|d| json!({ "name": d["name"], "title": d["title"], "description": d["description"], "inputSchema": d["inputSchema"] }))
        .collect();
    format!(
        r#"/* WebMCP: BTB Finance tools for AI agents in the browser. Each tool calls the public REST API. */
(function () {{
  var mc = document.modelContext || navigator.modelContext;
  if (!mc || typeof mc.registerTool !== "function") return;
  var defs = {defs};
  defs.forEach(function (d) {{
    try {{
      var p = mc.registerTool({{
        name: d.name,
        title: d.title,
        description: d.description,
        inputSchema: d.inputSchema,
        annotations: {{ readOnlyHint: true }},
        execute: function (args) {{
          return fetch("/api/v1/tools/" + d.name, {{ method: "POST", headers: {{ "content-type": "application/json" }}, body: JSON.stringify(args || {{}}) }})
            .then(function (r) {{ return r.text(); }})
            .then(function (t) {{ return {{ content: [{{ type: "text", text: t }}] }}; }});
        }}
      }});
      if (p && p.catch) p.catch(function () {{}});
    }} catch (e) {{}}
  }});
}})();
"#,
        defs = serde_json::Value::Array(defs)
    )
});

/// `GET /webmcp.js`.
pub async fn webmcp_js() -> Response {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8"), (header::CACHE_CONTROL, "public, max-age=86400, stale-while-revalidate=604800")], WEBMCP_JS.as_str()).into_response()
}
