//! `/simulate`: the LP range simulator, drawn from `/api/v1/pools/range-sim` and `/api/v1/pools`.

use super::*;

const STYLE: &str = r#"<style>
.sn{max-width:860px;margin:0 auto;padding:14px 0 48px}
.sn h1{font-size:var(--t-title2);font-weight:600;letter-spacing:var(--tight);margin:0 0 6px}
.sn .sub{color:var(--soft);font-size:var(--t-sub);margin:0 0 18px;line-height:1.5}
.sn-box{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px;display:grid;gap:12px;margin-bottom:18px}
.sn-row{display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end}
.sn-row label{display:flex;flex-direction:column;gap:4px;font-size:var(--t-foot);color:var(--mute);flex:1 1 140px}
.sn-row input,.sn-row select{height:40px;padding:0 12px;border-radius:10px;border:1px solid var(--line2);background:var(--card2);color:var(--text);font:inherit;font-size:var(--t-sub)}
.sn-row label{min-width:0}.sn-row .tbf,.sn-row .tbp{width:100%;max-width:none}@media (min-width:821px){.sn-row label:nth-of-type(1){flex:1 1 130px}.sn-row label:nth-of-type(2){flex:3 1 330px!important}.sn-row label:nth-of-type(3),.sn-row label:nth-of-type(4){flex:0 1 92px!important}}
.sn-kpis{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:10px;margin-bottom:18px}
.sn-kpi{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:12px 14px}
.sn-kpi .k{font-size:var(--t-cap);text-transform:none;letter-spacing:0;color:var(--mute)}
.sn-kpi .v{font-size:var(--t-title3);font-weight:600;margin-top:4px;font-family:var(--font);font-variant-numeric:tabular-nums}
.sn-tbl{overflow:auto;background:var(--card);border:1px solid var(--line);border-radius:14px}
.sn-tbl table{width:100%;border-collapse:collapse;font-size:var(--t-sub)}
.sn-tbl th,.sn-tbl td{padding:10px 12px;text-align:left;border-bottom:1px solid var(--line)}
.sn-tbl th{font-size:var(--t-cap);text-transform:none;letter-spacing:0;color:var(--mute);background:var(--card2)}
.sn-tbl tr:last-child td{border-bottom:0}
.sn-tbl td.n,.sn-tbl th.n{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums}
.sn-msg{font-size:var(--t-sub);color:var(--soft);margin:8px 0}
.sn-msg.err{color:var(--red)}
@media (max-width:640px){.sn-row{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr)}.sn-row>:is(.btn,.sn-acts,label[style*="2 1"]){grid-column:1/-1}.sn-row .btn{height:44px!important}.sn-row>label:first-child{grid-column:1/-1}.sn-row input{height:44px;width:100%}.sn-tbl th,.sn-tbl td{padding:12px 6px}.sn-tbl :is(th,td):first-child{padding-left:12px}.sn-tbl :is(th,td):last-child{padding-right:12px}.sn-tbl th{text-transform:none;letter-spacing:0}}
.sn-acts{display:flex;gap:8px;flex-wrap:wrap}
</style>"#;

