//! The Allocate page (`/allocate`): where staked AERO (sAERO) earns the most when allocated to Aero pools. The ranking,
//! the split and every dollar figure come from the `aero_allocate` tool; this page only draws them. Allocating itself
//! is one sign link from `build_aero_allocate` (Base, the root chain); other chains still go through Aero's site.

use super::*;

const CHAINS: [(&str, &str); 8] = [("", "All"), ("base", "Base"), ("ethereum", "Ethereum"), ("optimism", "Optimism"), ("arbitrum", "Arbitrum"), ("ink", "Ink"), ("robinhood", "Robinhood"), ("arc", "Arc")];

const STYLE: &str = r#"<style>
.alform{display:flex;gap:8px;margin:8px 0}.alform input{flex:1;min-width:0;height:46px;border-radius:12px;border:1px solid var(--line2);background:var(--card2);color:var(--text);padding:0 16px;font-size:16px}.alform .btn{height:46px}
.alchips{display:flex;flex-wrap:wrap;gap:8px;padding:2px 0 8px}.alchips::-webkit-scrollbar{display:none}.alchips a{flex:none;height:34px;padding:0 12px;display:flex;align-items:center;border-radius:99px;border:1px solid var(--line);color:var(--soft);font-weight:600;font-size:13px}.alchips a.on{background:var(--card2);color:var(--text);border-color:var(--gold)}
.alr{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.alr:last-child{border-bottom:0}
.alr .a{font-weight:600;overflow-wrap:anywhere}.alr .v{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:600;color:var(--text)}.alr .b{color:var(--mute);font-size:12.5px}.alr .c{text-align:right;color:var(--mute);font-size:12.5px}.alr .warn{color:var(--gold)}
.alsum{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin:12px 0}.alsum div{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:12px 16px}.alsum .k{color:var(--mute);font-size:12px;text-transform:uppercase}.alsum .v{font-family:"JetBrains Mono",ui-monospace,monospace;font-size:20px;font-weight:600;margin-top:2px}
@media (max-width:640px){.alrows{border-radius:0!important;border-left:0!important;border-right:0!important;margin-left:-6px;margin-right:-6px}}
</style>"#;

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

fn cap(c: &str) -> String {
    let mut ch = c.chars();
    ch.next().map(|f| f.to_uppercase().collect::<String>() + ch.as_str()).unwrap_or_default()
}

fn pc(x: f64) -> String {
    if x >= 100.0 { format!("{:.0}%", x) } else { format!("{x:.1}%") }
}

fn per_day(x: f64) -> String {
    format!("{}/day", if x >= 1.0 { usd(x) } else { format!("${x:.2}") })
}

fn row(r: &Value, split: Option<&Value>) -> String {
    let steady = if r["steady"].as_bool() == Some(true) { "steady" } else { r#"<span class="warn">not steady</span>"# };
    let share = split.map(|x| format!("Put {} sAERO ({}%) · ", amount(&num(&x["allocateSaero"]).to_string()), num(&x["sharePct"]))).unwrap_or_default();
    let steady_rec = format!("{} of {} hours paid", num(&r["steadyRecord"]["held"]), num(&r["steadyRecord"]["of"]));
    format!(
        r#"<div class="alr"><div class="a">{}</div><div class="v">{}</div><div class="b">{share}{} · {} · {} sAERO there now</div><div class="c">{}</div><div class="b">{steady_rec}</div><div class="c">{}</div></div>"#,
        esc(s(r, "pair")), pc(num(&r["aprPct"])), esc(&cap(s(r, "chain"))), esc(s(r, "kind")), amount(&num(&r["saeroAllocatedNow"]).to_string()), per_day(num(&r["yoursUsdPerDay"])), steady
    )
}

/// The page body for an `aero_allocate` answer.
fn render(v: &Value) -> String {
    let plan = &v["plan"];
    let mut h = format!(
        r#"<div class="alsum"><div><div class="k">Best split earns</div><div class="v">{}</div></div><div><div class="k">APR</div><div class="v">{}</div></div></div>"#,
        per_day(num(&plan["usdPerDay"])), pc(num(&plan["aprPct"]))
    );
    let split = plan["split"].as_array().cloned().unwrap_or_default();
    if !split.is_empty() {
        h.push_str(r#"<div class="pfh"><h2>Best split</h2></div><div class="rows alrows">"#);
        for x in &split {
            h.push_str(&row(x, Some(x)));
        }
        h.push_str("</div>");
    }
    let ranked = v["ranked"].as_array().cloned().unwrap_or_default();
    if !ranked.is_empty() {
        h.push_str(r#"<div class="pfh"><h2>All pools</h2></div><div class="rows alrows">"#);
        for x in &ranked {
            h.push_str(&row(x, None));
        }
        h.push_str("</div>");
    }
    if v["yourPositions"].is_array() {
        h.push_str(r#"<div class="pad" style="display:flex;gap:8px;flex-wrap:wrap"><button class="btn go" data-alloc="best">Allocate on Base (best split)</button><button class="btn" data-alloc="idle">Return to idle</button></div><div class="pad muted" id="al-msg" style="font-size:13px"></div>"#);
    }
    h.push_str(r#"<div class="pad"><a class="btn" href="https://app.aero.xyz/markets/allocate" target="_blank" rel="noopener noreferrer">Other chains: allocate on Aero</a></div>"#);
    if let Some(t) = v["dataAsOf"].as_str() {
        h.push_str(&format!(r#"<div class="pad muted" style="font-size:12px">Data as of {}</div>"#, esc(t)));
    }
    h
}

fn chain_of(qm: &HashMap<String, String>) -> &'static str {
    CHAINS.iter().map(|c| c.0).find(|c| *c == q(qm, "chain")).unwrap_or("")
}

fn amount_of(qm: &HashMap<String, String>) -> Option<f64> {
    q(qm, "amount").replace(',', "").parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0)
}

/// The Allocate buttons: build the sign link for the connected wallet and open it.
const ALLOC_JS: &str = r#"<script>document.addEventListener('click',async function(e){var b=e.target.closest('[data-alloc]');if(!b||b.disabled)return;var m=document.getElementById('al-msg');var w=(document.cookie.match(/(?:^|; )btb_wallet=([^;]+)/)||[])[1];if(!w){if(m)m.textContent='Connect your wallet first.';return}
b.disabled=true;var t=b.textContent;b.textContent='Building...';try{var body={wallet:decodeURIComponent(w)};if(b.dataset.alloc==='idle')body.returnToIdle=true;var r=await fetch('/api/v1/tools/build_aero_allocate',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(body)});var j=await r.json();
if(j.signLink){location.href=j.webLink||j.signLink;return}if(m)m.textContent=(j.error&&(j.error.message||j.error))||j.signLinkWithheld||'Could not build.'}catch(_){if(m)m.textContent='Could not build. Try again.'}b.disabled=false;b.textContent=t});</script>"#;

/// `/allocate`: the form answers at once; the ranking fills in.
pub async fn allocate(Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let steady = q(&qm, "steady") == "1";
    let amount_txt = q(&qm, "amount");
    let mut pg = Page::new("Allocate", "allocate", None);
    pg.tools.push("aero_allocate");
    pg.extra_js = Some(super::swap_page::FILL_JS);
    let link = |c: &str, l: &str| format!(r#"<a href="/allocate?chain={c}&amp;amount={}&amp;steady={}"{}>{l}</a>"#, esc(&urlenc(amount_txt)), if steady { "1" } else { "" }, if c == chain { r#" class="on""# } else { "" });
    let chips: String = CHAINS.iter().map(|(c, l)| link(c, l)).collect();
    let steady_link = format!(r#"<a href="/allocate?chain={chain}&amp;amount={}&amp;steady={}"{}>Steady only</a>"#, esc(&urlenc(amount_txt)), if steady { "" } else { "1" }, if steady { r#" class="on""# } else { "" });
    let u = format!("/allocate/data?chain={chain}&amount={}&steady={}", urlenc(amount_txt), if steady { "1" } else { "" });
    let body = format!(
        r#"{STYLE}{ALLOC_JS}<h1 class="sr">Allocate</h1><form class="alform" method="get" action="/allocate"><input name="amount" inputmode="decimal" placeholder="sAERO amount (blank uses your wallet)" value="{}" autocomplete="off"><input type="hidden" name="chain" value="{chain}"><input type="hidden" name="steady" value="{}"><button class="btn go" type="submit">Rank</button></form><div class="alchips">{chips}{steady_link}</div>{}"#,
        esc(amount_txt), if steady { "1" } else { "" }, super::swap_page::pending(&u)
    );
    ok(pg.render(&body), "no-store")
}

/// `/allocate/data`: the ranking as a fragment.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let chain = chain_of(&qm);
    let mut a = args(&[("chain", json!(chain)), ("limit", json!(25))]);
    if q(&qm, "steady") == "1" {
        a.insert("steadyOnly".into(), json!(true));
    }
    match amount_of(&qm) {
        Some(x) => {
            a.insert("amountSaero".into(), json!(x));
        }
        None => match cookie_wallet(&h).filter(|w| is_evm(w)) {
            Some(w) => {
                a.insert("wallet".into(), json!(w));
            }
            None => return super::swap_page::fragment(format!(r#"<div class="pad muted">Type an amount{}</div>"#, "")),
        },
    }
    match api(&app, "aero_allocate", a).await {
        Ok(v) => super::swap_page::fragment(format!("{STYLE}{}", render(&v))),
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_split_and_ranking() {
        let r = json!({ "chain": "arbitrum", "pair": "WETH-USDC", "kind": "CL100", "aprPct": 120.76, "yoursUsdPerDay": 10.76, "saeroAllocatedNow": 763001.0, "steady": false, "steadyRecord": { "held": 53, "of": 169 }, "allocateSaero": 10000.0, "sharePct": 100.0 });
        let v = json!({ "plan": { "usdPerDay": 10.76, "aprPct": 120.76, "split": [r.clone()] }, "ranked": [r], "dataAsOf": "2026-12-06T18:47:20Z" });
        let h = render(&v);
        for want in ["Best split earns", "$10.76/day", "121%", "WETH-USDC", "Arbitrum", "not steady", "53 of 169 hours paid", "Put 10,000 sAERO (100%)", "Other chains: allocate on Aero", "Data as of"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("data-alloc"));
        let mut mine = v.clone();
        mine["yourPositions"] = json!([{ "position": 40, "saero": 2000.0 }]);
        assert!(render(&mine).contains("Allocate on Base (best split)"));
        assert_eq!(amount_of(&[("amount".to_string(), "1,500.5".to_string())].into_iter().collect()), Some(1500.5));
        assert_eq!(amount_of(&HashMap::new()), None);
        assert_eq!(chain_of(&[("chain".to_string(), "evil".to_string())].into_iter().collect()), "");
    }
}
