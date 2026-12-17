//! The Ask page: the shell is drawn at once. The script and styles are many small files under ui/, joined once here:
//! each script part shares one closure, so a part can use what the parts before it define.

use super::*;

/// Script parts in the order they need each other.
const JS_PARTS: [&str; 14] = [
    include_str!("ui/core.js"), include_str!("ui/markdown.js"), include_str!("ui/blocks.js"), include_str!("ui/charts.js"), include_str!("ui/plan.js"), include_str!("ui/approval.js"), include_str!("ui/thinking.js"),
    include_str!("ui/messages.js"), include_str!("ui/history.js"), include_str!("ui/share.js"), include_str!("ui/composer.js"), include_str!("ui/voice.js"), include_str!("ui/chat.js"), "",
];
const CSS_PARTS: [&str; 8] = [include_str!("ui/base.css"), include_str!("ui/composer.css"), include_str!("ui/charts.css"), include_str!("ui/cards.css"), include_str!("ui/thinking.css"), include_str!("ui/blocks.css"), include_str!("ui/share.css"), include_str!("ui/history.css")];

fn js() -> &'static str {
    static J: OnceLock<String> = OnceLock::new();
    J.get_or_init(|| format!("(function(){{var root=document.getElementById('ask');if(!root||root.dataset.init)return;root.dataset.init='1';\n{}\n}})();", JS_PARTS.join("\n")))
}

fn css() -> &'static str {
    static C: OnceLock<String> = OnceLock::new();
    C.get_or_init(|| CSS_PARTS.join("\n"))
}

fn svg(d: &str) -> String {
    format!(r#"<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{d}</svg>"#)
}

pub async fn page(State(_app): State<App>) -> Response {
    let mut pg = Page::new("Ask", "ask", None);
    pg.extra_js = Some(js());
    ok(pg.render(&markup(false)), "public, max-age=60")
}

/// The Ask script, for psxlens.com to serve the same chat.
pub fn script() -> &'static str {
    js()
}

