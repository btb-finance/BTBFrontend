//! `/followed`: the pools a person follows, and the Follow button of a pool page. Without an account the list lives in the
//! browser (`btb-follow`) and is only shown to us to fill in the figures; signed in it is the account's list. The figures
//! come from `pools_by_key` and `followed_pools`, all pools in one call.

use super::*;
use crate::follow;
use axum::body::Bytes;

const UNKNOWN: &str = r#"<span class="muted">Not known</span>"#;

/// The browser's list and the calls that change it, for this page and the button.
const LIST_JS: &str = r#"const F=(()=>{const K='btb-follow',MAX=__LIMIT__;
const get=()=>{try{const l=JSON.parse(localStorage.getItem(K)||'[]');return Array.isArray(l)?l.filter(x=>x&&typeof x.pool==='string'):[]}catch(_){return[]}};
const set=l=>{try{localStorage.setItem(K,JSON.stringify(l))}catch(_){throw new Error('This browser does not keep data. Sign in to follow pools.')}};
const call=async(m,pools)=>{const r=await fetch('/api/v1/followed-pools',{method:m,credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify({pools})}),j=await r.json().catch(()=>({}));if(!r.ok){const e=new Error((j.error&&j.error.message)||'That did not work. Try again.');e.status=r.status;throw e}return j};
const put=x=>{const l=get().filter(y=>y.pool!==x.pool);if(l.length>=MAX)throw new Error('You can follow up to '+MAX+' pools. Unfollow one first.');set([x,...l])};
const drop=p=>{const l=get(),x=l.find(y=>y.pool===p);if(x)set(l.filter(y=>y.pool!==p));return x};
return{get,put,drop,
/* Signed in with pools still in the browser: they move to the account. What it has no room for stays here. */
join:async()=>{const sent=get().slice(0,MAX);if(!sent.length)return false;const r=await call('POST',sent),keep=new Set(r.notSaved||[]),done=new Set(sent.map(x=>x.pool).filter(p=>!keep.has(p)));set(get().filter(x=>!done.has(x.pool)));return done.size>0},
/* Follow x ({pool, followedAt, then}), in the account when `acct`. A session that ended falls back to the browser. */
add:async(x,acct)=>{if(acct)try{const r=await call('POST',[x]);if(r.notSaved)throw new Error(r.note);return}catch(e){if(e.status!==401)throw e}put(x)},
/* Unfollow; answers with the record, for undo. */
rm:async(p,acct)=>{let r;if(acct)try{r=((await call('DELETE',[p])).unfollowed||[])[0]}catch(e){if(e.status!==401)throw e}return drop(p)||r}}})();"#;

fn list_js() -> String {
    LIST_JS.replace("__LIMIT__", &follow::LIMIT.to_string())
}

