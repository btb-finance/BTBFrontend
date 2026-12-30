//! `/btb-pairs`: every BTB pool pair on Ethereum, what it holds, what it earned, who owns its LP, and the tax that
//! becomes the Friday payout. Every number comes from the `btb_pairs` tool.

use super::*;

pub(super) const STYLE: &str = r#"<style>
.ptiles{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin:16px 0}
.ptile{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:14px 16px;min-width:0}.ptile .k{color:var(--mute);font-size:var(--t-foot);text-transform:none;letter-spacing:0}.ptile .v{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-title3);font-weight:600;margin-top:4px}.ptile .s{color:var(--mute);font-size:var(--t-foot);margin-top:2px}
.ptable{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:var(--r-in);overflow:hidden;font-size:var(--t-sub)}.ptable th,.ptable td{padding:10px 12px;border-bottom:1px solid var(--line);text-align:right;white-space:nowrap}.ptable th{color:var(--mute);font-weight:400;font-size:var(--t-foot)}.ptable th:first-child,.ptable td:first-child{text-align:left}.ptable td.m{font-family:var(--mono)}.pwrap{overflow-x:auto}
@media (max-width:760px){.ptiles{grid-template-columns:repeat(2,minmax(0,1fr))}.ptable .opt{display:none}}
@keyframes pfp{0%,100%{opacity:.35}50%{opacity:.75}}.skel{background:var(--card2);border-radius:var(--r-in);animation:pfp 1.2s ease-in-out infinite}
</style>"#;

