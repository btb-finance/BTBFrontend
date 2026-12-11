//! The Mine page (`/mine`): BTB's weekly payout today (the pot, when it pays, your XP and share), and the place where
//! mining will live once it opens. Every number comes from the `btb_rewards` tool.

use super::*;

const STYLE: &str = r#"<style>
.mtiles{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin:16px 0}
.mtile{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px 16px;min-width:0}.mtile .k{color:var(--mute);font-size:12px;text-transform:uppercase;letter-spacing:.06em}.mtile .v{font-family:"JetBrains Mono",ui-monospace,monospace;font-size:22px;font-weight:600;margin-top:4px;overflow-wrap:anywhere}.mtile .s{color:var(--mute);font-size:12.5px;margin-top:2px;font-family:"JetBrains Mono",ui-monospace,monospace}
.mtile.hot{border-color:var(--gold);background:linear-gradient(135deg,rgba(124,155,255,.12),transparent)}.mtile.hot .v{color:var(--gold)}
.mtile.wide{grid-column:1/-1}.mtile .btn{margin-top:8px;width:100%;height:44px}
.mh{display:flex;align-items:baseline;justify-content:space-between;margin:24px 0 8px}.mh h2{margin:0;font-size:17px}
.mrows{background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden}.mrow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.mrow:last-child{border-bottom:0}.mrow .a{font-weight:600}.mrow .v{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:600}.mrow .b{color:var(--mute);font-size:12.5px}.mrow .c{text-align:right;color:var(--mute);font-size:12.5px}
@keyframes pfp{0%,100%{opacity:.35}50%{opacity:.75}}.skel{background:var(--card2);border-radius:10px;animation:pfp 1.2s ease-in-out infinite}
@media (max-width:640px){.mrows{border-radius:0;border-left:0;border-right:0;margin-left:-6px;margin-right:-6px}.mtile .v{font-size:20px}}
</style>"#;