const SIM_JS: &str = r##"(function(){
var $=function(id){return document.getElementById(id)};
var esc=function(v){return String(v==null?'':v).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;')};
var usd=function(x){var n=Number(x);return isFinite(n)?(n<0?'-':'')+'$'+Math.abs(n).toLocaleString('en-US',{maximumFractionDigits:2}):'n/a'};
var pct=function(x){var n=Number(x);return isFinite(n)?n.toFixed(1)+'%':'n/a'};
var sel=$('sim-pool'),amt=$('sim-amt'),days=$('sim-days'),out=$('sim-out'),msg=$('sim-msg'),ch=$('sim-chain');
function loadPools(){
  var c=ch.value;sel.innerHTML='<option>Loading pools...</option>';
  fetch('/api/v1/pools?chain='+encodeURIComponent(c)+'&limit=30').then(function(r){return r.json()}).then(function(d){
    var ps=d.pools||[];
    sel.innerHTML=ps.map(function(p){return '<option value="'+esc(p.key)+'">'+esc(p.pair)+' · '+esc(p.dex)+' ('+pct(p.aprPct)+' APR)</option>'}).join('');
    var qp=new URLSearchParams(location.search).get('pool');
    if(qp&&ps.some(function(p){return p.key===qp}))sel.value=qp;
    if(ps.length)run();
  }).catch(function(){sel.innerHTML='<option value="">Failed to load pools</option>'});
}
function run(){
  var pool=sel.value;if(!pool)return;
  msg.className='sn-msg';msg.textContent='Simulating...';
  var u='/api/v1/pools/range-sim?pool='+encodeURIComponent(pool)+'&amountUsd='+encodeURIComponent(amt.value||'1000')+'&days='+encodeURIComponent(days.value||'30');
  fetch(u).then(function(r){return r.json().then(function(j){return {ok:r.ok,j:j}})}).then(function(res){
    if(!res.ok){msg.className='sn-msg err';msg.textContent=(res.j.error&&res.j.error.message)||res.j.error||'Simulation failed';out.innerHTML='';return}
    var d=res.j,rows=d.ranges||[];
    if(/(?:^|; )btb_wallet=0x/.test(document.cookie))fetch('/simulate/xp',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({chain:ch.value})}).catch(function(){});
    msg.textContent=(d.pair||pool)+' on '+(d.chain||'')+', '+usd(d.amountUsd)+' for '+d.days+' days. IL is at a typical price move for that time.';
    if(!rows.length){out.innerHTML='';msg.textContent='No simulation for this pool yet.';return}
    var h='<table><thead><tr><th>Range</th><th class="n">Fee APR</th><th class="n">In range</th><th class="n">Fees</th><th class="n sn-il">IL</th><th class="n">Net vs hold</th></tr></thead><tbody>';
    rows.forEach(function(r){
      h+='<tr><td><b>'+esc(r.range)+'</b></td><td class="n">'+pct(r.feeAprPct)+'</td><td class="n">'+pct(r.timeInRangePct)+'</td><td class="n">'+usd(r.feesUsd)+'</td><td class="n sn-il">'+pct(r.impermanentLossAtTypicalMovePct)+'</td><td class="n"><b>'+usd(r.netVsHoldUsd)+'</b></td></tr>';
    });
    h+='</tbody></table>';
    out.innerHTML=h;
  }).catch(function(e){msg.className='sn-msg err';msg.textContent=String(e)});
}
ch.addEventListener('change',loadPools);
$('sim-go').addEventListener('click',run);
loadPools();
})();"##;

/// `GET /simulate`: thin UI over `/api/v1/pools/range-sim` (MCP tool `lp_range_sim`).
pub async fn simulate_page() -> Response {
    let mut pg = Page::new("LP Range Simulator", "pools", None);
    pg.desc = Some("Free Uniswap V3/V4, Aerodrome, and PancakeSwap concentrated liquidity range simulator powered by the BTB Finance lp_range_sim API & MCP tool.");
    pg.canonical = Some("/simulate");
    pg.extra_js = Some(SIM_JS);
    let body = format!(
        r#"{STYLE}<div class="sn">
<h1>LP Range Simulator</h1>
<p class="sub">Compare concentrated LP range widths (±2% to full range) with real pool fees, time in range and impermanent loss.</p>
<div class="sn-box">
<div class="sn-row">
<label>Chain<select id="sim-chain"><option value="base">Base</option><option value="ethereum">Ethereum</option><option value="arbitrum">Arbitrum</option><option value="bnb">BNB Chain</option><option value="robinhood">Robinhood Chain</option><option value="optimism">Optimism</option><option value="polygon">Polygon</option></select></label>
<label style="flex:2 1 260px">Pool<select id="sim-pool"></select></label>
<label style="flex:0 1 120px">Deposit ($)<input id="sim-amt" type="number" min="10" value="1000"></label>
<label style="flex:0 1 110px">Days<select id="sim-days"><option value="7">7d</option><option value="30" selected>30d</option><option value="90">90d</option><option value="365">365d</option></select></label>
<button type="button" class="btn go" id="sim-go" style="height:40px">Simulate</button>
</div>
</div>
<div id="sim-msg" class="sn-msg"></div>
<div id="sim-out" class="sn-tbl"></div>
</div>"#
    );
    ok(pg.render(&body), "public, max-age=300")
}

/// `POST /simulate/xp`: Simulate XP for the connected wallet (src/rewards.rs decides; the page cannot name an amount).
pub async fn simulate_xp(State(app): State<App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some(w) = cookie_wallet(&h).filter(|w| is_evm(w)) else {
        return (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "Connect an EVM wallet first." }))).into_response();
    };
    let chain = v["chain"].as_str().and_then(crate::lite::rpc_chain_id).unwrap_or(0);
    match crate::rewards::simulate_xp(&app, &w, chain).await {
        Ok(r) => axum::Json(r).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({ "error": e }))).into_response(),
    }
}
