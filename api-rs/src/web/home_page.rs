//! `/`: one question box and live answers. Tapping a question shows its answer in large type; the box hands anything
//! else to Ask. Below it, one panel to connect an AI or an app. Every number is an answer of an API tool.

use super::*;

/// The icon of a protocol, from DefiLlama's icon set (the first letter shows when there is none).
fn proto_icon(name: &str) -> String {
    let n = name.to_lowercase();
    let slug = [("aave", "aave-v3"), ("morpho", "morpho"), ("kamino", "kamino-lend"), ("jupiter", "jupiter-lend"), ("pendle", "pendle"), ("euler", "euler"), ("fluid", "fluid"), ("spark", "sparklend"), ("yearn", "yearn-finance"), ("compound", "compound-v3"), ("moonwell", "moonwell"), ("venus", "venus"), ("lido", "lido"), ("rocket", "rocket-pool"), ("jito", "jito"), ("sanctum", "sanctum"), ("aero", "aerodrome-v2"), ("uniswap", "uniswap-v3"), ("pancake", "pancakeswap-amm-v3"), ("silo", "silo-v2")]
        .iter().find(|(k, _)| n.contains(k)).map(|(_, v)| *v);
    let letter = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    match slug {
        Some(sl) => format!(r#"<span class="pi">{}<img src="https://icons.llamao.fi/icons/protocols/{sl}?w=32&amp;h=32" alt="" width="16" height="16" loading="lazy" decoding="async" onerror="this.style.visibility='hidden'"></span>"#, esc(&letter)),
        None => format!(r#"<span class="pi">{}</span>"#, esc(&letter)),
    }
}

fn cap_first(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The bears of our own collection, cut out, 8 in a row, 18 by 18 pixels each. `--n` picks one.
pub const CUB: &str = ".cub{display:block;width:var(--w,88px);aspect-ratio:1;background:url(/bears-cut.png) calc(var(--n,0)*100%/7) 0/800% 100% no-repeat;image-rendering:pixelated}@keyframes hop{0%,100%{transform:none}35%{transform:translateY(-22%) rotate(-5deg)}70%{transform:translateY(0) scale(1.06,.94)}}.cub.hop{animation:hop .5s ease-out}@media (hover:hover){.cub:hover{animation:hop .5s ease-out}}@media (prefers-reduced-motion:reduce){.cub,.cub.hop,.cub:hover{animation:none!important}}";

const STYLE: &str = r#"<style>
.hq{container-type:inline-size}.hs{position:relative;padding-top:clamp(8px,3vh,36px)}
.hq h1{font-size:clamp(38px,7.6cqw,88px);line-height:1.02;letter-spacing:-.035em;text-wrap:balance;font-weight:600;margin:0;text-align:center}
.hq-s{font-size:var(--t-title3);line-height:1.45;color:var(--soft);text-align:center;margin:clamp(18px,2.4cqw,28px) auto 0;max-width:460px;text-wrap:balance}
.fx{position:absolute;inset:0;pointer-events:none}.fx>i{position:absolute;display:block}.fx>i>*{display:block;rotate:var(--r,0deg)}
.hq-w{position:relative;max-width:600px;margin:52px auto 0}.peek{position:absolute;right:34px;bottom:100%;width:96px;height:96px;overflow:hidden;cursor:pointer}.peek>span{position:absolute;inset:0;transform:translateY(29%);transition:transform .35s cubic-bezier(.34,1.56,.64,1)}.hq-w:focus-within .peek>span,.peek:hover>span{transform:translateY(5%)}.peek .cub{--w:96px;animation:none}
.say{position:absolute;right:136px;bottom:calc(100% + 14px);padding:9px 14px;border-radius:var(--r) var(--r) 3px var(--r);background:var(--text);color:var(--bg);font-size:var(--t-sub);font-weight:600;white-space:nowrap;opacity:0;transform:scale(.8) translateY(6px);transform-origin:100% 100%;transition:opacity .15s,transform .25s cubic-bezier(.34,1.56,.64,1);pointer-events:none}.hq-w:focus-within .say,.say.on{opacity:1;transform:none}
.hq-f{display:flex;align-items:center;gap:8px;position:relative;height:64px;padding:0 10px 0 26px;border-radius:999px;background:var(--card);border:1px solid var(--line2);transition:border-color .12s,box-shadow .12s}.hq-f:focus-within{border-color:var(--blue);box-shadow:0 0 0 4px var(--blue-soft)}
.hq-f input,.hq-f input:focus{flex:1;min-width:0;height:100%;padding:0;border:0;outline:0;box-shadow:none;background:none;color:var(--text);font:inherit;font-size:19px}.hq-f input::placeholder{color:var(--mute)}
.hq-f button{flex:none;display:grid;place-items:center;width:44px;height:44px;min-height:0;padding:0;border:0;border-radius:50%;background:var(--text);color:var(--bg)}.hq-f button svg{width:20px;height:20px}
.hq-q{display:flex;flex-wrap:wrap;justify-content:center;gap:8px;margin:18px auto 0;max-width:820px;padding:0;border:0}.hq-q .tbp{height:40px;max-width:none}.hq-q .tbp:has(input:focus-visible){box-shadow:0 0 0 3px var(--blue-soft)}
.hq-a{display:none;grid-template-columns:minmax(0,1.1fr) minmax(0,1fr);gap:clamp(28px,6vw,88px);align-items:center;min-height:290px;margin-top:clamp(28px,5vh,64px)}
.hq:has(#q0:checked) .a0,.hq:has(#q1:checked) .a1,.hq:has(#q2:checked) .a2,.hq:has(#q3:checked) .a3,.hq:has(#q4:checked) .a4{display:grid}
.hq-a .cub{--w:92px;margin:0 0 10px 2px}.hq-n{font-size:clamp(60px,8vw,116px);line-height:.98;letter-spacing:-.045em;font-weight:600;font-variant-numeric:tabular-nums;white-space:nowrap}.hq-n.w{font-size:clamp(48px,6.2vw,84px)}
.hq-a p{font-size:clamp(19px,2vw,24px);line-height:1.35;letter-spacing:-.01em;color:var(--soft);margin:16px 0 20px;max-width:21em;text-wrap:pretty}.hq-a p b{color:var(--text)}.hq-o{font-size:var(--t-head);font-weight:600}
.ho-r{display:flex;align-items:center;gap:14px;min-height:68px;padding:10px 0;border-top:1px solid var(--line);color:var(--text)}.hq-l>:first-child{border-top:0}a.ho-r:hover{color:var(--text)}a.ho-r:hover b{text-decoration:underline;text-underline-offset:3px}
.ho-r .m{flex:1;min-width:0}.ho-r b{display:block;font-size:17px;font-weight:600;line-height:1.3;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.ho-r i{display:block;font-style:normal;font-weight:400;font-size:var(--t-sub);color:var(--mute);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.ho-r .v{text-align:right;font-variant-numeric:tabular-nums}
.ho-lg{display:inline-flex;flex:none}.ho-lg span{position:relative;display:grid;place-items:center;width:38px;height:38px;border-radius:50%;background:var(--card2);border:2px solid var(--bg);font-size:var(--t-foot);font-weight:600;color:var(--soft);overflow:hidden}.ho-lg span+span{margin-left:-13px}.ho-lg img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover}
.hc>.cub{position:absolute;right:clamp(28px,6vw,72px);top:-92px;--w:98px}.hc>p{font-size:var(--t-title3);color:var(--soft);margin:14px 0 0}.hc{position:relative;margin-top:clamp(120px,17vh,180px);padding:clamp(28px,4vw,48px);border-radius:var(--r);background:var(--card);border:1px solid var(--line)}
.hc h2,.he h2{font-size:clamp(32px,4.6vw,56px);line-height:1.05;letter-spacing:-.03em;margin:0;text-wrap:balance}.hc .hq-q{justify-content:flex-start;margin:24px 0 0}
.hc-p{display:none;grid-template-columns:minmax(0,1fr) minmax(0,1.2fr);gap:clamp(24px,4vw,56px);align-items:center;margin-top:18px}.hc:has(#c0:checked) .p0,.hc:has(#c1:checked) .p1,.hc:has(#c2:checked) .p2,.hc:has(#c3:checked) .p3{display:grid}
.hc-p p{font-size:var(--t-title3);line-height:1.45;color:var(--soft);margin:0 0 22px}.hc-p .tbp{height:44px;padding:0 22px}
.hc-c{min-width:0;border-radius:var(--r);background:var(--bg2);overflow:hidden}.hc-c pre{margin:0;padding:20px 22px;font-family:var(--mono);font-size:var(--t-foot);line-height:1.7;white-space:pre-wrap;overflow-wrap:anywhere;color:var(--text)}.hc-c pre+pre{border-top:1px solid var(--line);color:var(--soft)}
.hc-u{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:20px 22px}.hc-u code{font-size:var(--t-head);overflow-wrap:anywhere}.hc-u small{display:block;font-size:var(--t-foot);color:var(--mute);margin-bottom:4px;font-family:var(--font)}
.he{text-align:center;padding:clamp(36px,6vh,64px) 0 0}.he .own{margin:34px auto 0;font-size:var(--t-head);font-weight:600}.he .own a{color:var(--blue)}.he .bears{flex-wrap:nowrap;gap:clamp(2px,1.4vw,18px);margin:18px 0 -21px}.he .bears .cub{--w:clamp(38px,8vw,84px);flex:none}.he p{font-size:var(--t-title3);line-height:1.5;color:var(--soft);max-width:560px;margin:18px auto 26px;text-wrap:balance}.he div{display:flex;flex-wrap:wrap;justify-content:center;gap:10px}.he .tbp{height:44px;padding:0 22px}.he small{display:block;margin-top:28px;font-size:var(--t-foot);color:var(--mute)}
@media (max-width:900px){.hq-a{grid-template-columns:minmax(0,1fr);gap:22px;align-items:start;min-height:0}.hc-p{grid-template-columns:minmax(0,1fr);min-height:0}}
@media (max-width:640px){.hq-s{font-size:var(--t-body);margin:14px auto 22px}.hq-f{height:58px;padding:0 7px 0 20px}.hq-f input,.hq-f input:focus{font-size:17px}.hq-q:not(.k){flex-wrap:nowrap;justify-content:flex-start;overflow-x:auto;margin-left:calc(var(--pad)*-1);margin-right:calc(var(--pad)*-1);padding:2px var(--pad);scrollbar-width:none}.hq-q::-webkit-scrollbar{display:none}.hq-q .tbp{flex:none}.hc{border-radius:var(--r);padding:28px 18px}.hc-u{flex-wrap:wrap;padding:16px}.hc-u>span{flex:1 1 220px;min-width:0}.hc-u code{font-size:var(--t-sub)}.hc-c pre{padding:16px}}
@media (prefers-reduced-motion:reduce){.hs *{transition:none!important}}
@container (max-width:640px){.hs{padding-top:92px}.fx>i{left:var(--px)!important;right:auto!important;top:var(--py)!important;scale:.66;transform-origin:0 0}.hq-w{margin-top:64px}.peek{right:22px}.say{right:122px}}
/* One choice of a few is one track with a raised part, as on an iPhone; it slides sideways where it does not fit. */
.hq-q.hq-q{position:relative;flex-wrap:nowrap;justify-content:flex-start;gap:0;width:max-content;max-width:100%;min-width:0;margin:22px auto 0;padding:3px;border-radius:999px;background:var(--fill);overflow-x:auto;scrollbar-width:none}.hq-q.k.k{margin:16px 0 0}
.hq-q.hq-q .tbp{flex:none;justify-content:center;height:38px;padding:0 17px;background:none;color:var(--text);font-weight:400}.hq-q.hq-q .tbp:has(input:checked){background:var(--seg);color:var(--text);font-weight:600;box-shadow:0 1px 5px rgba(0,0,0,.13)}
/* The answer stands in one large panel with a bear on its edge. */
.hq-a{position:relative;min-height:0;margin-top:72px;padding:clamp(20px,2.6vw,34px);border-radius:var(--r);background:var(--card)}.hq-a .cub{--w:62px;position:absolute;left:clamp(26px,4vw,50px);top:-58px;margin:0}
.hq-n{line-height:1}.hq-o,.he .own a{display:inline-flex;align-items:center;color:var(--blue)}:is(.hq-o,.he .own a)::after{content:"";width:7px;height:7px;margin-left:7px;border:solid currentColor;border-width:2px 2px 0 0;transform:rotate(45deg)}
.hq-l .ho-r{border-top:.5px solid var(--sep)}.hq-l>:first-child{border-top:0}.ho-lg span{border-color:var(--card)}
.hc>.cub{--w:62px;top:-58px}.hc{margin-top:76px;padding:clamp(20px,2.6vw,34px);border:0}.hc h2 i,.he h2 i{font-style:normal;color:var(--mute)}.hc h2{max-width:17em}.hc-c{background:var(--fill)}.hc-c pre+pre{border-color:var(--sep)}
.hc-u button{flex:none}.he{padding-top:clamp(36px,6vh,64px)}
@media (max-width:640px){.hq-q:not(.k).hq-q{width:auto;max-width:none;margin:14px 0 0;padding:3px;border-radius:999px}.hq-q.k.k{width:100%}.hq-q.k.k .tbp{flex:1 1 auto;padding:0 8px;font-size:var(--t-sub)}.hq-a{margin-top:68px;padding:18px 18px 6px}.hq-a .cub{left:16px}.hq-a p{font-size:var(--t-title3)}.hc{margin-top:70px;padding:18px;border-radius:var(--r)}.he{padding-top:32px}.hc .hc-u{flex-wrap:nowrap;padding:12px 14px}.hc .hc-u>span{flex:1 1 0}}
/* The rewards panel: what a day of holding gives, beside the ways to earn. */
.rw-g{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1.1fr);gap:clamp(20px,4vw,56px);align-items:start;margin-top:20px}.rw-g .hq-q.k.k{margin:0 0 22px}.rw-g .hq-n{white-space:nowrap}.rw-v{display:none}.hc:has(#r0:checked) .v0,.hc:has(#r1:checked) .v1,.hc:has(#r2:checked) .v2{display:block}.rw-v p{font-size:var(--t-title3);line-height:1.45;color:var(--soft);margin:12px 0 22px}.rw-b{display:flex;flex-wrap:wrap;gap:10px}.rw-b .tbp{height:44px;padding:0 22px}.rw-g .ho-r i{white-space:normal}.hc .rw-f{font-size:var(--t-foot);line-height:1.5;color:var(--mute);margin:18px 0 0}
@media (max-width:900px){.rw-g{grid-template-columns:minmax(0,1fr)}}
</style>"#;

/// Round logos side by side: each shows its first letter until (or unless) the image loads.
fn logos(list: &[(Option<&str>, &str)]) -> String {
    let one = |(url, name): &(Option<&str>, &str)| {
        let img = url.filter(|u| u.starts_with('/') || u.starts_with("https://")).map(|u| format!(r#"<img src="{}" alt="" width="34" height="34" decoding="async" onerror="this.remove()">"#, esc(u))).unwrap_or_default();
        format!("<span>{}{img}</span>", esc(&name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()))
    };
    format!(r#"<span class="ho-lg" aria-hidden="true">{}</span>"#, list.iter().map(one).collect::<String>())
}

/// A row as the app draws it: logos, a name with a line under it, a value with a line under it.
fn row(href: &str, logos: &str, name: &str, line: &str, value: &str, under: &str) -> String {
    let (open, close) = if href.is_empty() { (r#"<div class="ho-r">"#.to_string(), "</div>") } else { (format!(r#"<a class="ho-r" href="{}">"#, esc(href)), "</a>") };
    format!(r#"{open}{logos}<span class="m"><b>{}</b><i>{}</i></span><span class="v"><b>{}</b><i>{}</i></span>{close}"#, esc(name), esc(line), esc(value), esc(under))
}

/// One answer: the number in large type, a sentence about it, a way in, and what comes next to it.
struct Answer {
    ask: &'static str,
    big: String,
    text: String,
    href: String,
    open: &'static str,
    rows: String,
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

/// The questions that have a live answer now. One without an answer is left out.
fn answers(pools: &[Value], markets: &[Value], borrow: &[Value], stocks: &Value, check: Option<&Value>) -> Vec<Answer> {
    let cap = cap_first;
    let mut out = Vec::new();
    let pair = |p: &Value| {
        let names: Vec<&str> = s(p, "pair").split(['-', '/']).collect();
        let l = |i: usize| (p["tokenLogos"][i].as_str(), names.get(i).copied().unwrap_or("?"));
        logos(&[l(0), l(1)])
    };
    if let Some(p) = pools.first() {
        out.push(Answer {
            ask: "Top lower risk pool",
            big: usd(num(&p["fees24hUsd"])),
            text: format!("in fees in 24 hours. <b>{}</b> at {} on {} is the busy one today. Risk grade {}.", esc(s(p, "pair")), esc(s(p, "dex")), esc(s(p, "chain")), esc(s(p, "risk"))),
            href: pool_href(s(p, "key")),
            open: "Open this pool",
            rows: pools.iter().skip(1).take(4).map(|p| row(&pool_href(s(p, "key")), &pair(p), s(p, "pair"), &format!("{} on {}", s(p, "dex"), s(p, "chain")), &usd(num(&p["fees24hUsd"])), &format!("Risk {}", s(p, "risk")))).collect(),
        });
    }
    // One market of each protocol, so the list compares.
    let one_each = |list: &[Value]| { let mut seen = std::collections::HashSet::new(); list.iter().filter(|m| seen.insert(s(m, "protocol").to_string())).take(5).cloned().collect::<Vec<Value>>() };
    let icon = |m: &Value| format!(r#"<span class="ho-lg" aria-hidden="true">{}</span>"#, proto_icon(s(m, "protocol")).replace(r#"<span class="pi">"#, "<span>"));
    let best = one_each(markets);
    if let Some(m) = best.first() {
        out.push(Answer {
            ask: "Best USDC yield",
            big: format!("{}%", pct_plain(num(&m["totalApyPct"]))),
            text: format!("a year for lending USDC on <b>{}</b>, {}. {} is already there.", esc(s(m, "protocol")), esc(&cap(s(m, "chain"))), usd(num(&m["tvlUsd"]))),
            href: "/earn?token=USDC".into(),
            open: "See all USDC rates",
            rows: best.iter().skip(1).map(|m| row("", &icon(m), s(m, "protocol"), &cap(s(m, "chain")), &format!("{}%", pct_plain(num(&m["totalApyPct"]))), "a year")).collect(),
        });
    }
    let loans = one_each(borrow);
    if let Some(m) = loans.first() {
        out.push(Answer {
            ask: "Cheapest ETH loan",
            big: format!("{}%", pct_plain(num(&m["borrowApyPct"]))),
            text: format!("a year to borrow USDC and keep your ETH, on <b>{}</b>, {}. Up to {}% of its value.", esc(s(m, "protocol")), esc(&cap(s(m, "chain"))), pct_plain(num(&m["maxLtvPct"]))),
            href: "/earn".into(),
            open: "Open Earn",
            rows: loans.iter().skip(1).map(|m| row("", &icon(m), s(m, "protocol"), &cap(s(m, "chain")), &format!("{}%", pct_plain(num(&m["borrowApyPct"]))), "a year")).collect(),
        });
    }
    let priced: Vec<&Value> = stocks["tokens"].as_array().into_iter().flatten().filter(|t| t["priceUsd"].is_number()).collect();
    if let Some(t) = priced.first() {
        out.push(Answer {
            ask: "NVIDIA on chain",
            big: format!("${:.2}", num(&t["priceUsd"])),
            text: format!("for <b>{}</b> from {}. It is one of {} tokens that follow NVIDIA.", esc(s(t, "symbol")), esc(s(t, "issuer")), thousands(stocks["matched"].as_u64().unwrap_or(priced.len() as u64))),
            href: "/tokenized-stocks?q=NVDA".into(),
            open: "See all stocks",
            rows: priced.iter().skip(1).take(4).map(|t| row("", "", s(t, "symbol"), t["issuer"].as_str().unwrap_or("Issuer"), &format!("${:.2}", num(&t["priceUsd"])), "")).collect(),
        });
    }
    if let Some(c) = check.filter(|c| c["checked"] == true) {
        let fact = |k: &str, v: &str| row("", "", k, "", v, "");
        out.push(Answer {
            ask: "AERO warnings",
            big: cap(s(c, "verdict")),
            text: match c["flags"][0].as_str() {
                Some(w) => format!("on <b>{}</b>: {}. Good to know before you buy.", esc(s(c, "symbol")), esc(w)),
                None => format!("on <b>{}</b> in the quick check.", esc(s(c, "symbol"))),
            },
            href: format!("/scan?chain=base&token={AERO}"),
            open: "See the full check",
            rows: [
                fact("Buy tax", &format!("{}%", pct_plain(num(&c["buyTaxPct"])))),
                fact("Sell tax", &format!("{}%", pct_plain(num(&c["sellTaxPct"])))),
                fact("Can be sold", if c["honeypot"] == false { "Yes" } else { "Check first" }),
                c["holders"].as_u64().map(|n| fact("Holders", &thousands(n))).unwrap_or_default(),
            ].concat(),
        });
    }
    out
}

/// The bears beside the headline. They stand still. Decoration only.
fn beside() -> String {
    // Place on a wide page, place on a phone (a band above the headline), tilt, what it is.
    let it = |place: &str, phone: (&str, &str), tilt: i32, what: String| format!(r#"<i style="{place};--px:{};--py:{};--r:{tilt}deg">{what}</i>"#, phone.0, phone.1);
    let cub = |n: u8, w: u8| format!(r#"<b class="cub" style="--n:{n};--w:{w}px"></b>"#);
    [
        it("left:3%;top:7%", ("1%", "14px"), -12, cub(4, 100)),
        it("right:4%;top:4%", ("76%", "8px"), 10, cub(5, 106)),
    ].concat()
}

/// The questions as choices and their answers; the first one is open. Works without JavaScript.
fn stage(list: &[Answer]) -> String {
    let pick: String = list.iter().enumerate().map(|(i, a)| format!(r#"<label class="tbp"><input type="radio" name="hq" id="q{i}"{}>{}</label>"#, if i == 0 { " checked" } else { "" }, esc(a.ask))).collect();
    let panes: String = list.iter().enumerate().map(|(i, a)| {
        let word = if a.big.starts_with(|c: char| c == '$' || c.is_ascii_digit()) && !a.big.contains(' ') { "" } else { " w" };
        format!(r#"<div class="hq-a a{i}"><div><b class="cub" style="--n:{}" aria-hidden="true"></b><div class="hq-n{word}">{}</div><p>{}</p><a class="hq-o" href="{}">{}</a></div><div class="hq-l">{}</div></div>"#, [3, 5, 4, 7, 6][i % 5], esc(&a.big), a.text, esc(&a.href), a.open, a.rows)
    }).collect();
    format!(r#"<fieldset class="hq-q" aria-label="Questions with a live answer">{pick}</fieldset>{panes}"#)
}

/// What the weekly rewards are and what holding BTB adds. The numbers come from the rules that pay them (rewards.rs).
fn rewards_panel(r: Option<&Value>) -> String {
    const HOLD: [f64; 3] = [10_000.0, 100_000.0, 1_000_000.0];
    let big = super::mine_page::big;
    let pick: String = HOLD.iter().enumerate().map(|(i, h)| format!(r#"<label class="tbp"><input type="radio" name="rw" id="r{i}"{}>{}</label>"#, if i == 1 { " checked" } else { "" }, big(*h))).collect();
    let panes: String = HOLD.iter().enumerate().map(|(i, h)| {
        let xp = crate::rewards::hold_bonus_xp(Some(*h), Some(*h));
        let swaps = xp / crate::rewards::TX_XP;
        let like = if swaps <= 1.0 { "The same as one swap.".to_string() } else if swaps <= crate::rewards::TX_XP_DAILY_CAP as f64 { format!("The same as {} swaps.", big(swaps)) } else { "The most a wallet can get for holding.".into() };
        format!(r#"<div class="rw-v v{i}"><div class="hq-n w">+{} XP</div><p>a day for holding <b>{} BTB</b>. {like}</p></div>"#, big(xp), big(*h))
    }).collect();
    let ways = [
        row("", "", "Hold BTB", "On Ethereum, from your second day in a row", "1 XP", "a day per 100 BTB"),
        row("", "", "Check in", "With $1 or more in a pool. More for each day in a row", &format!("{} to {} XP", big(crate::rewards::daily_xp(1)), big(crate::rewards::daily_xp(99))), "a day"),
        row("", "", "Look up your portfolio", "Here, in the API or in an AI app", &format!("{} XP", big(crate::rewards::PORTFOLIO_XP)), "a day"),
        row("", "", "Swap or bridge", &format!("Up to {} a day", crate::rewards::TX_XP_DAILY_CAP), &format!("{} XP", big(crate::rewards::TX_XP)), "each"),
        row("", "", "Invite friends", "They keep all of theirs", &format!("{}%", big(crate::rewards::REFERRAL_SHARE * 100.0)), "of their XP"),
    ].concat();
    // An unread pot is left out, never shown as zero.
    let pot = r.map(|r| num(&r["potBtb"])).filter(|p| *p >= 1.0).map(|p| format!("In the pot so far this week: <b>{} BTB</b>. ", big(p))).unwrap_or_default();
    format!(r#"<section class="hc"><b class="cub" style="--n:6" aria-hidden="true"></b><h2>Earn BTB every Friday. <i>Hold more, earn more points.</i></h2><p>Check in each day and collect points, called XP. Your part of all XP is your part of the week's BTB.</p><div class="rw-g"><div><fieldset class="hq-q k" aria-label="BTB you hold">{pick}</fieldset>{panes}<div class="rw-b"><a class="tbp go" href="/mine">Check in</a><a class="tbp" href="/swap?chain=ethereum&amp;to={BTB}">Get BTB</a></div></div><div class="hq-l">{ways}</div></div><p class="rw-f">BTB is sent once you have {min}. Smaller amounts wait and grow, and are lost if you do nothing for a week. {pot}The pot comes from trading fees in the BTB pools, so some weeks are small. The more people earn XP, the smaller each part. The price of BTB can fall.</p></section>"#, min = big(crate::rewards::MIN_PAYOUT_BTB))
}

const BTB: &str = "0x88888888c90cd71b35830dabfd24743dbc135b51";
const AERO: &str = "0x940181a94a35a4569e4529a3cdfb74e38fd98631";

/// Hands the question to Ask inside this browser (it never becomes part of an address), and lets the bear react.
const JS: &str = r#"(()=>{const f=document.getElementById('hqf');if(!f)return;const inp=f.querySelector('input'),say=document.querySelector('.say'),cub=document.querySelector('.peek .cub');let t=0,k=0;
const talk=(x,ms)=>{say.textContent=x;say.classList.add('on');clearTimeout(t);t=setTimeout(()=>{say.classList.remove('on');setTimeout(()=>say.textContent='Go on, I am listening.',200)},ms||2200)};
const hop=c=>{c.classList.remove('hop');void c.offsetWidth;c.classList.add('hop')};
f.addEventListener('submit',e=>{e.preventDefault();const v=inp.value.trim();if(!v){inp.focus();hop(cub);talk('Type something first.');return}try{sessionStorage.setItem('btb-ask-next',v)}catch(_){}location.href='/ask'});
const L=['Hello. I read 50+ chains.','Ask me about a token.','Paste any wallet.','I never ask for your keys.'];document.querySelector('.peek').addEventListener('click',()=>{hop(cub);talk(L[k++%L.length])});
/* A half hidden choice slides into view when it is chosen. */
document.querySelectorAll('.hq-q input').forEach(i=>i.addEventListener('change',()=>{const l=i.parentNode,q=l.parentNode;q.scrollTo({left:l.offsetLeft-(q.clientWidth-l.offsetWidth)/2,behavior:'smooth'})}));
document.querySelectorAll('main .cub').forEach(c=>c.addEventListener('click',()=>hop(c)));
})();"#;

/// The page, and whether its live answers are all there (right after a restart some tools are still loading).
pub async fn build(app: &App, base: &str) -> (String, bool) {
    let mut pg = Page::new("DeFi API and MCP Server for AI and Apps", "home", None);
    pg.desc = Some("Find the best place for your crypto: live pools, yields and risk grades on 50+ chains, here, in Claude, ChatGPT and Cursor, or through one API. Free to start, no signup.");
    pg.extra_js = Some(JS);
    let (claude, cursor, _) = install_links(base);
    let (pools, yields, borrow, rwa, check, week) = futures::join!(
        quick(app, "top_pools", args(&[("sortBy", json!("fees")), ("maxRisk", json!("B")), ("minTvlUsd", json!(1_000_000)), ("limit", json!(5))])),
        quick(app, "compare_yield", args(&[("token", json!("USDC")), ("kinds", json!(["lend", "vault"])), ("sortBy", json!("totalApy")), ("minTvlUsd", json!(10_000_000)), ("limit", json!(50))])),
        quick(app, "borrow_options", args(&[("collateral", json!("ETH")), ("borrow", json!("USDC")), ("minAvailableUsd", json!(100_000)), ("limit", json!(50))])),
        quick(app, "rwa_tokens", args(&[("query", json!("NVDA")), ("limit", json!(6))])),
        quick(app, "quick_token_check", args(&[("chain", json!("base")), ("token", json!(AERO))])),
        quick(app, "btb_rewards", Map::new()),
    );
    pg.tools.extend(["top_pools", "compare_yield", "borrow_options", "rwa_tokens", "quick_token_check", "btb_rewards"]);
    let list = |v: &Option<Value>, k: &str| v.as_ref().and_then(|v| v[k].as_array().cloned()).unwrap_or_default();
    let (pools, markets) = (list(&pools, "pools"), list(&yields, "markets"));
    let full = !pools.is_empty() && !markets.is_empty();
    let live = answers(&pools, &markets, &list(&borrow, "markets"), &rwa.unwrap_or(Value::Null), check.as_ref());
    let mut body = format!(
        r##"{STYLE}<style>{CUB}</style><section class="hq"><div class="hs"><div class="fx" aria-hidden="true">{}</div><h1>Find the best place<br>for your crypto.</h1>
<p class="hq-s">Live pools, yields and risk grades on 50+ chains. You keep your keys.</p>
<div class="hq-w"><div class="peek" aria-hidden="true"><span><b class="cub"></b></span></div><span class="say" aria-hidden="true">Go on, I am listening.</span><form class="hq-f" id="hqf" action="/ask"><input type="text" maxlength="1000" autocomplete="off" enterkeyhint="send" placeholder="A pool, a token, any wallet" aria-label="Your question"><button type="submit" aria-label="Ask"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5.5 11.5 12 5l6.5 6.5"/></svg></button></form></div></div>{}</section>"##,
        beside(), stage(&live)
    );
    body.push_str(&rewards_panel(week.as_ref()));
    // The same answer as an app gets it.
    let answer = pools.first().map(|p| format!("<pre>{{\n{}\n}}</pre>", ["pair", "chain", "fees24hUsd", "tvlUsd", "risk"].map(|k| format!("  \"{k}\": {}", esc(&p[k].to_string()))).join(",\n"))).unwrap_or_default();
    let address = |id: &str| format!(r#"<div class="hc-c hc-u"><span><small>Connector address</small><code class="mono" id="{id}">{}</code></span><button type="button" data-copy="{id}">Copy</button></div>"#, esc(base));
    let pane = |i: usize, text: &str, href: &str, go: &str, side: String| format!(r#"<div class="hc-p p{i}"><div><p>{text}</p><a class="tbp go" href="{}">{go}</a></div>{side}</div>"#, esc(href));
    body.push_str(&format!(
        r#"<section class="hc"><b class="cub" style="--n:1" aria-hidden="true"></b><h2>Take the bear with you. <i>The same answers in your AI and in your own app.</i></h2><fieldset class="hq-q k" aria-label="Where to use BTB">{}</fieldset>{}{}{}{}</section>"#,
        ["Claude", "ChatGPT", "Cursor", "Your code"].iter().enumerate().map(|(i, t)| format!(r#"<label class="tbp"><input type="radio" name="hc" id="c{i}"{}>{t}</label>"#, if i == 0 { " checked" } else { "" })).collect::<String>(),
        pane(0, "One click, then just ask. Works on the web, on your desktop and on your phone.", &claude, "Add to Claude", address("mcp")),
        pane(1, "Paste the address as a custom connector. The guide shows each step.", "/developers#chatgpt", "Open the guide", address("mcp2")),
        pane(2, "Install it in your editor, and let it read the chain while you build.", &cursor, "Add to Cursor", address("mcp3")),
        pane(3, "Plain JSON from any language. No key needed to try it.", "/try", "Try it live", format!(r#"<div class="hc-c"><pre>curl "{}/api/v1/pools?sortBy=fees&amp;maxRisk=B&amp;minTvlUsd=1000000&amp;limit=1"</pre>{answer}</div>"#, esc(base))),
    ));
    body.push_str(&r#"<section class="he"><h2>Free to start. <i>Your keys stay yours.</i></h2><p>120 calls a minute with a free key, then from $0.01 a call. The bear prepares transactions. Only you can sign them.</p><div><a class="tbp go" href="/account">Get a free key</a><a class="tbp" href="/pricing">See pricing</a></div><small>Data and risk grades, not financial advice.</small><p class="own"><a href="/nft">Get a bear of your own</a></p><div class="bears" aria-hidden="true">BEARS</div></section>"#.replace("BEARS", &(0..8).map(|n| format!(r#"<b class="cub" style="--n:{n}"></b>"#)).collect::<String>()));
    (pg.render(&body), full)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rewards panel says what the rules pay, and never shows an unread pot as zero.
    #[test]
    fn rewards_follow_the_rules() {
        let h = rewards_panel(Some(&json!({ "potBtb": "88599.16" })));
        for want in ["+100 XP", "The same as one swap", "+1,000 XP", "The same as 10 swaps", "+10,000 XP", "The most a wallet can get", "10 to 50 XP", "88,599 BTB", "10%"] {
            assert!(h.contains(want), "{want}: {h}");
        }
        assert_eq!(h.matches(" checked").count(), 1);
        assert!(!rewards_panel(None).contains("In the pot") && !rewards_panel(Some(&json!({ "potBtb": "0" }))).contains("In the pot"));
    }

    /// Each question shows its live answer, and one whose answer is missing is not asked.
    #[test]
    fn asks_only_what_it_can_answer() {
        let markets = [json!({ "protocol": "Aave V3", "chain": "base", "totalApyPct": 4.0, "tvlUsd": 1e6 }), json!({ "protocol": "Aave V3", "chain": "ethereum", "totalApyPct": 3.0 }), json!({ "protocol": "Fluid", "chain": "base", "totalApyPct": 2.0 })];
        let check = json!({ "checked": true, "symbol": "AERO", "verdict": "1 warning", "buyTaxPct": 0, "sellTaxPct": 0, "holders": 731081, "honeypot": false, "flags": ["owner can mint more"] });
        let list = answers(&[], &markets, &[], &json!({ "matched": 10, "tokens": [{ "symbol": "NVDAX", "issuer": "xStocks", "priceUsd": 134.75 }] }), Some(&check));
        assert_eq!(list.iter().map(|a| a.big.as_str()).collect::<Vec<_>>(), ["4%", "$134.75", "1 warning"]);
        let h = stage(&list);
        assert_eq!(h.matches(" checked").count(), 1);
        for want in ["<b>Aave V3</b>, Base", "one of 10 tokens", "731,081", "owner can mint more", "hq-n w"] {
            assert!(h.contains(want), "{want}");
        }
        assert_eq!(h.matches("Aave V3").count(), 1, "one market a protocol");
        assert!(answers(&[], &[], &[], &Value::Null, None).is_empty());
    }
}