/// 1234567.8 -> "1,234,568".
fn big(v: f64) -> String {
    let d = (v.round().max(0.0) as u64).to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

/// 53.2 hours -> "2d 5h"; 5.5 -> "5h 30m"; under an hour -> "12m".
fn countdown(hours: f64) -> String {
    let m = (hours * 60.0).round().max(0.0) as u64;
    let (d, h, mm) = (m / 1440, (m % 1440) / 60, m % 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {mm}m") } else { format!("{mm}m") }
}

fn dollars(v: &Value) -> String {
    v.as_f64().map(|x| if x >= 1.0 { usd(x) } else { format!("${:.2}", x) }).unwrap_or_default()
}

/// `/mine`: the page answers at once; the numbers fill in.
pub async fn mine() -> Response {
    let mut pg = Page::new("Mine", "mine", None);
    pg.tools.push("btb_rewards");
    pg.extra_js = Some(super::swap_page::FILL_JS);
    let body = format!(
        r#"{STYLE}<h1 class="sr">Mine</h1>{}"#,
        super::swap_page::pending("/mine/data").replace(r#"<div class="qcard"><div class="skel" style="height:150px;margin:8px 0"></div></div>"#, r#"<div class="mtiles"><div class="mtile skel" style="height:86px"></div><div class="mtile skel" style="height:86px"></div><div class="mtile skel" style="height:86px"></div><div class="mtile skel" style="height:86px"></div></div>"#)
    );
    ok(pg.render(&body), "no-store")
}

/// `/mine/data`: the page body as a fragment.
pub async fn mine_data(State(app): State<App>, h: HeaderMap) -> Response {
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    let ck = wallet.clone().unwrap_or_else(|| "anon".into());
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&ck).filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, h)| h.clone())) {
        return super::swap_page::fragment(hit);
    }
    let a = match &wallet { Some(w) => args(&[("wallet", json!(w))]), None => Map::new() };
    match api(&app, "btb_rewards", a).await {
        Ok(r) => {
            let html = render(&r, wallet.is_some());
            if let Ok(mut g) = CACHE.write() {
                if g.len() > 256 {
                    g.retain(|_, (t, _)| t.elapsed().as_secs() < 60);
                }
                g.insert(ck, (std::time::Instant::now(), html.clone()));
            }
            super::swap_page::fragment(html)
        }
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

fn render(r: &Value, has_wallet: bool) -> String {
    let tile = |k: &str, v: &str, sub: &str, cls: &str| format!(r#"<div class="mtile {cls}"><div class="k">{}</div><div class="v">{}</div>{}</div>"#, esc(k), esc(v), if sub.is_empty() { String::new() } else { format!(r#"<div class="s">{}</div>"#, esc(sub)) });
    let mut h = String::from(STYLE);
    h.push_str(r#"<div class="mtiles">"#);
    h.push_str(&tile("Mining", "Soon", "", "hot"));
    h.push_str(&tile("Pays in", &countdown(num(&r["hoursLeft"])), "Friday 00:00 UTC", ""));
    h.push_str(&tile("This week's pot", &format!("{} BTB", big(num(&r["potBtb"]))), &dollars(&r["potUsd"]), "wide"));
    if let Some(w) = r["wallet"].as_object().filter(|_| has_wallet) {
        let w = Value::Object(w.clone());
        h.push_str(&tile("Your XP", &big(num(&w["xpThisWeek"])), &format!("of {}", big(num(&w["allXpThisWeek"]))), ""));
        h.push_str(&tile("Your share", &format!("{}%", plain_pct(num(&w["sharePct"]))), "", ""));
        h.push_str(&tile("Estimated", &format!("{} BTB", big(num(&w["estimatedBtb"]))), &dollars(&w["estimatedUsd"]), "wide"));
        let claim = &w["claimable"];
        if claim.as_f64().map(|c| c > 0.0).unwrap_or(false) || claim.is_array() && !claim.as_array().unwrap().is_empty() {
            h.push_str(&tile("To claim", &match claim { Value::Number(n) => n.to_string(), other => other.to_string().chars().take(40).collect() }, "", "wide"));
        }
    } else if !has_wallet {
        h.push_str(&format!(r#"<div class="mtile wide"><div class="k">Your share</div>{}</div>"#, super::swap_page::connect_button("Connect wallet")));
    }
    h.push_str("</div>");
    let weeks = r["pastWeeks"].as_array().cloned().unwrap_or_default();
    if !weeks.is_empty() {
        h.push_str(r#"<div class="mh"><h2>Past weeks</h2></div><div class="mrows">"#);
        for w in &weeks {
            h.push_str(&format!(
                r#"<div class="mrow"><div class="a">{}</div><div class="v">{} BTB</div><div class="b">{} wallets</div><div class="c">{} XP</div></div>"#,
                esc(s(w, "weekEnded")), big(num(&w["potBtb"])), big(num(&w["wallets"])), big(num(&w["totalXp"]))
            ));
        }
        h.push_str("</div>");
    }
    h
}

/// 0.27 -> "0.27", 12 -> "12".
fn plain_pct(x: f64) -> String {
    let t = format!("{x:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_page() {
        assert_eq!(big(1234567.8), "1,234,568");
        assert_eq!(countdown(53.2), "2d 5h");
        assert_eq!(countdown(5.5), "5h 30m");
        assert_eq!(countdown(0.2), "12m");
        assert_eq!(plain_pct(0.27), "0.27");
        assert_eq!(plain_pct(12.0), "12");
        let r = json!({ "potBtb": "250000.5", "potUsd": 123.45, "hoursLeft": 30.0, "pastWeeks": [{ "weekEnded": "2026-11-28", "potBtb": "100000", "wallets": 24, "totalXp": 5000 }],
            "wallet": { "xpThisWeek": 800, "allXpThisWeek": 5000, "sharePct": 16, "estimatedBtb": 40000, "estimatedUsd": 19.2, "claimable": 0 } });
        let with = render(&r, true);
        for want in ["Mining", "Soon", "1d 6h", "250,001 BTB", "$123.45", "Your XP", "16%", "40,000 BTB", "Past weeks", "2026-11-28", "24 wallets"] {
            assert!(with.contains(want), "missing {want}");
        }
        assert!(!with.contains("To claim"));
        let without = render(&r, false);
        assert!(without.contains("Connect wallet") && !without.contains("Your XP"));
    }
}
