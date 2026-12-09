//! The Earn page (`/earn`): every place a token earns (lending on every chain, Morpho and Yearn vaults, savings, Pendle fixed
//! rates, Kamino on Solana) ranked by yield, and liquid staking tokens. Liquidity pools live on the Pools page, not here. A lending or vault row has a Deposit button that builds the steps and sends them to your own wallet.
//!
//! Numbers come from `compare_yield` and `staking_rates`; deposits are built by `build_lend` and `build_vault_deposit`.
//! The ranking, the filters and the choice of which rows can be deposited in one tap are all done here, not in the script.

use super::*;

const TOKENS: [&str; 8] = ["USDC", "USDT", "USDe", "DAI", "ETH", "WBTC", "SOL", "Staking"];
const CHAINS: [(&str, &str); 9] = [("", "All chains"), ("ethereum", "Ethereum"), ("base", "Base"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism"), ("bnb", "BNB"), ("polygon", "Polygon"), ("avalanche", "Avalanche"), ("solana", "Solana")];

const STYLE: &str = r#"<style>
.echips{display:flex;flex-wrap:wrap;gap:8px;padding:2px 0 8px}.echips::-webkit-scrollbar{display:none}.echips a{flex:none;height:34px;padding:0 12px;display:flex;align-items:center;border-radius:99px;border:1px solid var(--line);color:var(--soft);font-weight:600;font-size:13px}.echips a.on{background:var(--card2);color:var(--text);border-color:var(--gold)}
.erow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.erow:last-child{border-bottom:0}
.erow .a{font-weight:600;overflow-wrap:anywhere}.erow .v{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:600;color:var(--text)}.erow .b{color:var(--mute);font-size:12.5px;overflow-wrap:anywhere}.erow .c{text-align:right;color:var(--mute);font-size:12.5px}
.erow .act{grid-column:1/-1;display:flex;gap:8px;margin-top:8px}.erow .act .btn{height:40px;flex:1}.erow .dep{grid-column:1/-1;display:none;gap:8px;margin-top:8px}.erow.open .dep{display:flex}.erow.open .act{display:none}.erow .dep input{flex:1;min-width:0;height:44px;border-radius:10px;border:1px solid var(--line2);background:var(--card2);color:var(--text);padding:0 12px;font-size:16px}.erow .dep .btn{height:44px}
.esec{display:flex;align-items:baseline;gap:12px;flex-wrap:wrap;margin:20px 4px 8px}.esec b{font-size:17px}.esec .muted{font-size:13px}.erow .warn{color:var(--gold)}.emsg{margin:12px 2px;min-height:18px}
@media (max-width:640px){.erows{border-radius:0!important;border-left:0!important;border-right:0!important;margin-left:-6px;margin-right:-6px}}
</style>"#;

/// At most `n` rows per protocol (and chain), best first, so one protocol with many markets does not hide the others.
fn per_protocol(rows: Vec<Value>, n: usize) -> Vec<Value> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    rows.into_iter().filter(|m| { let c = seen.entry(format!("{}|{}", s(m, "protocol"), s(m, "chain"))).or_insert(0); *c += 1; *c <= n }).collect()
}

fn cap_first(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// 4.9 -> "4.90%".
fn pc(x: f64) -> String {
    format!("{x:.2}%")
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

/// "BNB Chain" -> "bnb", "Ethereum" -> "ethereum".
fn slug(chain_name: &str) -> String {
    chain_name.split_whitespace().next().unwrap_or("").to_lowercase()
}

/// How one market can be deposited here, if it can: (kind, chain id or name, protocol, vault address).
fn deposit_of(m: &Value) -> Option<(&'static str, String, &'static str, String)> {
    let chain = m["chainId"].as_i64().map(|c| c.to_string()).unwrap_or_default();
    if chain.is_empty() {
        return None;
    }
    match (s(m, "kind"), s(m, "protocol"), s(m, "source")) {
        ("lend", "Aave V3", "aave") => Some(("lend", chain, "aave-v3", String::new())),
        ("lend", "Aave V4", _) if matches!(chain.as_str(), "1" | "43114") => Some(("lend", chain, "aave-v4", String::new())),
        ("vault", _, _) | ("savings", _, _) => m["address"].as_str().filter(|a| a.len() == 42).map(|a| ("vault", chain, "", a.to_string())),
        _ => None,
    }
}

/// Every market except liquidity pools (those are on the Pools page), best yield first as the tool ranks them.
fn ordered(markets: &Value) -> Vec<Value> {
    markets.as_array().cloned().unwrap_or_default().into_iter().filter(|m| s(m, "kind") != "lp").collect()
}

/// Where a market that cannot be deposited here is used: its own app.
fn app_url(m: &Value) -> Option<String> {
    if let Some(u) = m["url"].as_str().filter(|u| u.starts_with("https://")) {
        return Some(u.to_string());
    }
    match s(m, "protocol") {
        "Kamino" => Some("https://kamino.com/earn/lend".into()),
        "Jupiter Lend" => Some("https://jup.ag/lend".into()),
        _ => None,
    }
}

fn row(m: &Value, wallet: bool) -> String {
    let kind = s(m, "kind");
    let apy = num(&m["totalApyPct"]);
    let name = if s(m, "name").is_empty() { s(m, "protocol") } else { s(m, "name") };
    let reward = if num(&m["rewardApyPct"]) > 0.0 { format!(" · {} base + {} rewards", pc(num(&m["baseApyPct"])), pc(num(&m["rewardApyPct"]))) } else { String::new() };
    let steady = if m["steady"].as_bool() == Some(false) { r#" · <span class="warn">rate moved lately</span>"# } else { "" };
    let tvl = m["tvlUsd"].as_f64().map(|t| format!(" · TVL {}", usd(t))).unwrap_or_default();
    let kind_label = match kind { "lend" => "Lending", "vault" => "Vault", "savings" => "Savings", "fixed" => "Fixed rate", other => other };
    let mut h = format!(
        r#"<div class="erow"><div class="a">{}</div><div class="v">{}</div><div class="b">{} · {} · {}{}{}{}</div><div class="c"></div>"#,
        esc(name), pc(apy), esc(s(m, "protocol")), esc(kind_label), esc(&cap_first(s(m, "chain"))), esc(&tvl), esc(&reward), steady
    );
    if let Some((k, chain, protocol, vault)) = deposit_of(m) {
        let token = s(m, "token");
        let q = format!("kind={k}&chain={}&token={}&protocol={protocol}&vault={}", urlenc(&chain), urlenc(token), urlenc(&vault));
        if wallet {
            h.push_str(&format!(r#"<div class="act"><button type="button" class="btn go" data-open="1">Deposit {}</button></div><div class="dep"><input inputmode="decimal" placeholder="Amount" autocomplete="off"><button type="button" class="btn" data-max="1">Max</button><button type="button" class="btn go" data-q="{}">Deposit</button></div>"#, esc(token), esc(&q)));
        } else {
            h.push_str(&format!(r#"<div class="act">{}</div>"#, super::swap_page::connect_button("Connect wallet to deposit")));
        }
    } else if let Some(url) = app_url(m) {
        h.push_str(&format!(r#"<div class="act"><a class="btn" href="{}" target="_blank" rel="noopener noreferrer">Open {}</a></div>"#, esc(&url), esc(s(m, "protocol"))));
    }
    h.push_str("</div>");
    h
}

/// The staking tokens from `staking_rates`, each with a swap link on EVM chains.
fn staking_rows(v: &Value) -> String {
    let list = v["staking"].as_array().cloned().unwrap_or_default();
    let rows: String = list.iter().map(|x| {
        let chain = s(x, "chain");
        let evm = !chain.eq_ignore_ascii_case("solana");
        let act = if evm { format!(r#"<div class="act"><a class="btn go" href="/swap?chain={}&amp;from=ETH&amp;to={}">Get {}</a></div>"#, esc(&urlenc(&slug(chain))), esc(&urlenc(s(x, "token"))), esc(s(x, "token"))) } else { String::new() };
        format!(
            r#"<div class="erow"><div class="a">{} <span class="muted">{}</span></div><div class="v">{}</div><div class="b">{} · 30 day {} · TVL {}</div><div class="c"></div>{act}</div>"#,
            esc(s(x, "token")), esc(s(x, "protocol")), pc(num(&x["stakingApyPct"])), esc(chain), pc(num(&x["avg30dApyPct"])), usd(num(&x["tvlUsd"]))
        )
    }).collect();
    rows
}

fn chips(token: &str, chain: &str) -> String {
    let t: String = TOKENS.iter().map(|x| format!(r#"<a href="/earn?token={x}&amp;chain={}"{}>{x}</a>"#, esc(&urlenc(chain)), if x.eq_ignore_ascii_case(token) { r#" class="on""# } else { "" })).collect();
    let c: String = if token.eq_ignore_ascii_case("staking") { String::new() } else { CHAINS.iter().map(|(v, l)| format!(r#"<a href="/earn?token={}&amp;chain={v}"{}>{l}</a>"#, esc(&urlenc(token)), if *v == chain { r#" class="on""# } else { "" })).collect() };
    format!(r#"<div class="echips">{t}</div>{}"#, if c.is_empty() { String::new() } else { format!(r#"<div class="echips">{c}</div>"#) })
}

/// `/earn`: the page answers at once; the list fills in.
pub async fn earn(Query(qm): Q) -> Response {
    let token = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(q(&qm, "token"))).copied().unwrap_or("USDC");
    let chain = CHAINS.iter().map(|c| c.0).find(|c| *c == q(&qm, "chain")).unwrap_or("");
    let mut pg = Page::new("Earn", "earn", None);
    pg.tools.extend(["compare_yield", "staking_rates", "build_lend", "build_vault_deposit"]);
    pg.extra_js = Some(JS);
    let u = format!("/earn/data?token={}&chain={}", urlenc(token), urlenc(chain));
    let body = format!(
        r#"{STYLE}<h1 class="sr">Earn</h1>{}<div id="eq" data-u="{}"><div class="rows erows"><div class="skel" style="height:64px;margin:8px"></div><div class="skel" style="height:64px;margin:8px"></div><div class="skel" style="height:64px;margin:8px"></div></div></div><div id="emsg" class="emsg swmsg"></div>"#,
        chips(token, chain),
        esc(&u)
    );
    ok(pg.render(&body), "no-store")
}

/// `/earn/data`: the ranked rows as a fragment.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let token = TOKENS.iter().find(|t| t.eq_ignore_ascii_case(q(&qm, "token"))).copied().unwrap_or("USDC");
    let chain = CHAINS.iter().map(|c| c.0).find(|c| *c == q(&qm, "chain")).unwrap_or("");
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w)).is_some();
    let html = if token == "Staking" {
        match api(&app, "staking_rates", Map::new()).await {
            Ok(v) => format!(r#"<div class="rows erows">{}</div>"#, staking_rows(&v)),
            Err(e) => note(&e, true),
        }
    } else {
        // One call per kind, so a long list of vaults never crowds out the plain lending rates.
        let ask = |kind: &str, limit: u32| api(&app, "compare_yield", args(&[("token", json!(token)), ("chain", json!(chain)), ("limit", json!(limit)), ("minTvlUsd", json!(100000)), ("kinds", json!([kind]))]));
        let (lend, vault, savings, fixed) = futures::join!(ask("lend", 50), ask("vault", 50), ask("savings", 10), ask("fixed", 10));
        let sections: [(&str, &str, usize, Result<Value, String>); 4] = [("Lending", "Money markets: Aave, Compound, Spark, Fluid, Euler, Moonwell, Venus, Kamino and more", 3, lend), ("Vaults", "Morpho and Yearn vaults", 6, vault), ("Fixed rate", "Pendle: the rate is locked if held to maturity", 6, fixed), ("Savings", "Savings rates", 6, savings)];
        let mut out = String::new();
        let mut failed: Option<String> = None;
        for (title, sub, per, r) in sections {
            match r {
                Ok(v) => {
                    let rows: String = per_protocol(ordered(&v["markets"]), per).iter().map(|m| row(m, wallet)).collect();
                    if !rows.is_empty() {
                        out.push_str(&format!(r#"<div class="esec"><b>{title}</b><span class="muted">{sub}</span></div><div class="rows erows">{rows}</div>"#));
                    }
                }
                Err(e) => failed = Some(e),
            }
        }
        if out.is_empty() { failed.map(|e| note(&e, true)).unwrap_or_else(|| r#"<div class="pad muted">Nothing found</div>"#.to_string()) } else { out }
    };
    super::swap_page::fragment(html)
}

/// `/earn/build`: the deposit's steps for the connected wallet, for the page to send to the wallet itself.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let reply = |status: StatusCode, v: Value| (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    let amount = q(&qm, "amount");
    if !super::swap_page::valid_amount(amount) && amount != "max" {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let chain = q(&qm, "chain");
    let r = match q(&qm, "kind") {
        "lend" => api_uncounted(&app, "build_lend", args(&[("chain", json!(chain)), ("token", json!(q(&qm, "token"))), ("protocol", json!(q(&qm, "protocol"))), ("wallet", json!(wallet)), ("amount", json!(amount))])).await,
        "vault" => api_uncounted(&app, "build_vault_deposit", args(&[("chain", json!(chain)), ("vault", json!(q(&qm, "vault"))), ("wallet", json!(wallet)), ("amount", json!(amount))])).await,
        _ => Err("Unknown deposit.".to_string()),
    };
    match r {
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

const JS: &str = r##"(function(){var r=document.getElementById('eq');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},busy=false;
function say(t,c){var m=$('emsg');m.textContent=t||'';m.className='emsg swmsg'+(c?' '+c:'')}
fetch(r.dataset.u,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.text()}).then(function(h){r.innerHTML=h}).catch(function(){r.innerHTML=''});
r.addEventListener('click',async function(e){
 var o=e.target.closest('[data-open]');if(o){o.closest('.erow').classList.add('open');var i=o.closest('.erow').querySelector('input');if(i&&!/Mobi|Android|iPhone/.test(navigator.userAgent))i.focus();return}
 var m=e.target.closest('[data-max]');if(m){m.closest('.erow').querySelector('input').value='max';return}
 var b=e.target.closest('button[data-q]');if(!b||busy)return;var inp=b.closest('.erow').querySelector('input'),v=(inp.value||'').trim();
 if(!/^(\d+(\.\d+)?|max)$/.test(v)){say('Enter an amount.','err');return}
 busy=true;var orig=b.textContent,done=false;say('');var go=function(t){b.textContent=t};
 try{go('Preparing...');var x=await fetch('/earn/build?'+b.dataset.q+'&amount='+encodeURIComponent(v),{credentials:'same-origin',cache:'no-store'});var P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){location.href=P.fallback;return}
  await window.btbRun(P,{go:go,say:say});done=true;say('Done. It will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;b.textContent=done?'Done':orig}})})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_deposit_kinds() {
        let aave = json!({ "kind": "lend", "protocol": "Aave V3", "source": "aave", "name": "Aave V3 USDC", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 3.08, "baseApyPct": 3.08, "rewardApyPct": 0, "tvlUsd": 165124708, "steady": true });
        let h = row(&aave, true);
        for want in ["Aave V3 USDC", "3.08%", "TVL $165.12M", "Deposit USDC", "kind=lend", "protocol=aave-v3"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(row(&aave, false).contains("Connect wallet to deposit") && !row(&aave, false).contains("data-q"));
        let fluid = json!({ "kind": "lend", "protocol": "Fluid", "source": "llama", "name": "Fluid USDC", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9, "baseApyPct": 4.9, "rewardApyPct": 2.0, "steady": false });
        let h = row(&fluid, true);
        assert!(!h.contains("Deposit USDC") && h.contains("rate moved lately") && h.contains("rewards"));
        let vault = json!({ "kind": "vault", "protocol": "Morpho", "chain": "Base", "chainId": 8453, "token": "USDC", "address": "0xa238dd80c259a72e81d7e4664a9801593f98d1c5", "totalApyPct": 5.0, "baseApyPct": 5.0 });
        assert!(row(&vault, true).contains("kind=vault") && row(&vault, true).contains("vault=0xa238"));
        let v4 = json!({ "kind": "lend", "protocol": "Aave V4", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9 });
        assert!(deposit_of(&v4).is_none());
    }

    #[test]
    fn one_protocol_cannot_fill_the_list() {
        let m = |p: &str, c: &str, n: u32| json!({ "protocol": p, "chain": c, "name": n.to_string() });
        let out = per_protocol(vec![m("Kamino", "Solana", 1), m("Kamino", "Solana", 2), m("Kamino", "Solana", 3), m("Aave V3", "Base", 4), m("Kamino", "Solana", 5)], 2);
        assert_eq!(out.iter().map(|x| s(x, "name")).collect::<Vec<_>>(), vec!["1", "2", "4"]);
        assert_eq!(per_protocol(vec![m("Aave V3", "Base", 1), m("Aave V3", "Ethereum", 2)], 1).len(), 2);
    }

    #[test]
    fn pools_are_left_out_and_other_apps_get_a_link() {
        let o = ordered(&json!([{ "kind": "lp", "name": "A" }, { "kind": "lend", "name": "B" }, { "kind": "fixed", "name": "C" }]));
        assert_eq!((o.len(), s(&o[0], "name"), s(&o[1], "name")), (2, "B", "C"));
        let kamino = json!({ "kind": "lend", "protocol": "Kamino", "name": "Main", "chain": "Solana", "token": "USDC", "totalApyPct": 3.0, "tvlUsd": 4e7 });
        assert!(row(&kamino, true).contains("https://kamino.com/earn/lend") && row(&kamino, true).contains("Open Kamino"));
        let pendle = json!({ "kind": "fixed", "protocol": "Pendle", "name": "sUSDe fixed until 2027-03-26", "chain": "Ethereum", "token": "USDE", "totalApyPct": 9.1, "url": "https://app.pendle.finance/trade/markets/0xabc/swap?chain=ethereum" });
        let h = row(&pendle, true);
        assert!(h.contains("Fixed rate") && h.contains("9.10%") && h.contains("Open Pendle") && !h.contains("Deposit"));
        let yearn = json!({ "kind": "vault", "protocol": "Yearn", "name": "Yearn USDC vault", "chain": "Ethereum", "token": "USDC", "totalApyPct": 4.27, "url": "https://yearn.fi/vaults" });
        assert!(row(&yearn, true).contains("Open Yearn"));
    }

    #[test]
    fn staking_and_chips() {
        let h = staking_rows(&json!({ "staking": [{ "protocol": "Lido", "token": "stETH", "chain": "Ethereum", "stakingApyPct": 4.02, "avg30dApyPct": 3.9, "tvlUsd": 1e10 }, { "protocol": "Jupiter", "token": "JupSOL", "chain": "Solana", "stakingApyPct": 5.19, "avg30dApyPct": 5.12, "tvlUsd": 2.8e8 }] }));
        assert!(h.contains("/swap?chain=ethereum&amp;from=ETH&amp;to=stETH") && h.contains("4.02%") && h.matches("Get ").count() == 1);
        let c = chips("USDC", "base");
        assert!(c.contains(r#"token=USDC&amp;chain=base" class="on""#) || c.contains("class=\"on\">USDC"));
        assert!(!chips("Staking", "").contains(">Base<"));
        assert_eq!(slug("BNB Chain"), "bnb");
    }
}
