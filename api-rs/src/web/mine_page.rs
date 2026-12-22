//! The Mine page (`/mine`): BTB's weekly payout today (the pot, when it pays, your XP and share), and the place where
//! mining will live once it opens. Every number comes from the `btb_rewards` tool.

use super::*;

const STYLE: &str = r#"<style>
.mtiles{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin:16px 0}
.mtile{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px 16px;min-width:0}.mtile .k{color:var(--mute);font-size:var(--t-foot);text-transform:none;letter-spacing:0}.mtile .v{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title2);font-weight:600;margin-top:4px;overflow-wrap:anywhere}.mtile .s{color:var(--mute);font-size:var(--t-foot);margin-top:2px;font-family:var(--font);font-variant-numeric:tabular-nums}
.mtile.hot{border-color:var(--gold);background:linear-gradient(135deg,rgba(124,155,255,.12),transparent)}.mtile.hot .v{color:var(--gold)}
.mtile.wide{grid-column:1/-1}.mtile .btn{margin-top:8px;width:100%;height:44px}
.mh{display:flex;align-items:baseline;justify-content:space-between;margin:24px 0 8px}.mh h2{margin:0;font-size:var(--t-head)}
.mrows{background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden}.mrow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.mrow:last-child{border-bottom:0}.mrow .a{font-weight:600}.mrow .v{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600}.mrow .b{color:var(--mute);font-size:var(--t-foot)}.mrow .c{text-align:right;color:var(--mute);font-size:var(--t-foot)}
@keyframes pfp{0%,100%{opacity:.35}50%{opacity:.75}}.skel{background:var(--card2);border-radius:10px;animation:pfp 1.2s ease-in-out infinite}
@media (max-width:640px){.mrows{border-radius:0;border-left:0;border-right:0;margin-left:-6px;margin-right:-6px}.mtile .v{font-size:var(--t-title3)}}
</style>"#;

/// 1234567.8 -> "1,234,568".
pub(super) fn big(v: f64) -> String {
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
pub(super) fn countdown(hours: f64) -> String {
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
        r#"{STYLE}{CHECKIN_JS}<h1 class="sr">Mine</h1>{}"#,
        super::swap_page::pending("/mine/data").replace(r#"<div class="qcard"><div class="skel" style="height:150px;margin:8px 0"></div></div>"#, r#"<div class="mtiles"><div class="mtile skel" style="height:86px"></div><div class="mtile skel" style="height:86px"></div><div class="mtile skel" style="height:86px"></div><div class="mtile skel" style="height:86px"></div></div>"#)
    );
    ok(pg.render(&body), "no-store")
}

static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String)>>> =
    std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));

/// The check-in button: a random id this browser keeps and a hash of a few browser traits go with it (the same as the
/// old site sent, so one person's wallets still match up); the server adds a salted hash of the IP. Nothing to sign.
pub(super) const CHECKIN_JS: &str = r#"<script>(function(){
var q=new URLSearchParams(location.search).get('ref');if(q&&/^[0-9a-fA-F]{8}$/.test(q)){try{localStorage.setItem('btb:ref',q)}catch(_){}}
function dev(){try{var d=localStorage.getItem('btb:device');if(d&&/^[A-Za-z0-9-]{8,64}$/.test(d))return d;d=crypto.randomUUID();localStorage.setItem('btb:device',d);return d}catch(_){return crypto.randomUUID()}}
async function fp(){var n=navigator;var t=[n.userAgent,n.language,(n.languages||[]).join(','),Intl.DateTimeFormat().resolvedOptions().timeZone,screen.width+'x'+screen.height+'x'+screen.colorDepth,String(window.devicePixelRatio),String(n.hardwareConcurrency??''),String(n.deviceMemory??''),n.platform].join('|');var h=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(t));return Array.from(new Uint8Array(h)).map(function(b){return b.toString(16).padStart(2,'0')}).join('').slice(0,32)}
document.addEventListener('click',async function(e){var b=e.target.closest('[data-checkin]');if(!b||b.disabled)return;b.disabled=true;var out=document.getElementById('ckmsg');b.textContent='Checking in...';
var f;try{f=await fp()}catch(_){}var ref;try{ref=localStorage.getItem('btb:ref')||undefined}catch(_){}
try{var r=await fetch('/mine/checkin',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({deviceId:dev(),fpHash:f,ref:ref})});var j=await r.json().catch(function(){return{}});
if(!r.ok){b.disabled=false;b.textContent='Check in';if(out)out.textContent=j.error||'Could not check in. Try again.';return}
var m=j.alreadyCheckedIn?'Already checked in today.':('Day '+j.newStreak+': +'+Math.round(j.earned||0).toLocaleString()+' XP'+(j.needsLp?'. No daily XP today: it needs an LP position worth $1.':''));
b.textContent='Checked in';if(out)out.textContent=m;setTimeout(function(){location.reload()},1600)}catch(_){b.disabled=false;b.textContent='Check in';if(out)out.textContent='Could not check in. Try again.'}})})();</script>"#;