/// The Ask markup. `psx` is the psxlens.com version: PSX suggestions and wording, no wallet chip.
pub fn markup(psx: bool) -> String {
    let sug = |icon: &str, title: &str, sub: &str, q: &str| {
        format!(r#"<button type="button" data-q="{}">{}<span><b>{}</b><small>{}</small></span></button>"#, esc(q), svg(icon), esc(title), esc(sub))
    };
    let suggestions = [
        sug(r#"<path d="M12 3s6 6.2 6 10.5a6 6 0 0 1-12 0C6 9.2 12 3 12 3z"/>"#, "Top USDC pool", "Best pool for $1,000 on Base", "Best pool for $1,000 of USDC on Base"),
        sug(r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>"#, "Check a token", "Safety, taxes & liquidity", "Is this token safe to buy?"),
        sug(r#"<path d="M3 7a2 2 0 0 1 2-2h13v4"/><path d="M3 7v11a2 2 0 0 0 2 2h14a1 1 0 0 0 1-1v-9a1 1 0 0 0-1-1H5a2 2 0 0 1-2-2"/>"#, "My positions", "What my LPs & loans earn", "What do my positions earn?"),
        sug(r#"<path d="M7 4 3 8l4 4"/><path d="M3 8h14"/><path d="m17 20 4-4-4-4"/><path d="M21 16H7"/>"#, "Swap or earn", "Best USDC route & yield", "Where can I earn the most on USDC?"),
    ].join("");
    let suggestions = if psx {
        [
            sug(r#"<path d="M3 3v18h18"/><path d="m7 15 4-4 3 3 5-6"/>"#, "Today's market", "Why the KSE-100 moved", "How did the PSX do today and why?"),
            sug(r#"<path d="M12 3v18M17 7H9.5a3.5 3.5 0 0 0 0 7h5a3.5 3.5 0 0 1 0 7H6"/>"#, "Dividend shares", "Steady payers, explained", "Which PSX companies pay steady dividends?"),
            sug(r#"<path d="M4 7h16M4 12h16M4 17h10"/>"#, "Compare banks", "MEBL, HBL and UBL side by side", "Compare MEBL, HBL and UBL on dividends and P/E"),
            sug(r#"<circle cx="12" cy="12" r="9"/><path d="M12 8v4l3 2"/>"#, "New to the PSX", "How to start investing", "I am new. How do I start investing in the PSX?"),
        ].join("")
    } else {
        suggestions
    };
    let mic20 = svg(r#"<rect x="9" y="3" width="6" height="12" rx="3"/><path d="M5 11a7 7 0 0 0 14 0"/><path d="M12 18v3"/>"#).replace(r#"width="18" height="18""#, r#"width="22" height="22""#);
    let send = svg(r#"<path d="M12 19V5"/><path d="m5 12 7-7 7 7"/>"#);
    let mic = svg(r#"<rect x="9" y="3" width="6" height="12" rx="3"/><path d="M5 11a7 7 0 0 0 14 0"/><path d="M12 18v3"/>"#);
    let body = format!(
        r#"<style>{}</style><aside class="aside" id="ask-side" aria-label="Your chats"><div class="ash"><b>Chats</b><button type="button" id="side-new">New chat</button></div><div class="asl" id="side-list"></div></aside><div class="ask home" id="ask"><div class="top"><button type="button" class="exit" id="ask-exit" aria-label="Back"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m15 18-6-6 6-6"/></svg>Back</button><div class="acts"><button type="button" id="ask-new">New</button><button type="button" id="ask-hist-btn" hidden>History</button><button type="button" id="ask-share-btn" hidden><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12"/><path d="m7 8 5-5 5 5"/><path d="M5 14v5a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-5"/></svg>Share</button></div></div>
<div class="abody" id="ask-body"><div class="hero"><h1>What do you want to do?</h1><p>Pools, swaps, tokens and your positions, with live data.</p><div class="sug" id="ask-sug">{suggestions}</div></div>
<div class="msgs" id="ask-msgs"></div></div>
<div class="inp"><form class="comp" id="ask-form"><textarea id="ask-in" rows="1" aria-label="Ask a question" placeholder="Ask about pools, swaps, tokens" autocomplete="off"></textarea>
<div class="ctl"><button type="button" class="cplus" id="ask-plus" aria-label="More" aria-haspopup="menu">+</button>
<div class="cmenu" id="ask-menu" hidden role="menu"><button type="button" data-a="new">New chat</button><button type="button" data-a="hist" hidden>History</button><button type="button" data-a="share" hidden>Share chat</button><button type="button" data-a="wallet">Connect a wallet</button></div>
<button type="button" class="chip" id="chip-plan" aria-pressed="false" title="Show a plan first for bigger jobs">{}<span>Plan</span></button>
<button type="button" class="chip on" id="chip-wallet" aria-pressed="true" title="Let the agent use your connected wallet">{}<span>My wallet</span></button>
<input type="hidden" id="ask-model" value=""><button type="button" class="mdl" id="ask-mdl-btn" aria-haspopup="listbox" aria-expanded="false">{}<span id="ask-mdl-lbl">Auto</span><svg class="chev" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg></button><div class="mmenu" id="ask-mdl-menu" hidden role="listbox" aria-label="Model"></div><span class="sp"></span>
<span class="ring" id="ask-ring" title="How much of the model's memory this chat has used"><svg width="22" height="22" viewBox="0 0 22 22" aria-hidden="true"><circle class="b" cx="11" cy="11" r="8"/><circle class="v" cx="11" cy="11" r="8"/></svg><b>0%</b></span>
<button type="button" class="cmic" id="ask-mic" aria-label="Dictate">{mic}</button><button type="submit" class="csend" id="ask-go" aria-label="Send"></button></div><div class="vbar" id="ask-vbar" hidden><button type="button" class="vmic" id="vox-stop" aria-label="Stop listening">{mic20}</button><div class="vtxt"><b>Listening...</b><span id="vox-time">0:00</span></div><div class="vwave" id="vox-wave"><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i></div><button type="button" class="vx" id="vox-cancel" aria-label="Cancel">&times;</button><button type="button" class="vsend" id="vox-send" aria-label="Send">{send}</button></div></form></div>
<div class="note3" id="ask-note"></div></div>
<div class="shs" id="ask-share" hidden><div class="shp"><div class="shh"><b>Share chat</b><button type="button" id="share-x" aria-label="Close">&times;</button></div><div class="shsub" id="share-title"></div>
<div class="seg" id="share-seg"><button type="button" data-m="me" class="on">Only me</button><button type="button" data-m="all">Anyone</button></div><div class="shnote" id="share-note">Only you can open this chat.</div>
<div class="shlink" id="share-link" hidden><span id="share-url"></span><button type="button" id="share-copy">Copy</button></div>
<div class="shrow" id="share-exp" hidden><span>Link expires</span><select id="share-days" aria-label="Share link expiry"><option value="1">1 day</option><option value="7" selected>7 days</option><option value="30">30 days</option><option value="0">Never</option></select></div>
<div class="shprev"><div class="shk">Preview</div><div id="share-prev"></div></div><div class="shfoot">Anyone with the link can read the questions, answers, charts and previews in this chat. Do not share chats with private details.</div></div></div>
<div class="hist" id="ask-hist" hidden><div class="hp"><div class="hh"><b>Your chats</b><button type="button" id="ask-hist-x" class="btn">Close</button></div><div class="hl" id="ask-hl"></div><div class="hf"><span id="ask-hnote"></span><button type="button" id="ask-del-all">Delete all</button></div></div></div>"#,
        css(),
        svg(r#"<path d="M9 6h11"/><path d="M9 12h11"/><path d="M9 18h11"/><path d="m3 6 1.5 1.5L7 5"/><path d="m3 12 1.5 1.5L7 11"/><path d="m3 18 1.5 1.5L7 17"/>"#),
        svg(r#"<path d="M3 7a2 2 0 0 1 2-2h13v4"/><path d="M3 7v11a2 2 0 0 0 2 2h14a1 1 0 0 0 1-1v-9a1 1 0 0 0-1-1H5a2 2 0 0 1-2-2"/><circle cx="16" cy="14" r="1"/>"#),
        svg(r#"<path d="M21 8 12 3 3 8v8l9 5 9-5z"/><path d="m3 8 9 5 9-5"/><path d="M12 13v8"/>"#),
    );
    if psx {
        body.replace("<h1>What do you want to do?</h1><p>Pools, swaps, tokens and your positions, with live data.</p>", "<h1>Ask about the PSX</h1><p>Prices, dividends, companies and the market, with live PSX Lens data.</p>")
            .replace(r#"placeholder="Ask about pools, swaps, tokens""#, r#"placeholder="Ask about a stock, dividends, the market""#)
            .replace(r#"class="chip on" id="chip-wallet" aria-pressed="true""#, r#"class="chip" id="chip-wallet" aria-pressed="false" hidden"#)
            .replace(r#"class="chip" id="chip-plan" aria-pressed="false""#, r#"class="chip" id="chip-plan" aria-pressed="false" hidden"#)
    } else {
        body
    }
}

const SHARED_JS: [&str; 8] = [
    include_str!("ui/core.js"), include_str!("ui/markdown.js"), include_str!("ui/blocks.js"), include_str!("ui/charts.js"), include_str!("ui/plan.js"), include_str!("ui/thinking.js"),
    // The public view has no composer, no wallet and no approval cards: these stand in for what messages.js expects.
    "var models=[];function ring(){}function approvalEl(){return document.createElement('span')}function setHome(){}", include_str!("ui/messages.js"),
];

fn shared_js(id: &str) -> &'static str {
    // The id only picks the data address: it is checked by the server, and kept out of the script text.
    let _ = id;
    static J: OnceLock<String> = OnceLock::new();
    J.get_or_init(|| format!("(function(){{var root=document.getElementById('ask');if(!root||root.dataset.init)return;root.dataset.init='1';\n{}\nvar sid=root.dataset.sid;fetch('/ask/s/'+encodeURIComponent(sid)+'/data',{{cache:'no-store'}}).then(function(r){{return r.json().then(function(j){{return {{ok:r.ok,j:j}}}})}}).then(function(x){{if(!x.ok){{$('ask-msgs').innerHTML='<div class=\"m a\">'+esc(x.j.error||'This chat is not available.')+'</div>';return}}document.title=x.j.title+' | BTB Finance';$('shared-title').textContent=x.j.title;show(x.j.messages)}}).catch(function(){{$('ask-msgs').innerHTML='<div class=\"m a\">Could not load this chat.</div>'}});\n}})();", SHARED_JS.join("\n")))
}

/// `/ask/s/{id}`: a shared chat, read only. The page is the same for every id; the script fetches the chat and the server decides.
pub async fn shared_page(Path(id): Path<String>) -> Response {
    let mut pg = Page::new("Shared chat", "ask", None);
    pg.noindex = true;
    pg.extra_js = Some(shared_js(&id));
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect();
    let body = format!(
        r#"<style>{}</style><div class="ask shared" id="ask" data-sid="{safe}"><div class="top"><b id="shared-title">Shared chat</b><div class="acts"><a class="btn go" href="/ask" style="height:36px;padding:0 16px">Open Ask</a></div></div>
<div class="abody"><div class="msgs" id="ask-msgs"></div></div><div class="note3">A shared chat. Anyone with the link can read it.</div></div>"#,
        css()
    );
    ok(pg.render(&body), "no-store")
}