fn n(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}
fn whole(x: f64) -> String {
    let d = (x.round().max(0.0) as u64).to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub async fn page(State(app): State<App>, h: HeaderMap) -> Response {
    let mut pg = Page::new("BTB pairs", "mine", None);
    pg.canonical = Some("/btb-pairs");
    pg.desc = Some("Every BTB pool pair on Ethereum: liquidity, fees earned, LP ownership and the tax that funds the Friday BTB payout.");
    pg.tools.push("btb_pairs");
    pg.extra_js = Some(super::swap_page::FILL_JS);
    // Who does not run scripts gets the list in the page.
    let ready = if super::ai_md::is_person(&h) { None } else { api_uncounted(&app, "btb_pairs", Map::new()).await.ok() };
    let list = ready.map(|r| render(&r)).unwrap_or_else(|| super::swap_page::pending("/btb-pairs/data"));
    let body = format!(
        r#"{STYLE}<h1>BTB pairs</h1><p class="sub">Every BTB pool pair on Ethereum. The 1% tax on each trade becomes BTB for the weekly payout.</p>{}"#,
        list
    );
    ok(pg.render(&body), "no-store")
}

pub async fn data(State(app): State<App>) -> Response {
    match api(&app, "btb_pairs", Map::new()).await {
        Ok(r) => super::swap_page::fragment(render(&r)),
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

fn render(r: &Value) -> String {
    let t = &r["totals"];
    let x = &r["tax"];
    let tile = |k: &str, v: String, s: String| format!(r#"<div class="ptile"><div class="k">{}</div><div class="v">{}</div><div class="s">{}</div></div>"#, esc(k), esc(&v), esc(&s));
    let usd = |v: &Value| v.as_f64().map(|u| format!("${}", whole(u))).unwrap_or_default();
    let mut h = String::from(r#"<div class="ptiles">"#);
    h.push_str(&tile("Pairs", whole(n(&r["pairs"])), String::new()));
    h.push_str(&tile("Liquidity", format!("{} BTB", whole(n(&t["valueBtb"]))), usd(&t["valueUsd"])));
    h.push_str(&tile("Fees, last day", t["fees24hBtb"].as_f64().map(|f| format!("{} BTB", whole(f))).unwrap_or_else(|| "n/a".into()), format!("{} BTB all time", whole(n(&t["feesBtb"])))));
    // Not read yet is not zero.
    if x.is_object() {
        h.push_str(&tile("Tax, last week", format!("{} BTB", whole(n(&x["lastWeekBtb"]))), format!("{} BTB all time", whole(n(&x["allTimeBtb"])))));
    }
    h.push_str(r#"</div><div class="pwrap"><table class="ptable"><thead><tr><th>Pair</th><th>Liquidity</th><th class="opt">Fees, day</th><th>Fees, all</th><th class="opt">LP: Safe</th><th class="opt">Burned</th></tr></thead><tbody>"#);
    for p in r["list"].as_array().cloned().unwrap_or_default() {
        h.push_str(&format!(
            r#"<tr><td><a href="https://etherscan.io/address/{}" target="_blank" rel="noopener">BTB / {}</a><div class="s" style="color:var(--mute);font-size:var(--t-foot)">{}</div></td><td class="m">{} BTB<div style="color:var(--mute);font-size:var(--t-foot)">{}</div></td><td class="m opt">{}</td><td class="m">{}</td><td class="m opt">{}%</td><td class="m opt">{}%</td></tr>"#,
            esc(p["pair"].as_str().unwrap_or("")), esc(p["symbol"].as_str().unwrap_or("")), esc(p["dex"].as_str().unwrap_or("")),
            whole(n(&p["valueBtb"])), usd(&p["valueUsd"]),
            p["fees24hBtb"].as_f64().map(|f| format!("{f:.0}")).unwrap_or_else(|| "n/a".into()), whole(n(&p["feesBtb"])),
            n(&p["lpSafe"]), n(&p["lpBurned"])
        ));
    }
    h.push_str("</tbody></table></div>");
    h + &ui::answers("About BTB pairs", &answers::btb_pairs(r))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders() {
        let r = json!({ "pairs": 2, "totals": { "valueBtb": 2_000_000.0, "valueUsd": 41.0, "feesBtb": 5000.0, "fees24hBtb": 12.0 }, "tax": { "lastWeekBtb": 300.0, "allTimeBtb": 9000.0 },
            "list": [{ "pair": "0xabc", "symbol": "UNI", "dex": "Uniswap V2", "valueBtb": 1_000_000.0, "valueUsd": 20.5, "feesBtb": 2500.0, "fees24hBtb": 6.0, "lpSafe": 0.0, "lpBurned": 100.0 }] });
        let h = render(&r);
        for want in ["BTB / UNI", "2,000,000 BTB", "$41", "12 BTB", "300 BTB", "100%"] {
            assert!(h.contains(want), "missing {want}");
        }
    }
}

/// `/checkins`: the admin view of daily check-ins and wallets that look like one person. Only for a signed-in wallet
/// (sign in at /account) listed in ADMIN_WALLETS.
pub async fn checkins(h: HeaderMap) -> Response {
    let mut pg = Page::new("Check-ins", "mine", None);
    pg.canonical = Some("/checkins");
    pg.noindex = true;
    let Some(w) = crate::accounts::session_wallet(&h).filter(|w| crate::rewards::is_admin(w)) else {
        return ok(pg.render(r#"<h1>Check-ins</h1><p class="sub">Admins only. <a href="/account">Sign in</a> with an admin wallet.</p>"#), "no-store");
    };
    let r = crate::rewards::admin_stats().await;
    let mut b = format!(r#"{STYLE}<h1>Check-ins</h1><p class="sub">Signed in as {}. Hashes only: no IP is stored.</p><div class="pwrap"><table class="ptable"><thead><tr><th>Day</th><th>Wallets</th><th>Browsers</th><th>IPs</th><th>New wallets</th></tr></thead><tbody>"#, esc(&w));
    for d in r["days"].as_array().cloned().unwrap_or_default() {
        b.push_str(&format!(r#"<tr><td>{}</td><td class="m">{}</td><td class="m">{}</td><td class="m">{}</td><td class="m">{}</td></tr>"#, esc(d["day"].as_str().unwrap_or("")), n(&d["wallets"]), n(&d["browsers"]), n(&d["ips"]), n(&d["newWallets"])));
    }
    b.push_str("</tbody></table></div>");
    for (title, key) in [("Wallets that look like one person (this week)", "clusters"), ("Sharing an IP only (shown, never acted on)", "sharedIpOnly")] {
        let groups = r[key].as_array().cloned().unwrap_or_default();
        b.push_str(&format!(r#"<h2 style="margin-top:24px">{} ({})</h2>"#, esc(title), groups.len()));
        for g in groups {
            let why = g["why"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_else(|| format!("IP {}", g["ip"].as_str().unwrap_or("")));
            b.push_str(&format!(r#"<div class="ptile" style="margin:8px 0"><div class="k">{}</div>"#, esc(&why)));
            for x in g["wallets"].as_array().cloned().unwrap_or_default() {
                b.push_str(&format!(r#"<div class="s" style="font-family:ui-monospace,monospace">{} . {} XP</div>"#, esc(x["wallet"].as_str().unwrap_or("")), whole(n(&x["xp"]))));
            }
            b.push_str("</div>");
        }
    }
    ok(pg.render(&b), "no-store")
}

/// `/btb-pairs/seed`: the treasury's form for opening a new BTB pair (the `build_btb_pair_seed` tool). The connected
/// wallet pays unless another payer (the Safe) is typed in.
pub async fn seed(h: HeaderMap) -> Response {
    let mut pg = Page::new("Seed a BTB pair", "mine", None);
    pg.canonical = Some("/btb-pairs/seed");
    pg.noindex = true;
    pg.tools.push("build_btb_pair_seed");
    let w = cookie_wallet(&h).unwrap_or_default();
    let body = format!(
        r#"{STYLE}<h1>Seed a BTB pair</h1><p class="sub">Opens a new BTB pair on Uniswap V2 with the same dollar amount on each side; the LP goes to the BTB Safe. Tokens whose prices disagree, or whose market is too thin, are refused.</p>
<div class="ptile" style="max-width:560px"><label class="k">Token address (Ethereum)</label><input id="s-token" class="input" style="width:100%;margin:6px 0 12px" placeholder="0x...">
<label class="k">USD per side</label><input id="s-usd" class="input" style="width:100%;margin:6px 0 12px" value="100">
<label class="k">Paid by (wallet or Safe)</label><input id="s-wallet" class="input" style="width:100%;margin:6px 0 12px" value="{}" placeholder="0x...">
<button class="btn" id="s-go" style="width:100%;height:44px">Build</button><div id="s-out" class="s" style="margin-top:12px"></div></div>
<script>(function(){{var $=function(i){{return document.getElementById(i)}};$('s-go').onclick=async function(){{var o=$('s-out');o.textContent='Pricing and building...';
try{{var r=await fetch('/api/v1/tools/build_btb_pair_seed',{{method:'POST',headers:{{'content-type':'application/json'}},body:JSON.stringify({{wallet:$('s-wallet').value.trim(),token:$('s-token').value.trim(),usd:Number($('s-usd').value)}})}});var j=await r.json();
if(j.error){{o.textContent=j.error.message||j.error;return}}var p=j.prices||{{}};
o.innerHTML='';var t=document.createElement('div');t.textContent=j.symbol+': $'+Number(p.kyberUsd).toPrecision(5)+' (DefiLlama $'+Number(p.llamaUsd).toPrecision(5)+'), our buy moves it '+p.ourBuyImpactPct+'%. '+j.tokenAmount+' '+j.symbol+' and '+Math.round(Number(j.btbIn)).toLocaleString()+' BTB.';o.appendChild(t);
if(j.signLink){{var a=document.createElement('a');a.className='btn';a.style.cssText='display:block;margin-top:10px;text-align:center';a.href=j.webLink||j.signLink;a.textContent='Open the sign page';o.appendChild(a)}}else{{var x=document.createElement('div');x.textContent=j.signLinkWithheld||'No sign link.';o.appendChild(x)}}
}}catch(e){{o.textContent='Could not build. Try again.'}}}}}})();</script>"#,
        esc(&w)
    );
    ok(pg.render(&body), "no-store")
}