/// `POST /mine/checkin`: the connected wallet (cookie) checks in. Convex, while the old site still runs, forwards its
/// check-ins here with the shared secret and the visitor's IP.
pub async fn checkin(State(app): State<App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let hv = |k: &str| h.get(k).and_then(|x| x.to_str().ok()).map(|s| s.split(',').next().unwrap_or("").trim().to_string()).filter(|s| !s.is_empty());
    let forwarded = crate::rewards::secret_ok(hv("x-btb-forward").as_deref());
    let (wallet, ip) = if forwarded {
        (v["walletAddress"].as_str().map(str::to_lowercase), hv("x-client-ip").unwrap_or_default())
    } else {
        (cookie_wallet(&h), hv("cf-connecting-ip").or_else(|| hv("x-forwarded-for")).or_else(|| hv("x-real-ip")).unwrap_or_default())
    };
    let Some(wallet) = wallet.filter(|w| is_evm(w)) else {
        return (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "Connect an EVM wallet first." }))).into_response();
    };
    let signal = crate::rewards::Signal { ip, device_id: crate::rewards::clean_id(v["deviceId"].as_str()), fp_hash: crate::rewards::clean_id(v["fpHash"].as_str()) };
    match crate::rewards::check_in(&app, &wallet, signal, v["ref"].as_str()).await {
        Ok(r) => {
            if let Ok(mut g) = CACHE.write() {
                g.remove(&wallet.to_lowercase());
                g.remove(&wallet);
            }
            axum::Json(r).into_response()
        }
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({ "error": e }))).into_response(),
    }
}