/// The Follow button: what the browser knows shows at once, the account's answer a moment later.
pub(super) static BUTTON_JS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("(()=>{{const b=document.getElementById('fol');if(!b)return;{}{}}})();", list_js(), r#"
const pool=b.dataset.pool;let was=F.get().find(x=>x.pool===pool),on=!!was,busy=false;
const paint=()=>{b.textContent=on?'Following':'Follow';b.classList.toggle('on',on);b.setAttribute('aria-label',on?'Following. Press to unfollow':'Follow this pool')};paint();
const say=(t,k,a)=>window.toast&&window.toast(t,k,a);
const acct=fetch('/followed/state?pool='+encodeURIComponent(pool),{credentials:'same-origin'}).then(r=>r.ok?r.json():{}).then(async s=>{if(!s.account)return false;try{await F.join()}catch(_){}if(!busy){on=on||!!s.followed;paint()}return true}).catch(()=>false);
const go=async want=>{if(busy)return;busy=true;on=want;paint();try{const a=await acct;if(want)await F.add(was||{pool,followedAt:new Date().toISOString(),then:JSON.parse(b.dataset.now)},a);else was=(await F.rm(pool,a))||was;
if(want)say('Following','ok',['See all',()=>{location.href='/followed'}]);else say('Unfollowed','ok',['Undo',()=>go(true)])}catch(e){on=!want;paint();say(e.message==='Failed to fetch'?'No connection. Try again.':e.message,'err')}busy=false};
b.addEventListener('click',()=>go(!on))"#));

const PAGE_JS: &str = r#"
const box=document.getElementById('fw');let acct=false,n=0;const say=(t,k)=>window.toast&&window.toast(t,k);
const load=async()=>{const me=++n;try{const r=await fetch('/followed/rows',{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify({pools:F.get()})});if(!r.ok)throw 0;const t=await r.text();if(me!==n)return;box.innerHTML=t;box.removeAttribute('aria-busy');const d=box.firstElementChild;acct=!!d&&d.dataset.account==='1';
if(acct&&F.get().length)try{if(await F.join())load()}catch(_){}}catch(_){if(me===n){box.removeAttribute('aria-busy');box.innerHTML='<div class="fw-no"><p>Your pools did not load.</p><button type="button" class="btn" data-again>Try again</button></div>'}}};
box.addEventListener('click',async e=>{if(e.target.closest('[data-again]')){load();return}const b=e.target.closest('[data-un],[data-back]');if(!b||b.disabled)return;const li=b.closest('li'),x=JSON.parse(li.dataset.rec),un=b.hasAttribute('data-un');b.disabled=true;
try{if(un)await F.rm(x.pool,acct);else await F.add(x,acct);li.classList.toggle('off',un);const t=li.querySelector(un?'[data-back]':'[data-un]');b.disabled=false;t.focus({preventScroll:true})}catch(y){b.disabled=false;say(y.message==='Failed to fetch'?'No connection. Try again.':y.message,'err')}});
load()"#;

/// The button for a pool as `pools_by_key` gave it. It carries today's figures, so a browser can keep them.
pub(super) fn button(v: &Value) -> String {
    let p = &v["pools"][0];
    if p["listed"] != true { return String::new(); }
    format!(r#"<button type="button" class="btn" id="fol" data-pool="{}" data-now="{}">Follow</button>"#, esc(s(p, "key")), esc(&p["now"].to_string()))
}

pub async fn page() -> Response {
    static JS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("(()=>{{{}{PAGE_JS}}})();", list_js()));
    let mut pg = Page::new("Followed pools", "followed", None);
    pg.canonical = Some("/followed");
    pg.noindex = true;
    pg.desc = Some("The liquidity pools you follow: size, volume, the real 30 day result and the risk grade now, and what changed since.");
    pg.extra_js = Some(JS.as_str());
    pg.tools.extend(["pools_by_key", "followed_pools"]);
    ok(pg.render(r#"<h1 class="sr">Followed pools</h1><div id="fw" aria-busy="true" aria-live="polite"><div class="skel" style="height:220px"></div></div>"#), "public, max-age=300")
}

/// `GET /followed/state?pool=`: whether this visitor has an account to keep the list in, and follows this pool there.
pub async fn state(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let me = follow::account_of(&app, &h);
    let followed = match &me {
        Some(w) => follow::as_owner(w, api_uncounted(&app, "followed_pools", args(&[("pool", json!(q(&qm, "pool")))]))).await.is_ok_and(|v| v["count"].as_u64() > Some(0)),
        None => false,
    };
    crate::accounts::reply(StatusCode::OK, json!({ "account": me.is_some(), "followed": followed }))
}

/// `POST /followed/rows {pools}`: the list with its figures. `pools` is what the browser holds.
pub async fn rows(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let mine: Vec<Value> = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["pools"].as_array().cloned()).unwrap_or_default().into_iter().take(follow::LIMIT).collect();
    let me = follow::account_of(&app, &h);
    let local = async { if mine.is_empty() { Ok(json!({ "pools": [] })) } else { api(&app, "pools_by_key", args(&[("pools", json!(mine))])).await } };
    let saved = async { match &me { Some(w) => Some(follow::as_owner(w, api(&app, "followed_pools", Map::new())).await), None => None } };
    let (local, saved) = futures::join!(local, saved);
    super::swap_page::fragment(list(local, saved, me.as_deref()))
}

fn list(local: Result<Value, String>, saved: Option<Result<Value, String>>, me: Option<&str>) -> String {
    let mut warn = String::new();
    let mut at = Value::Null;
    let mut pools: Vec<Value> = vec![];
    for part in saved.into_iter().chain([local]) {
        match part {
            Ok(v) => {
                if at.is_null() { at = v["updatedAt"].clone(); }
                for p in v["pools"].as_array().into_iter().flatten() {
                    if !pools.iter().any(|x| x["key"] == p["key"]) { pools.push(p.clone()); }
                }
            }
            Err(e) => warn = note(&e, true),
        }
    }
    let keep = match me {
        Some(w) => format!("Saved in your account, {}.", esc(&w.strip_prefix("email:").map_or_else(|| short(w), str::to_string))),
        None => r#"Kept in this browser only. <a href="/account">Sign in</a> to see them on every device."#.to_string(),
    };
    let acct = if me.is_some() { r#" data-account="1""# } else { "" };
    if pools.is_empty() {
        let none = if warn.is_empty() { r#"<p><b>You follow no pools yet</b></p><p class="muted">Open a pool and press Follow. It then stands here with what changed since.</p><a class="btn go" href="/pools">See pools</a>"#.to_string() } else { format!(r#"{warn}<button type="button" class="btn" data-again>Try again</button>"#) };
        let keep = if me.is_some() { String::new() } else { r#"<p class="muted fw-f">Followed pools in your account? <a href="/account">Sign in</a></p>"#.into() };
        return format!(r#"<div{acct}><div class="fw-no">{none}</div>{keep}</div>"#);
    }
    // The newest first, as the account's list is; the two lists may be mixed.
    pools.sort_by(|a, b| s(b, "followedAt").cmp(s(a, "followedAt")));
    let rows: String = pools.iter().map(row).collect();
    format!(
        r#"<div{acct}>{warn}<div class="fw"><div class="fw-h" aria-hidden="true"><span>Pool</span><span class="k">APR, 30 days</span><span class="k">TVL</span><span class="k">Volume 24h</span><span class="k">Risk</span><span>Followed</span><span></span></div><ul>{rows}</ul></div><p class="muted fw-f">{keep}</p><p class="muted fw-f">The small line is the change since you followed. APR is what a ±5% range left alone really earned, as a yearly rate (±1% for two dollars).{} Not financial advice.</p></div>"#,
        at.as_str().map(|t| format!(" Updated {}.", esc(&nice_time(t)))).unwrap_or_default()
    )
}

/// "+12%" from the tool's own change; nothing when it is not known or nothing moved.
fn moved(v: &Value) -> String {
    v.as_f64().map(|x| if x.abs() >= 10.0 { x.round() } else { x }).filter(|x| *x != 0.0).map(|x| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x))).unwrap_or_default()
}

fn row(p: &Value) -> String {
    let (key, c, then) = (s(p, "key"), &p["change"], &p["then"]);
    let rec = json!({ "pool": key, "followedAt": p["followedAt"], "then": then }).to_string();
    let name = match s(p, "pair") { "" => "Pool".to_string(), x => esc(x) };
    let day = chrono::DateTime::parse_from_rfc3339(s(p, "followedAt")).map(|d| format!("<i>Followed </i>{}", d.format("%-d %b"))).unwrap_or_default();
    let acts = r#"<span class="fw-a"><button type="button" class="btn" data-un>Unfollow</button></span>"#;
    let off = format!(r#"<div class="fw-u"><span>Unfollowed <b>{name}</b></span><button type="button" class="btn" data-back>Undo</button></div>"#);
    if p["listed"] != true {
        let id = key.split_once(':').map_or(key, |x| x.1);
        let place = format!("{} {}", s(p, "chain"), short(id));
        return format!(r#"<li data-rec="{}" class="gone"><div class="fw-p">{}<span><b>{name}</b><small>{}</small></span></div><p class="fw-g">{}</p><small class="fw-d">{day}</small>{acts}{off}</li>"#, esc(&rec), pair_logos(p), esc(&place), esc(s(p, "note")));
    }
    let cell = |cls: &str, k: &str, v: String, sub: String| format!(r#"<div class="fw-v {cls}"><span class="k">{k}</span><b>{v}</b><small>{sub}</small></div>"#);
    let money = |v: &Value| if v.is_null() { UNKNOWN.to_string() } else { usd_v(v) };
    let real = &p["now"]["realAprPct"];
    let days = shown_real(p)["days"].as_f64().filter(|d| *d < 29.5).map(|d| format!("last {d:.0} days")).unwrap_or_default();
    let apr_then = match (then["realAprPct"].as_f64(), c["realAprPoints"].as_f64()) { (Some(_), Some(x)) if x != 0.0 => format!("was {}", pct(&then["realAprPct"])), _ => days };
    let risk_then = match c["risk"].as_str() { Some(w @ ("worse" | "better")) => format!(r#"<span class="{}">was {}</span>"#, if w == "worse" { "warn" } else { "ok" }, esc(s(then, "risk"))), _ => String::new() };
    let place = [format!("{}{}", mini(p["chainLogo"].as_str()), esc(s(p, "chain"))), format!("{}{}", mini(p["dexLogo"].as_str()), esc(&shown_dex(s(p, "dex")))), p["feePct"].as_f64().map(|f| format!("{}%", pct_plain(f))).unwrap_or_default()];
    let place = place.iter().filter(|x| !x.is_empty()).map(|x| format!("<span>{x}</span>")).collect::<Vec<_>>().join(r#"<span class="sep">·</span>"#);
    format!(
        r#"<li data-rec="{}"><a class="fw-p" href="{}">{}<span><b>{name}</b><small>{place}</small></span></a>{}{}{}{}<small class="fw-d">{day}</small>{acts}{off}</li>"#,
        esc(&rec), pool_href(key), pair_logos(p),
        cell("a", "APR, 30 days", if real.is_null() { UNKNOWN.into() } else { pct(real) }, apr_then),
        cell("t", "TVL", money(&p["tvlUsd"]), moved(&c["tvlPct"])),
        cell("o", "Volume 24h", money(&p["volume24hUsd"]), moved(&c["volume24hPct"])),
        cell("r", "Risk", risk_badge(s(p, "risk")), risk_then),
    )
}

pub const CSS: &str = "
.fw,.fw-no{margin-top:16px}.fw{border-radius:var(--r);background:var(--card);overflow:hidden}.fw ul{list-style:none;margin:0;padding:0}.fw-h,.fw li{display:grid;grid-template-columns:minmax(0,2.4fr) repeat(3,minmax(84px,1fr)) 56px 60px 104px;column-gap:16px;align-items:center;padding:0 18px}
.fw-h{min-height:36px;color:var(--mute);font-size:var(--t-foot);text-align:right}.fw-h>span:first-child{text-align:left}.fw-h .k{font-size:inherit}
.fw li{position:relative;min-height:68px;padding-top:10px;padding-bottom:10px;border-top:.5px solid var(--sep)}.fw-p{display:flex;align-items:center;gap:12px;min-width:0;color:var(--text)}a.fw-p:hover b{color:var(--blue)}.fw-p>span:last-child{min-width:0}.fw-p b{display:block;font-weight:600;overflow-wrap:anywhere}.fw-p small{display:flex;flex-wrap:wrap;align-items:center;gap:0 5px;color:var(--mute);font-size:var(--t-foot)}.fw-p small>span{display:inline-flex;align-items:center;gap:4px}
.fw-v{text-align:right;font-variant-numeric:tabular-nums}.fw-v .k{display:none}.fw-v b{display:block;font-weight:600;white-space:nowrap}.fw-v b .muted{font-weight:400}.fw-v small,.fw-d{display:block;min-height:1.3em;color:var(--mute);font-size:var(--t-foot);line-height:1.3;white-space:nowrap}.fw-v small .warn{color:var(--amber)}.fw-v small .ok{color:var(--green)}
.fw-a{text-align:right}.fw-d{text-align:right;min-height:0}.fw-d i{display:none}.fw-u{display:none;grid-column:1/-1;align-items:center;justify-content:space-between;gap:12px;min-height:48px;color:var(--mute)}.fw-u b{color:var(--text);font-weight:600}.fw li.off>:not(.fw-u){display:none}.fw li.off>.fw-u{display:flex}
.fw-g{grid-column:2/6;text-wrap:balance;margin:0;color:var(--mute);font-size:var(--t-foot);text-align:right}.fw-f{margin:12px 0 0;font-size:var(--t-foot)}.fw-f a{color:var(--blue)}
.fw-no{padding:clamp(28px,6vh,56px) 18px;border-radius:var(--r);background:var(--card);text-align:center}.fw-no p{max-width:42ch;margin:0 auto 6px}.fw-no .btn{margin-top:12px}
@media (max-width:1200px){.fw-h,.fw li{column-gap:10px}}
.pl-top:has(>[href=\"/followed\"])>span{flex:none}.pl-top>[href=\"/followed\"]{margin-right:auto}@media (max-width:350px){.pph .cgo .btn{padding:0 8px}}
@media (max-width:820px){.fw-h{display:none}.fw li{grid-template-columns:repeat(3,minmax(0,1fr));gap:10px;padding:14px 16px}.fw li:not(.off)>.fw-v{align-self:start}.fw li:first-child{border-top:0}.fw-p{grid-column:1/-1;padding-right:44px}.fw-v{text-align:left}.fw-v .k{display:block;white-space:nowrap;color:var(--mute);font-size:var(--t-foot)}.fw-v.r{position:absolute;top:14px;right:16px;text-align:right}.fw-v.r .k{display:none}
.fw-d{grid-column:1/3;text-align:left}.fw-d i{display:inline;font-style:normal}.fw-a{grid-column:3;justify-self:end}.fw-g{grid-column:1/-1;text-align:left}.fw-v small:empty{display:none}}
";

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Value {
        json!({ "key": "base:0xabcdef01", "pair": "WETH-<b>", "chain": "Base", "dex": "Aero", "feePct": 0.05, "listed": true, "tvlUsd": 5e6, "volume24hUsd": 9e6, "risk": "C", "realApr": { "aprPct": 12.0, "days": 30.0 },
            "now": { "realAprPct": 12.0 }, "followedAt": "2026-12-12T10:00:00Z", "then": { "pair": "WETH-<b>", "realAprPct": 20.0, "risk": "B" }, "change": { "tvlPct": 12.4, "volume24hPct": -3.2, "realAprPoints": -8, "risk": "worse" } })
    }

    #[test]
    fn a_row_says_now_and_then() {
        let h = row(&pool());
        for want in ["WETH-&lt;b&gt;", "/pools/base/0xabcdef01", "$5.00M", "+12%", "$9.00M", "-3.2%", "12.0%", "was 20.0%", "was B", "</i>12 Dec", "data-un", "data-back"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("<b>WETH-<b>"));
    }

    #[test]
    fn what_is_not_known_is_never_zero() {
        let mut p = pool();
        for k in ["tvlUsd", "volume24hUsd", "realApr", "change"] { p[k] = Value::Null; }
        p["now"]["realAprPct"] = Value::Null;
        let h = row(&p);
        assert!(h.matches("Not known").count() == 3 && !h.contains("$0") && !h.contains("0.00%") && !h.contains("n/a"), "{h}");
        let h = row(&json!({ "key": "base:0xdeadbeef00112233", "pair": "OLD-ONE", "chain": "base", "listed": false, "note": "This pool is not in our list now.", "followedAt": "2026-12-12T10:00:00Z", "then": null }));
        assert!(h.contains("OLD-ONE") && h.contains("not in our list now") && h.contains("data-un") && !h.contains("$0") && !h.contains("href"), "{h}");
    }

    #[test]
    fn both_lists_show_once_and_say_where_they_are_kept() {
        let mut other = pool();
        other["key"] = json!("base:0xffffffff");
        let h = list(Ok(json!({ "pools": [pool(), other] })), Some(Ok(json!({ "pools": [pool()] }))), Some("0x1111111111111111111111111111111111111111"));
        assert!(h.matches("<li ").count() == 2 && h.contains(r#"data-account="1""#) && h.contains("Saved in your account"), "{h}");
        let h = list(Ok(json!({ "pools": [] })), None, None);
        assert!(h.contains("You follow no pools yet") && !h.contains("data-account"), "{h}");
        let h = list(Ok(json!({ "pools": [] })), Some(Err("Your followed pools did not load.".into())), Some("email:a@b.c"));
        assert!(h.contains("did not load") && h.contains("data-again") && !h.contains("You follow no pools yet"), "a failed read is not an empty list: {h}");
    }

    #[test]
    fn the_button_carries_todays_figures() {
        let h = button(&json!({ "pools": [{ "key": "base:0xab", "listed": true, "now": { "pair": "A\"B", "tvlUsd": 5 } }] }));
        assert!(h.contains(r#"data-pool="base:0xab""#) && h.contains("&quot;tvlUsd&quot;:5") && h.contains("Follow"), "{h}");
        assert!(button(&json!({ "pools": [{ "listed": false }] })).is_empty());
        assert!(BUTTON_JS.contains("MAX=200") && !BUTTON_JS.contains("__LIMIT__"));
    }
}
