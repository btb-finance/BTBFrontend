//! The Scan page (`/scan`): is this token safe to buy. Type a token name or paste an address, pick a chain, and read the
//! free basic check (`quick_token_check`) and the newest full scan if one ran in the last 24 hours (`token_safety`).
//! A name is turned into an address by `find_token`. Running a new paid full scan is not part of this page yet.

use super::*;

const CHAINS: [(&str, &str); 9] = [("ethereum", "Ethereum"), ("base", "Base"), ("bnb", "BNB Chain"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism"), ("polygon", "Polygon"), ("robinhood", "Robinhood"), ("unichain", "Unichain"), ("solana", "Solana")];

const STYLE: &str = r#"<style>
.scform{display:grid;gap:8px;margin:8px 0}.scform input,.scform select{height:46px;border-radius:12px;border:1px solid var(--line2);background:var(--card2);color:var(--text);padding:0 16px;font-size:16px;min-width:0;width:100%}.scform .btn{height:46px}
.sctiles{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin:12px 0}.sctile{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:12px 16px;min-width:0}.sctile .k{color:var(--mute);font-size:12px;text-transform:uppercase}.sctile .v{font-family:"JetBrains Mono",ui-monospace,monospace;font-size:19px;font-weight:600;margin-top:2px;overflow-wrap:anywhere}.sctile.ok .v{color:var(--green)}.sctile.bad .v{color:var(--red)}.sctile.warn .v{color:var(--gold)}.sctile.wide{grid-column:1/-1}
.scflag{padding:12px 16px;border-bottom:1px solid var(--line);color:var(--soft)}.scflag:last-child{border-bottom:0}
</style>"#;

fn chain_of(qm: &HashMap<String, String>) -> &'static str {
    CHAINS.iter().map(|c| c.0).find(|c| *c == q(qm, "chain")).unwrap_or("base")
}

fn is_addr(t: &str) -> bool {
    t.len() == 42 && t.starts_with("0x") && t[2..].chars().all(|c| c.is_ascii_hexdigit())
}

fn tile(k: &str, v: &str, cls: &str, wide: bool) -> String {
    format!(r#"<div class="sctile {cls}{}"><div class="k">{}</div><div class="v">{}</div></div>"#, if wide { " wide" } else { "" }, esc(k), esc(v))
}

fn tax(v: &Value) -> String {
    v.as_f64().map(|x| format!("{x:.1}%")).unwrap_or_else(|| "unknown".into())
}

fn yes_no_tile(k: &str, v: &Value, good_when: bool) -> String {
    match v.as_bool() {
        Some(b) => tile(k, if b { "Yes" } else { "No" }, if b == good_when { "ok" } else { "bad" }, false),
        None => tile(k, "unknown", "", false),
    }
}

/// The page body from the two tool answers. Pure, so it is tested.
fn render(quick: &Result<Value, String>, scan: Option<&Value>) -> String {
    let mut h = String::from(STYLE);
    match quick {
        Ok(v) => {
            let flags: Vec<String> = v["flags"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(String::from)).collect()).unwrap_or_default();
            let verdict_cls = if v["honeypot"].as_bool() == Some(true) || !flags.is_empty() { "bad" } else { "ok" };
            h.push_str(&format!(r#"<div class="sctiles">{}"#, tile(&if s(v, "symbol").is_empty() { "Token".to_string() } else { s(v, "symbol").to_string() }, s(v, "verdict"), verdict_cls, true)));
            h.push_str(&yes_no_tile("Honeypot", &v["honeypot"], false));
            h.push_str(&yes_no_tile("Open source", &v["openSource"], true));
            h.push_str(&tile("Buy tax", &tax(&v["buyTaxPct"]), "", false));
            h.push_str(&tile("Sell tax", &tax(&v["sellTaxPct"]), "", false));
            if let Some(n) = v["holders"].as_f64() {
                h.push_str(&tile("Holders", &thousands(n.max(0.0) as u64), "", false));
            }
            h.push_str("</div>");
            if !flags.is_empty() {
                h.push_str(&format!(r#"<div class="rows">{}</div>"#, flags.iter().map(|f| format!(r#"<div class="scflag">{}</div>"#, esc(f))).collect::<String>()));
            }
            if !s(v, "source").is_empty() {
                h.push_str(&format!(r#"<div class="pad muted" style="font-size:12px">{}</div>"#, esc(s(v, "source"))));
            }
        }
        Err(e) => h.push_str(&note(e, true)),
    }
    match scan {
        Some(sc) if sc["scanned"].as_bool() != Some(false) && sc["score"].is_number() => {
            let score = sc["score"].as_f64().unwrap_or(0.0);
            let cls = if score >= 70.0 { "ok" } else if score >= 40.0 { "warn" } else { "bad" };
            h.push_str(r#"<div class="pfh"><h2>Full scan</h2></div><div class="sctiles">"#);
            h.push_str(&tile("Score", &format!("{score:.0} of 100"), cls, false));
            if let Some(l) = sc["lpLockedPct"].as_f64() {
                h.push_str(&tile("Liquidity locked", &format!("{l:.0}%"), "", false));
            }
            h.push_str(&yes_no_tile("Proxy contract", &sc["proxy"], false));
            if let Some(t) = sc["scannedAt"].as_str() {
                h.push_str(&tile("Scanned", t.get(..16).unwrap_or(t).replace('T', " ").as_str(), "", false));
            }
            h.push_str("</div>");
            let flags: Vec<&str> = sc["flags"].as_array().map(|a| a.iter().filter_map(|f| f.as_str()).collect()).unwrap_or_default();
            if !flags.is_empty() {
                h.push_str(&format!(r#"<div class="rows">{}</div>"#, flags.iter().map(|f| format!(r#"<div class="scflag">{}</div>"#, esc(f))).collect::<String>()));
            }
        }
        Some(_) => h.push_str(r#"<div class="pad muted">No full scan in the last 24 hours.</div>"#),
        None => {}
    }
    h
}

/// `/scan`: the form answers at once; the check fills in.
pub async fn scan(Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let token = q(&qm, "token");
    let mut pg = Page::new("Scan", "scan", None);
    pg.tools.extend(["quick_token_check", "token_safety", "find_token"]);
    pg.extra_js = Some(super::swap_page::FILL_JS);
    let opts: String = CHAINS.iter().map(|(v, l)| format!(r#"<option value="{v}"{}>{l}</option>"#, if *v == chain { " selected" } else { "" })).collect();
    let result = if token.is_empty() { String::new() } else { super::swap_page::pending(&format!("/scan/data?chain={chain}&token={}", urlenc(token))) };
    let body = format!(
        r#"{STYLE}<h1 class="sr">Scan</h1><form class="scform" method="get" action="/scan"><input name="token" aria-label="Token name or address" placeholder="Token name or address" value="{}" autocomplete="off" spellcheck="false"><select name="chain" aria-label="Select network">{opts}</select><button class="btn go" type="submit">Check token</button></form>{result}"#,
        esc(token)
    );
    ok(pg.render(&body), "no-store")
}

/// `/scan/data`: the checks as a fragment.
pub async fn data(State(app): State<App>, Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let mut token = q(&qm, "token").to_string();
    let solana = chain == "solana";
    if token.is_empty() || token.len() > 80 {
        return super::swap_page::fragment(note("Type a token name or address.", true));
    }
    if !solana && !is_addr(&token) {
        match api(&app, "find_token", args(&[("query", json!(token)), ("chain", json!(chain))])).await {
            Ok(v) => match v["tokens"].as_array().and_then(|a| a.first()).and_then(|t| t["address"].as_str()) {
                Some(a) => token = a.to_string(),
                None => return super::swap_page::fragment(note("No token with that name on this chain.", true)),
            },
            Err(e) => return super::swap_page::fragment(note(&e, true)),
        }
    }
    let (quick, scan) = futures::join!(
        api(&app, "quick_token_check", args(&[("chain", json!(chain)), ("token", json!(token))])),
        async { if solana { None } else { api(&app, "token_safety", args(&[("chain", json!(chain)), ("token", json!(token))])).await.ok() } }
    );
    super::swap_page::fragment(render(&quick, scan.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_checks() {
        let quick = Ok(json!({ "symbol": "WETH", "honeypot": false, "buyTaxPct": null, "sellTaxPct": 1.5, "holders": 5389715, "openSource": true, "flags": [], "verdict": "no red flags in the basic check", "source": "GoPlus (free basic check)" }));
        let scan = json!({ "score": 82, "flags": ["Owner can pause"], "proxy": false, "lpLockedPct": 95.0, "scannedAt": "2026-12-06T10:15:00Z" });
        let h = render(&quick, Some(&scan));
        for want in ["WETH", "no red flags", "Honeypot", "unknown", "1.5%", "5,389,715", "Full scan", "82 of 100", "95%", "Owner can pause", "2026-12-06 10:15"] {
            assert!(h.contains(want), "missing {want}");
        }
        let bad = render(&Ok(json!({ "honeypot": true, "flags": ["honeypot"], "verdict": "danger" })), Some(&json!({ "scanned": false })));
        assert!(bad.contains("sctile bad") && bad.contains("No full scan"));
        assert!(render(&Err("boom".into()), None).contains("boom"));
        assert!(is_addr("0x4200000000000000000000000000000000000006") && !is_addr("PEPE"));
        assert_eq!(chain_of(&[("chain".to_string(), "nope".to_string())].into_iter().collect()), "base");
    }
}