/// `/mine/data`: the page body as a fragment.
pub async fn mine_data(State(app): State<App>, h: HeaderMap) -> Response {
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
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
    h.push_str(&tile("This week's pot", &format!("{} BTB", big(num(&r["potBtb"]))), &dollars(&r["potUsd"]), "wide hot"));
    h.push_str(&tile("Pays in", &countdown(num(&r["hoursLeft"])), "Friday 00:00 UTC", ""));
    h.push_str(&tile("Mining", "Soon", "Not open yet", ""));
    if let Some(w) = r["wallet"].as_object().filter(|_| has_wallet) {
        let w = Value::Object(w.clone());
        h.push_str(&tile("Your XP", &big(num(&w["xpThisWeek"])), &format!("of {}", big(num(&w["allXpThisWeek"]))), ""));
        h.push_str(&tile("Your share", &format!("{}%", plain_pct(num(&w["sharePct"]))), "", ""));
        h.push_str(&tile("Estimated", &format!("{} BTB", big(num(&w["estimatedBtb"]))), &dollars(&w["estimatedUsd"]), "wide"));
        if w.get("checkedInToday").is_some() {
            let streak = num(&w["streak"]);
            let (label, sub) = if w["checkedInToday"] == true {
                ("Checked in today".to_string(), format!("Day {} streak. Come back tomorrow for +{} XP.", big(streak), big((num(&w["nextCheckInXp"]) + 2.0).min(50.0))))
            } else {
                (format!("+{} XP", big(num(&w["nextCheckInXp"]))), if streak > 0.0 { format!("Day {} streak: keep it going", big(streak)) } else { "Start a streak: more XP every day".to_string() })
            };
            let button = if w["checkedInToday"] == true { String::new() } else { r#"<button class="btn" data-checkin>Check in</button>"#.to_string() };
            h.push_str(&format!(r#"<div class="mtile wide hot"><div class="k">Daily check-in</div><div class="v">{}</div><div class="s" id="ckmsg">{}</div>{button}</div>"#, esc(&label), esc(&sub)));
        }
        let claim = num(&w["toClaimBtb"]);
        if claim > 0.0 {
            h.push_str(&format!(r#"<div class="mtile wide"><div class="k">To claim</div><div class="v">{} BTB</div><div class="s">From past weeks</div><a class="btn" href="https://btb.finance/dashboard" target="_blank" rel="noopener">Claim</a></div>"#, big(claim)));
        }
    } else if !has_wallet {
        h.push_str(&format!(r#"<div class="mtile wide"><div class="k">Your share</div>{}</div>"#, super::swap_page::connect_button("Connect wallet")));
    }
    h.push_str("</div>");
    if has_wallet {
        let recent = r["wallet"]["recentXp"].as_array().cloned().unwrap_or_default();
        if !recent.is_empty() {
            h.push_str(r#"<div class="mh"><h2>Your XP</h2></div><div class="mrows">"#);
            for x in &recent {
                let day = s(x, "at").get(..10).unwrap_or("");
                h.push_str(&format!(r#"<div class="mrow"><div class="a">{}</div><div class="v">+{}</div><div class="b">{}</div><div class="c"></div></div>"#, esc(s(x, "reason")), big(num(&x["xp"])), esc(day)));
            }
            h.push_str("</div>");
        }
        let paid = r["wallet"]["payouts"].as_array().cloned().unwrap_or_default();
        if !paid.is_empty() {
            h.push_str(r#"<div class="mh"><h2>Sent to you</h2></div><div class="mrows">"#);
            for p in &paid {
                let state = match p["tx"].as_str() {
                    Some(tx) => format!(r#"<a href="{}" target="_blank" rel="noopener">{}</a>"#, esc(tx), esc(s(p, "state"))),
                    None => esc(s(p, "state")),
                };
                h.push_str(&format!(r#"<div class="mrow"><div class="a">Week ended {}</div><div class="v">{} BTB</div><div class="b">{state}</div><div class="c"></div></div>"#, esc(s(p, "weekEnded")), big(num(&p["btb"]))));
            }
            h.push_str("</div>");
        }
        if let Some(link) = r["wallet"]["inviteLink"].as_str() {
            h.push_str(&format!(r#"<div class="mh"><h2>Invite friends</h2></div><div class="mrows"><div class="mrow"><div class="a" style="overflow-wrap:anywhere">{}</div><div class="v">10%</div><div class="b">You earn 10% of the XP every friend earns.</div><div class="c">{} XP so far</div></div></div>"#, esc(link), big(num(&r["wallet"]["referralXp"]))));
        }
    }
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
            "wallet": { "xpThisWeek": 800, "allXpThisWeek": 5000, "sharePct": 16, "estimatedBtb": 40000, "estimatedUsd": 19.2, "toClaimBtb": null, "claimable": [] } });
        let with = render(&r, true);
        for want in ["Mining", "Soon", "1d 6h", "250,001 BTB", "$123.45", "Your XP", "16%", "40,000 BTB", "Past weeks", "2026-11-28", "24 wallets"] {
            assert!(with.contains(want), "missing {want}");
        }
        assert!(!with.contains("To claim"));
        let mut owed = r.clone();
        owed["wallet"]["claimable"] = json!([{ "amountRaw": "664941101206355450569159", "epochId": 1 }]);
        owed["wallet"]["toClaimBtb"] = json!("664941.101206355450569159");
        let owed = render(&owed, true);
        assert!(owed.contains("664,941 BTB") && !owed.contains("amountRaw"), "{owed}");
        let without = render(&r, false);
        assert!(without.contains("Connect wallet") && !without.contains("Your XP"));
    }
}
