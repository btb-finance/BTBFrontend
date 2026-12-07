//! The Earn page (`/earn`): every place a token earns (lending, vaults, savings, stable pools) ranked by yield, and liquid
//! staking tokens. A lending or vault row has a Deposit button that builds the steps and sends them to your own wallet.
//!
//! Numbers come from `compare_yield` and `staking_rates`; deposits are built by `build_lend` and `build_vault_deposit`.
//! The ranking, the filters and the choice of which rows can be deposited in one tap are all done here, not in the script.

use super::*;

const TOKENS: [&str; 6] = ["USDC", "USDT", "ETH", "WBTC", "DAI", "Staking"];
const CHAINS: [(&str, &str); 7] = [("", "All"), ("ethereum", "Ethereum"), ("base", "Base"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism"), ("bnb", "BNB"), ("polygon", "Polygon")];

const STYLE: &str = r#"<style>
.echips{display:flex;gap:6px;overflow-x:auto;padding:2px 0 8px;scrollbar-width:none}.echips::-webkit-scrollbar{display:none}.echips a{flex:none;height:34px;padding:0 13px;display:flex;align-items:center;border-radius:99px;border:1px solid var(--line);color:var(--soft);font-weight:600;font-size:13px}.echips a.on{background:var(--card2);color:var(--text);border-color:var(--gold)}
.erow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 14px;padding:12px 14px;border-bottom:1px solid var(--line);align-items:baseline}.erow:last-child{border-bottom:0}
.erow .a{font-weight:600;overflow-wrap:anywhere}.erow .v{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:600;color:var(--green)}.erow .b{color:var(--mute);font-size:12.5px;overflow-wrap:anywhere}.erow .c{text-align:right;color:var(--mute);font-size:12.5px}
.erow .act{grid-column:1/-1;display:flex;gap:8px;margin-top:8px}.erow .act .btn{height:40px;flex:1}.erow .dep{grid-column:1/-1;display:none;gap:8px;margin-top:8px}.erow.open .dep{display:flex}.erow.open .act{display:none}.erow .dep input{flex:1;min-width:0;height:44px;border-radius:10px;border:1px solid var(--line2);background:var(--card2);color:var(--text);padding:0 12px;font-size:16px}.erow .dep .btn{height:44px}
.erow .warn{color:var(--gold)}.emsg{margin:10px 2px;min-height:18px}
@media (max-width:640px){.erows{border-radius:0!important;border-left:0!important;border-right:0!important;margin-left:-6px;margin-right:-6px}}
</style>"#;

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

/// Lending, vaults and savings first (best yield first, as the tool ranks them), then at most 5 pools.
fn ordered(markets: &Value) -> Vec<Value> {
    let all = markets.as_array().cloned().unwrap_or_default();
    let (pools, rest): (Vec<Value>, Vec<Value>) = all.into_iter().partition(|m| s(m, "kind") == "lp");
    rest.into_iter().chain(pools.into_iter().take(5)).collect()
}

fn row(m: &Value, wallet: bool) -> String {
    let kind = s(m, "kind");
    let apy = if kind == "lp" { num(&m["baseApyPct"]) } else { num(&m["totalApyPct"]) };
    let name = if s(m, "name").is_empty() { s(m, "protocol") } else { s(m, "name") };
    let reward = if num(&m["rewardApyPct"]) > 0.0 { format!(" · {} base + {} rewards", pc(num(&m["baseApyPct"])), pc(num(&m["rewardApyPct"]))) } else { String::new() };
    let steady = if m["steady"].as_bool() == Some(false) { r#" · <span class="warn">rate moved lately</span>"# } else { "" };
    let tvl = m["tvlUsd"].as_f64().map(|t| format!(" · TVL {}", usd(t))).unwrap_or_default();
    let kind_label = match kind { "lend" => "Lending", "vault" => "Vault", "savings" => "Savings", "lp" => "Pool", other => other };
    let mut h = format!(
        r#"<div class="erow"><div class="a">{}</div><div class="v">{}</div><div class="b">{} · {} · {}{}{}{}</div><div class="c"></div>"#,
        esc(name), pc(apy), esc(s(m, "protocol")), esc(kind_label), esc(s(m, "chain")), esc(&tvl), esc(&reward), steady
    );
    if let Some((k, chain, protocol, vault)) = deposit_of(m) {
        let token = s(m, "token");
        let q = format!("kind={k}&chain={}&token={}&protocol={protocol}&vault={}", urlenc(&chain), urlenc(token), urlenc(&vault));
        if wallet {
            h.push_str(&format!(r#"<div class="act"><button type="button" class="btn go" data-open="1">Deposit {}</button></div><div class="dep"><input inputmode="decimal" placeholder="Amount" autocomplete="off"><button type="button" class="btn" data-max="1">Max</button><button type="button" class="btn go" data-q="{}">Deposit</button></div>"#, esc(token), esc(&q)));
        } else {
            h.push_str(&format!(r#"<div class="act">{}</div>"#, super::swap_page::connect_button("Connect wallet to deposit")));
        }
    } else if kind == "lp" {
        h.push_str(&format!(r#"<div class="act"><a class="btn" href="{}">Open pool</a></div>"#, esc(&pool_href(s(m, "pool")))));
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
        r#"{STYLE}<h1 class="sr">Earn</h1>{}<div id="eq" data-u="{}"><div class="rows erows"><div class="skel" style="height:64px;margin:6px"></div><div class="skel" style="height:64px;margin:6px"></div><div class="skel" style="height:64px;margin:6px"></div></div></div><div id="emsg" class="emsg swmsg"></div>"#,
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
        let a = args(&[("token", json!(token)), ("chain", json!(chain)), ("limit", json!(40)), ("minTvlUsd", json!(100000)), ("kinds", json!(["lend", "vault", "savings", "lp"]))]);
        match api(&app, "compare_yield", a).await {
            Ok(v) => {
                let rows: String = ordered(&v["markets"]).iter().map(|m| row(m, wallet)).collect();
                if rows.is_empty() { r#"<div class="pad muted">Nothing found</div>"#.to_string() } else { format!(r#"<div class="rows erows">{rows}</div>"#) }
            }
            Err(e) => note(&e, true),
        }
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
        let pool = json!({ "kind": "lp", "protocol": "Uniswap V3", "name": "USDe-USDC", "chain": "Base", "pool": "base:0xedaf", "baseApyPct": 0.61 });
        assert!(row(&pool, true).contains("/pools/base/0xedaf"));
        let v4 = json!({ "kind": "lend", "protocol": "Aave V4", "chain": "Base", "chainId": 8453, "token": "USDC", "totalApyPct": 4.9 });
        assert!(deposit_of(&v4).is_none());
    }

    #[test]
    fn lending_before_pools() {
        let o = ordered(&json!([{ "kind": "lp", "name": "A" }, { "kind": "lend", "name": "B" }, { "kind": "lp", "name": "C" }]));
        assert_eq!((s(&o[0], "name"), s(&o[1], "name"), o.len()), ("B", "A", 3));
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
