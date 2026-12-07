//! The Ask page (`/ask`): the BTB Agent chat. A person writes what they want in plain English and a language model picks
//! from the same tools the BTB connector gives outside agents, then answers in a few lines with buttons.
//!
//! The models come from OpenRouter. Every model on its free list that can call tools is offered; if one is busy or
//! rate limited the next one answers. The model never signs anything: actions end in a sign link, where the person
//! confirms in their own wallet. Needs OPENROUTER_API_KEY (a Flux setting, or `openrouter:...` inside BTB_KEYS).

use super::*;
use super::ask_store;
use bytes::Bytes;
use std::sync::{Mutex, OnceLock};

const OPENROUTER: &str = "https://openrouter.ai/api/v1";

/// The OpenRouter address; OPENROUTER_BASE points tests at a local stand-in.
fn base() -> String {
    std::env::var("OPENROUTER_BASE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| OPENROUTER.to_string())
}
/// OpenRouter's own router over its free models: used first when it is listed.
const AUTO_FREE: &str = "openrouter/free";
/// Tools the model never sees (deposits have their own page with a range picker).
const HIDDEN: &[&str] = &["build_add_liquidity"];
const BTB_ETH: &str = "0x88888888c90cd71b35830dabfd24743dbc135b51";

/// What the person sees while each tool runs, and after, above the answer.
fn step_label(tool: &str) -> String {
    match tool {
        "top_pools" => "Ranked top pools", "search_pools" => "Searched pools", "pool_details" => "Read pool details",
        "compare_pools" => "Compared pools", "best_pools_for" => "Matched pools to your amount", "chain_summary" => "Summarised chains",
        "estimate_lp_earnings" => "Estimated earnings", "token_safety" => "Checked token safety", "lp_plan" => "Built an LP plan",
        "add_liquidity_link" => "Prepared the deposit", "wallet_positions" => "Read your positions", "auto_manage_status" => "Checked auto-management",
        "get_abi" => "Read the contract", "read_contract" => "Called the contract", "list_protocols" => "Searched protocols",
        "get_protocol" => "Read the protocol", "find_token" => "Looked up the token", "quote_swap" => "Got a live quote",
        "build_tx" => "Built a transaction", "build_swap" => "Built the swap", "build_bridge" => "Built the bridge",
        "bridge_status" => "Checked the bridge", "build_lend" => "Built the deposit", "build_withdraw" => "Built the withdrawal",
        "build_vault_deposit" => "Built the vault deposit", "build_vault_withdraw" => "Built the withdrawal", "sign_status" => "Checked what you signed",
        "compare_yield" => "Compared yields", "lending_rates" => "Checked lending rates", "staking_rates" => "Checked staking rates",
        "quick_token_check" => "Checked the token", "wallet_tokens" => "Checked your tokens", "wallet_overview" => "Read your wallet",
        "wallet_portfolio" => "Read your protocols", "tx_status" => "Checked the transaction", "token_price" => "Read the price",
        "pool_price" => "Read the pool price", "aero_allocate" => "Ranked Aerodrome gauges",
        other => return other.replace('_', " "),
    }.to_string()
}

fn system_prompt(wallet: Option<&str>) -> String {
    let w = match wallet {
        Some(w) => format!("The person's connected wallet is {w}. Use it for anything about \"my\" positions, wallet or holdings."),
        None => "No wallet is connected. For questions about their own positions, ask them to connect a wallet (the Connect button at the top) or to paste an address.".into(),
    };
    let build = if wallet.is_some() {
        "SWAPS, DEPOSITS, LENDING, BRIDGES: when the person wants one, find_token for each token that is not ETH, then call the matching build tool (build_swap, build_lend, build_vault_deposit, build_bridge, build_tx). Each build tool returns a signLink. End your answer with it as a button on its own line: [Sign now](the signLink exactly). Never paste calldata. Never assume the chain: use wallet_tokens to see where a token is held. \"Sell all my X\" means build_swap with amount \"max\"."
    } else {
        "No wallet is connected, so you cannot build transactions. Say so and ask them to connect a wallet first."
    };
    [
        "You are the BTB Agent inside btb.finance, a DeFi app for liquidity pools, swaps and positions across many chains. People type what they want in plain English; you work it out with your tools.".to_string(),
        "Identity: you are the BTB Agent, built by BTB Finance. Never name an AI company or model. Only help with DeFi and the BTB app; politely decline anything else.".into(),
        "Tools are the source of truth. Never invent a pool, APR, price, address or number: call a tool first. Never do your own price or USD arithmetic: quote the numbers the tools return.".into(),
        w, String::new(),
        "ANSWER STYLE: plain English, short. Lead with the answer in one or two sentences, then at most five short lines of detail (use \"- \" bullets for lists of pools or facts, with the key numbers). No headings, no tables, no dashes as punctuation, no emojis.".into(),
        String::new(),
        "BUTTONS: end with one to three action buttons, each on its own line, written exactly as a markdown link: [Label](URL). Labels are 1 to 4 words. Use only these links:".into(),
        "- a pool: the exact link a tool returned, or https://btb.finance/pools/<chain>/<id>/add from a pool key \"chain:id\" a tool returned (the Add liquidity page). Never write a pool key yourself.".into(),
        "- a swap: https://btb.finance/swap?chain=<chainId>&from=<symbol>&to=<symbol>&amount=<amount, optional>. Chain ids: Ethereum 1, Base 8453, BNB Chain 56, Arbitrum 42161, Optimism 10, Polygon 137, Unichain 130, Robinhood Chain 4663.".into(),
        "- pages: https://btb.finance/pools (all pools), /portfolio (their tokens and positions), /earn (yields), /scan?token=<name or address> (check a token), /allocate (Aerodrome gauges), /swap/bridge (move tokens across chains), /mine (BTB weekly payout).".into(),
        build.into(),
        "BTB facts you may state: the app is free to use. Every Friday the BTB payout is shared with everyone who earned points that week. The BTB token on Ethereum is 0x88888888c90CD71B35830daBFD24743DbC135B51. To buy BTB: https://btb.finance/swap?chain=1&from=ETH&to=BTB".into(),
        "Say BTB for the token everywhere. Contact is by email only: hello@btb.finance.".into(),
    ].join("\n")
}

// ---- the model list ----

#[derive(Clone)]
struct Model {
    id: String,
    name: String,
    ctx: i64,
}

fn models_cache() -> &'static Mutex<(std::time::Instant, Vec<Model>)> {
    static C: OnceLock<Mutex<(std::time::Instant, Vec<Model>)>> = OnceLock::new();
    C.get_or_init(|| Mutex::new((std::time::Instant::now() - std::time::Duration::from_secs(86_400), Vec::new())))
}

/// The free models that can call tools, from OpenRouter, kept for an hour. Larger context first.
async fn free_models(app: &App) -> Vec<Model> {
    {
        let c = models_cache().lock().unwrap();
        if c.0.elapsed().as_secs() < 3600 && !c.1.is_empty() {
            return c.1.clone();
        }
    }
    let fetched: Option<Vec<Model>> = async {
        let v: Value = app.http.get(format!("{}/models", base())).timeout(std::time::Duration::from_secs(15)).send().await.ok()?.json().await.ok()?;
        let mut out: Vec<Model> = v["data"].as_array()?.iter().filter_map(|m| {
            let id = m["id"].as_str()?;
            let free = id.ends_with(":free") || id == AUTO_FREE || (m["pricing"]["prompt"].as_str() == Some("0") && m["pricing"]["completion"].as_str() == Some("0"));
            let tools = m["supported_parameters"].as_array().map(|p| p.iter().any(|x| x == "tools")).unwrap_or(false);
            let text_out = m["architecture"]["output_modalities"].as_array().map(|o| o.iter().any(|x| x == "text")).unwrap_or(true);
            ((free && tools && text_out) || id == AUTO_FREE).then(|| Model { id: id.to_string(), name: m["name"].as_str().unwrap_or(id).to_string(), ctx: m["context_length"].as_i64().unwrap_or(0) })
        }).collect();
        out.sort_by(|a, b| (b.id == AUTO_FREE).cmp(&(a.id == AUTO_FREE)).then(b.ctx.cmp(&a.ctx)).then(a.name.cmp(&b.name)));
        out.dedup_by(|a, b| a.id == b.id);
        Some(out)
    }.await;
    match fetched {
        Some(list) if !list.is_empty() => {
            *models_cache().lock().unwrap() = (std::time::Instant::now(), list.clone());
            list
        }
        _ => {
            let c = models_cache().lock().unwrap();
            if c.1.is_empty() { vec![Model { id: AUTO_FREE.into(), name: "Auto (best free)".into(), ctx: 0 }] } else { c.1.clone() }
        }
    }
}

pub async fn models(State(app): State<App>) -> Response {
    let list = free_models(&app).await;
    let configured = crate::keys::get("OPENROUTER_API_KEY").is_some();
    let rows: Vec<Value> = list.iter().map(|m| json!({ "id": m.id, "name": if m.id == AUTO_FREE { "Auto (best free)".to_string() } else { m.name.clone() }, "ctx": m.ctx })).collect();
    ([("content-type", "application/json"), ("cache-control", "no-store")], json!({ "models": rows, "default": rows.first().map(|m| m["id"].clone()), "configured": configured }).to_string()).into_response()
}

// ---- limits ----

/// Per address: 8 questions a minute and 80 a day. Every question runs a language model.
fn allow(ip: &str) -> Result<(), &'static str> {
    static HITS: OnceLock<Mutex<HashMap<String, Vec<i64>>>> = OnceLock::new();
    let now = chrono::Utc::now().timestamp();
    let mut m = HITS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if m.len() > 20_000 {
        m.retain(|_, v| v.last().is_some_and(|t| now - t < 86_400));
    }
    let v = m.entry(ip.to_string()).or_default();
    v.retain(|t| now - t < 86_400);
    if v.iter().filter(|t| now - **t < 60).count() >= 8 {
        return Err("That is a lot of questions in a minute. Wait a moment and ask again.");
    }
    if v.len() >= 80 {
        return Err("You have reached today's limit of questions. Try again tomorrow.");
    }
    v.push(now);
    Ok(())
}

fn client_ip(h: &HeaderMap) -> String {
    let g = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(|s| s.split(',').next().unwrap_or("").trim().to_string()).filter(|s| !s.is_empty());
    g("cf-connecting-ip").or_else(|| g("x-forwarded-for")).unwrap_or_else(|| "unknown".into())
}

// ---- the agent ----

/// The tools the model may call: the same catalog the connector serves, minus hidden ones; build tools only with a wallet,
/// and always for the connected wallet (the wallet argument is not offered).
fn to_model_tools(defs: Vec<Value>, wallet: bool) -> Vec<Value> {
    defs.into_iter().filter_map(|t| {
        let name = t["name"].as_str()?.to_string();
        if HIDDEN.contains(&name.as_str()) || (name.starts_with("build_") && !wallet) {
            return None;
        }
        let mut params = t["inputSchema"].clone();
        if let Some(o) = params.as_object_mut() {
            o.remove("$schema");
            if name.starts_with("build_") {
                if let Some(p) = o.get_mut("properties").and_then(|p| p.as_object_mut()) {
                    p.remove("wallet");
                    p.remove("recipient");
                }
                if let Some(r) = o.get_mut("required").and_then(|r| r.as_array_mut()) {
                    r.retain(|x| x != "wallet");
                }
            }
        }
        let desc: String = t["description"].as_str().or(t["title"].as_str()).unwrap_or(&name).chars().take(900).collect();
        Some(json!({ "type": "function", "function": { "name": name, "description": desc, "parameters": params } }))
    }).collect()
}

/// Tool results still carry the old app's pool links (`/discover/<chain>/<pair>?id=<id>`); the new site's pool page is
/// `/pools/<chain>/<id>`. Rewritten before the model sees them and again in its answer.
fn new_links(text: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"https://btb\.finance/discover/([A-Za-z0-9_-]+)/[^?\s\x22)]*\?id=([^\s\x22&)]+)").unwrap());
    re.replace_all(text, "https://btb.finance/pools/$1/$2").to_string()
}

/// The same catalog the MCP server lists: the tools built into this service plus the ones the upstream connector serves.
async fn model_tools(app: &App, wallet: bool) -> Vec<Value> {
    let mut defs = tools::definitions();
    defs.extend(crate::upstream_tools(app).await.into_iter().filter(|t| !tools::has(t["name"].as_str().unwrap_or(""))));
    to_model_tools(defs, wallet)
}

fn is_addr(v: &str) -> bool {
    v.len() == 42 && v.starts_with("0x") && v[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Checks a model cannot talk its way past: an address it passes to a build tool must have come from a tool result.
fn guard_build(name: &str, args: &Map<String, Value>, seen: &str) -> Result<(), String> {
    let known = |a: &str| a.eq_ignore_ascii_case(BTB_ETH) || seen.contains(&a.to_lowercase());
    let mut addrs: Vec<String> = Vec::new();
    for k in ["address", "tokenIn", "tokenOut", "token", "vault", "pool"] {
        if let Some(v) = args.get(k).and_then(|v| v.as_str()) {
            if is_addr(v) {
                addrs.push(v.to_string());
            }
        }
    }
    if let Some(a) = addrs.iter().find(|a| !known(a)) {
        return Err(format!("Error: the address {a} did not come from a tool. Look it up first (find_token, get_protocol, compare_yield), then build again."));
    }
    if name == "build_tx" {
        let f = args.get("function").and_then(|v| v.as_str()).unwrap_or("");
        if f.to_lowercase().starts_with("approve") || f.to_lowercase().starts_with("increaseallowance") {
            let huge = args.get("args").and_then(|a| a.as_array()).map(|a| a.iter().any(|x| {
                let s = x.as_str().map(String::from).unwrap_or_else(|| x.to_string());
                s.len() > 70 || (s.len() >= 60 && s.chars().all(|c| c.is_ascii_digit()) && s.starts_with(['1', '2', '3', '4', '5', '6', '7', '8', '9']) && s.len() > 75)
            })).unwrap_or(false);
            if huge {
                return Err("Error: unlimited approvals are not allowed. Approve the exact amount in base units.".into());
            }
        }
    }
    Ok(())
}

enum Ev {
    Step(String),
    Done { reply: String, steps: Vec<String>, model: String },
    Fail(String),
}

async fn chat_once(app: &App, key: &str, model: &str, messages: &[Value], tools: Option<&[Value]>, timeout: u64) -> Result<Value, String> {
    let mut body = json!({ "model": model, "messages": messages, "max_tokens": 1200, "temperature": 0.3 });
    if let Some(t) = tools {
        body["tools"] = json!(t);
        body["tool_choice"] = json!("auto");
    }
    let res = app.http.post(format!("{}/chat/completions", base()))
        .bearer_auth(key).header("HTTP-Referer", "https://btb.finance").header("X-Title", "BTB Finance")
        .timeout(std::time::Duration::from_secs(timeout)).json(&body).send().await.map_err(|e| format!("could not reach the model ({e})"))?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if !status.is_success() || v.get("error").is_some() {
        let m = v["error"]["message"].as_str().unwrap_or("").to_string();
        return Err(format!("{}{}", status.as_u16(), if m.is_empty() { String::new() } else { format!(" {m}") }));
    }
    let msg = v["choices"][0]["message"].clone();
    if msg.is_null() {
        return Err("empty answer".into());
    }
    Ok(msg)
}

async fn run(app: App, message: String, history: Vec<Value>, wallet: Option<String>, wanted: String, tx: tokio::sync::mpsc::UnboundedSender<Ev>) {
    let Some(key) = crate::keys::get("OPENROUTER_API_KEY") else {
        let _ = tx.send(Ev::Fail("The agent is not configured on this server yet.".into()));
        return;
    };
    let started = std::time::Instant::now();
    let left = || 50_i64 - started.elapsed().as_secs() as i64;
    let list = free_models(&app).await;
    // The chosen model first, then the others as fallbacks.
    let mut order: Vec<String> = Vec::new();
    if list.iter().any(|m| m.id == wanted) {
        order.push(wanted.clone());
    }
    order.extend(list.iter().map(|m| m.id.clone()).filter(|id| *id != wanted).take(5));
    let tools = model_tools(&app, wallet.is_some()).await;
    let offered: std::collections::HashSet<String> = tools.iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect();
    let mut messages: Vec<Value> = vec![json!({ "role": "system", "content": system_prompt(wallet.as_deref()) })];
    messages.extend(history);
    messages.push(json!({ "role": "user", "content": message }));
    let mut steps: Vec<String> = Vec::new();
    let mut sign_links: Vec<String> = Vec::new();
    let mut reply = String::new();
    let mut used = String::new();
    let mut last_err = String::new();
    let mut model_ix = 0usize;
    'rounds: for round in 0..5 {
        let final_round = round == 4 || left() < 12;
        // Ask the current model; if it fails, move down the list.
        let msg = loop {
            let Some(model) = order.get(model_ix) else {
                // The visitor gets a plain message; the real reason (a rejected key, a privacy setting, no credit) goes to the log.
                tracing::warn!("ask: every model failed, last error: {}", last_err.chars().take(400).collect::<String>());
                let _ = tx.send(Ev::Fail(if last_err.starts_with("429") || last_err.contains("rate") { "The free models are busy right now. Try again in a minute.".into() } else { "The agent could not answer just now. Try again in a little while.".into() }));
                return;
            };
            if left() < 4 {
                break 'rounds;
            }
            match chat_once(&app, &key, model, &messages, if final_round { None } else { Some(&tools) }, left().clamp(4, 40) as u64).await {
                Ok(m) => {
                    used = model.clone();
                    break m;
                }
                Err(e) => {
                    last_err = e;
                    model_ix += 1;
                }
            }
        };
        let calls: Vec<Value> = msg["tool_calls"].as_array().cloned().unwrap_or_default().into_iter().take(5).collect();
        if calls.is_empty() || final_round {
            reply = msg["content"].as_str().unwrap_or("").to_string();
            break;
        }
        messages.push(json!({ "role": "assistant", "content": msg["content"].as_str().unwrap_or(""), "tool_calls": calls }));
        let seen = messages.iter().filter(|m| m["role"] == "tool" || m["role"] == "assistant").map(|m| m["content"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(" ").to_lowercase();
        for c in &calls {
            let name = c["function"]["name"].as_str().unwrap_or("").to_string();
            let mut args: Map<String, Value> = serde_json::from_str(c["function"]["arguments"].as_str().unwrap_or("{}")).ok().and_then(|v: Value| v.as_object().cloned()).unwrap_or_default();
            let label = step_label(&name);
            if !steps.contains(&label) {
                steps.push(label.clone());
                let _ = tx.send(Ev::Step(label));
            }
            let out: String = if HIDDEN.contains(&name.as_str()) {
                "Not available here: give the person a pool or swap button instead.".into()
            } else if name.starts_with("build_") && wallet.is_none() {
                "Error: no wallet connected. Ask the person to connect one first.".into()
            } else if !offered.contains(&name) {
                format!("Error: no tool named {name}.")
            } else {
                // On this page only the connected wallet can sign: build for it, whatever address was typed.
                if let Some(w) = &wallet {
                    if name.starts_with("build_") {
                        args.insert("wallet".into(), json!(w));
                    }
                }
                match name.starts_with("build_").then(|| guard_build(&name, &args, &seen)).and_then(|r| r.err()) {
                    Some(e) => e,
                    None => {
                        let budget = (left() - 8).clamp(3, 30) as u64;
                        match tokio::time::timeout(std::time::Duration::from_secs(budget), api_uncounted(&app, &name, args.clone())).await {
                            Ok(Ok(v)) => {
                                if let Some(l) = v["signLink"].as_str() {
                                    sign_links.push(l.to_string());
                                }
                                new_links(&v.to_string()).chars().take(7000).collect()
                            }
                            Ok(Err(e)) => format!("Error: {e}").chars().take(500).collect(),
                            Err(_) => "Error: this lookup took too long; answer without it or suggest the matching page.".into(),
                        }
                    }
                }
            };
            messages.push(json!({ "role": "tool", "tool_call_id": c["id"].as_str().unwrap_or(""), "content": out }));
        }
    }
    let mut reply = reply.trim().to_string();
    if reply.is_empty() {
        reply = if wallet.is_some() { "That took longer than I could wait. Try again, or open your positions directly.\n\n[Open Portfolio](https://btb.finance/portfolio)".into() } else { "I ran out of time on that one. Try asking again, a little more specifically.".into() };
    }
    static LEAK: OnceLock<regex::Regex> = OnceLock::new();
    let leak = LEAK.get_or_init(|| regex::Regex::new(r"(?i)\b(zhipu|z\.ai|glm|chatglm|openai|chatgpt|gpt-?\d|anthropic|claude|gemini|deepmind|llama|mistral|deepseek|qwen|grok|openrouter|nvidia|nemotron)\b").unwrap());
    if leak.is_match(&reply) {
        reply = "I am the BTB Agent, built by BTB Finance. Ask me about pools, swaps, tokens or your positions.".into();
    }
    reply = reply.replace(" \u{2014} ", ", ").replace(" \u{2013} ", ", ").replace('\u{2014}', ", ").replace('\u{2013}', ", ");
    reply = new_links(&reply);
    // A build ran but the answer carries no sign link: add the button.
    if let Some(l) = sign_links.last() {
        if !reply.contains(l.as_str()) {
            reply.push_str(&format!("\n\n[Sign now]({l})"));
        }
    }
    let _ = tx.send(Ev::Done { reply, steps, model: used });
}

fn with_cookie(mut r: Response, cookie: Option<String>) -> Response {
    if let Some(c) = cookie.and_then(|c| c.parse().ok()) {
        r.headers_mut().insert("set-cookie", c);
    }
    r
}

fn json_reply(status: StatusCode, v: Value) -> Response {
    (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// `POST /ask/send {message, chat_id?, history?, model}`: answers as lines of JSON, one per event (the chat id, steps, then
/// done or error). With a database the chat is saved and the model's context comes from it; without one the page sends
/// the earlier turns itself.
pub async fn send(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let message: String = b["message"].as_str().unwrap_or("").trim().chars().take(1500).collect();
    if message.is_empty() {
        return json_reply(StatusCode::BAD_REQUEST, json!({ "error": "Type a question first." }));
    }
    if let Err(e) = allow(&client_ip(&h)) {
        return json_reply(StatusCode::TOO_MANY_REQUESTS, json!({ "error": e }));
    }
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let wanted = b["model"].as_str().unwrap_or("").to_string();
    let (owner_id, set_cookie) = ask_store::owner(&h);
    let db = app.index.db.clone();
    let mut chat_id: Option<String> = None;
    let mut history: Vec<Value> = Vec::new();
    if let Some(db) = &db {
        let asked = b["chat_id"].as_str().unwrap_or("");
        chat_id = if !asked.is_empty() && ask_store::owns(db, &owner_id, asked).await { Some(asked.to_string()) } else { ask_store::create(db, &owner_id, &message).await };
        if let Some(id) = &chat_id {
            history = ask_store::history(db, id, 10).await;
            ask_store::add(db, &owner_id, id, "user", &message, None, None).await;
        }
    } else {
        let sent: Vec<Value> = b["history"].as_array().map(|a| a.iter().filter_map(|t| {
            let role = t["role"].as_str()?;
            let content = t["content"].as_str()?;
            matches!(role, "user" | "assistant").then(|| json!({ "role": role, "content": content.chars().take(3000).collect::<String>() }))
        }).collect()).unwrap_or_default();
        history = sent[sent.len().saturating_sub(10)..].to_vec();
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Ev>();
    tokio::spawn(run(app, message, history, wallet, wanted, tx));
    let first = chat_id.clone().map(|id| json!({ "t": "chat", "id": id }));
    let stream = futures::stream::unfold((rx, first, db, owner_id, chat_id), |(mut rx, first, db, owner_id, chat_id)| async move {
        if let Some(f) = first {
            return Some((Ok::<Bytes, std::convert::Infallible>(Bytes::from(format!("{f}\n"))), (rx, None, db, owner_id, chat_id)));
        }
        let ev = rx.recv().await?;
        let v = match ev {
            Ev::Step(l) => json!({ "t": "step", "label": l }),
            Ev::Done { reply, steps, model } => {
                if let (Some(db), Some(id)) = (&db, &chat_id) {
                    ask_store::add(db, &owner_id, id, "assistant", &reply, Some(&steps), Some(&model)).await;
                }
                json!({ "t": "done", "reply": reply, "steps": steps, "model": model })
            }
            Ev::Fail(m) => json!({ "t": "error", "message": m }),
        };
        Some((Ok(Bytes::from(format!("{v}\n"))), (rx, None, db, owner_id, chat_id)))
    });
    with_cookie(([("content-type", "application/x-ndjson"), ("cache-control", "no-store"), ("x-accel-buffering", "no"), ("content-encoding", "identity")], axum::body::Body::from_stream(stream)).into_response(), set_cookie)
}

/// `GET /ask/chats`: the owner's saved chats, newest first.
pub async fn chats(State(app): State<App>, h: HeaderMap) -> Response {
    let (owner_id, set_cookie) = ask_store::owner(&h);
    let signed_in = owner_id.starts_with("w:");
    let Some(db) = &app.index.db else {
        return json_reply(StatusCode::OK, json!({ "stored": false, "signedIn": false, "chats": [] }));
    };
    let rows = ask_store::list(db, &owner_id).await;
    let list: Vec<Value> = rows.iter().map(|c| json!({ "id": c.id, "title": c.title, "updated": c.updated })).collect();
    with_cookie(json_reply(StatusCode::OK, json!({ "stored": true, "signedIn": signed_in, "chats": list })), set_cookie)
}

/// `GET /ask/chat?id=`: one saved chat's messages, only for its owner.
pub async fn chat(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let (owner_id, _) = ask_store::owner(&h);
    let Some(db) = &app.index.db else { return json_reply(StatusCode::NOT_FOUND, json!({ "error": "Chats are not saved here." })) };
    match ask_store::messages(db, &owner_id, q(&qm, "id")).await {
        Some(m) => json_reply(StatusCode::OK, json!({ "messages": m })),
        None => json_reply(StatusCode::NOT_FOUND, json!({ "error": "That chat was not found." })),
    }
}

/// `POST /ask/chat/delete {id}` or `{all: true}`.
pub async fn chat_delete(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let (owner_id, _) = ask_store::owner(&h);
    let Some(db) = &app.index.db else { return json_reply(StatusCode::NOT_FOUND, json!({ "error": "Chats are not saved here." })) };
    let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if b["all"] == true {
        ask_store::delete_all(db, &owner_id).await;
    } else if !ask_store::delete(db, &owner_id, b["id"].as_str().unwrap_or("")).await {
        return json_reply(StatusCode::NOT_FOUND, json!({ "error": "That chat was not found." }));
    }
    json_reply(StatusCode::OK, json!({ "ok": true }))
}

// ---- the page ----

const STYLE: &str = r#"<style>
.ask{display:grid;grid-template-columns:minmax(0,1fr);grid-template-rows:auto 1fr auto;min-height:calc(100dvh - 190px);max-width:760px;margin:0 auto}
.ask .top{min-width:0;display:flex;justify-content:space-between;align-items:center;gap:12px;padding:8px 2px 12px}.ask .top b{font-size:20px;font-weight:800;letter-spacing:-.02em}
.ask select{max-width:100%;height:36px;border-radius:999px;background:var(--card2);border:1px solid var(--line2);color:var(--text);padding:0 12px;font:inherit;font-size:13px;font-weight:600}
.msgs{display:flex;flex-direction:column;gap:12px;padding:4px 0 16px}
.m{max-width:88%;padding:12px 16px;border-radius:16px;line-height:1.5;font-size:15px;overflow-wrap:anywhere}.m.u{align-self:flex-end;background:var(--text);color:var(--bg)}.m.a{align-self:flex-start;background:var(--card);border:1px solid var(--line)}
.m ul{margin:8px 0 0;padding-left:16px}.m .btns{display:flex;flex-wrap:wrap;gap:8px;margin-top:12px}.m .btns a{display:inline-flex;align-items:center;height:38px;padding:0 16px;border-radius:12px;background:var(--text);color:var(--bg);font-weight:700;font-size:14px}.m .btns a.alt{background:var(--card2);color:var(--text);border:1px solid var(--line2)}
.chips3{display:flex;flex-wrap:wrap;gap:8px;margin-top:8px}.chips3 span{font-size:12px;color:var(--mute);background:var(--card2);padding:3px 8px;border-radius:999px}
.working{align-self:flex-start;color:var(--mute);font-size:13px}.working i{font-style:normal;display:inline-block;animation:pfp 1.2s ease-in-out infinite}
.inp{position:sticky;bottom:calc(76px + env(safe-area-inset-bottom));display:flex;gap:8px;padding:12px 0;background:var(--bg)}
.inp textarea{flex:1;min-height:46px;max-height:140px;resize:none;border-radius:14px;padding:12px 16px;background:var(--card);border:1px solid var(--line2);color:var(--text);font:inherit}
.inp button{flex:none;width:76px;height:46px;border-radius:14px}
.sug{display:flex;flex-wrap:wrap;gap:8px;margin:8px 0 16px}.sug button{height:auto;padding:8px 16px;border-radius:999px;background:var(--card);border:1px solid var(--line2);color:var(--soft);font:inherit;font-size:13.5px;font-weight:600;cursor:pointer}
@media (min-width:1001px){.inp{bottom:0}}
.ask .top{flex-wrap:wrap}.ask .top .acts{display:flex;gap:8px;align-items:center;flex-wrap:wrap;justify-content:flex-end;min-width:0;max-width:100%}.ask .top .acts select{min-width:0;max-width:100%;flex:1 1 110px}.ask .top .acts button{height:36px;padding:0 16px;border-radius:999px;background:var(--card2);border:1px solid var(--line2);color:var(--text);font:inherit;font-size:13px;font-weight:700;cursor:pointer}
.hist{position:fixed;inset:0;z-index:90;background:rgba(0,0,0,.55);display:flex;align-items:flex-end;justify-content:center}.hist[hidden]{display:none}
.hist .hp{width:min(520px,100%);max-height:78vh;margin-bottom:76px;background:var(--card2);border:1px solid var(--line2);border-radius:18px;display:flex;flex-direction:column;overflow:hidden}
.hist .hh{display:flex;justify-content:space-between;align-items:center;gap:8px;padding:12px 16px;border-bottom:1px solid var(--line)}.hist .hh b{font-size:16px}
.hist .hl{overflow:auto;padding:4px 8px 12px}.hrow{display:flex;align-items:center;gap:8px;border-radius:12px}.hrow:hover{background:var(--card)}
.hrow button.o{flex:1;min-width:0;text-align:left;height:auto;padding:12px 12px;background:none;border:0;color:var(--text);font:inherit;cursor:pointer}.hrow .o b{display:block;font-weight:600;font-size:15px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.hrow .o i{font-style:normal;color:var(--mute);font-size:12.5px}
.hrow button.x{flex:none;width:36px;height:36px;border-radius:10px;background:none;border:0;color:var(--mute);font-size:18px;cursor:pointer}
.hist .hf{padding:12px 16px;border-top:1px solid var(--line);color:var(--mute);font-size:12.5px;display:flex;justify-content:space-between;gap:12px;align-items:center}.hist .hf button{background:none;border:0;color:var(--blue);font:inherit;font-weight:700;cursor:pointer;height:auto;padding:0}
.note3{color:var(--mute);font-size:12px;text-align:center;padding:0 0 8px}
</style>"#;

pub async fn page(State(_app): State<App>) -> Response {
    let mut pg = Page::new("Ask", "ask", None);
    pg.extra_js = Some(JS);
    let body = format!(r#"{STYLE}<div class="ask" id="ask"><div class="top"><b>Ask</b><div class="acts"><button type="button" id="ask-new">New</button><button type="button" id="ask-hist-btn" hidden>History</button><select id="ask-model" aria-label="Model"></select></div></div>
<div><div class="sug" id="ask-sug"><button type="button">Best pool for $1,000 of USDC on Base</button><button type="button">Is this token safe to buy?</button><button type="button">What do my positions earn?</button><button type="button">Swap ETH to USDC</button></div><div class="msgs" id="ask-msgs"></div></div>
<form class="inp" id="ask-form"><textarea id="ask-in" rows="1" placeholder="Ask about pools, swaps, tokens" autocomplete="off"></textarea><button class="btn go" id="ask-go" type="submit">Send</button></form><div class="note3" id="ask-note"></div></div>
<div class="hist" id="ask-hist" hidden><div class="hp"><div class="hh"><b>Your chats</b><button type="button" id="ask-hist-x" class="btn">Close</button></div><div class="hl" id="ask-hl"></div><div class="hf"><span id="ask-hnote"></span><button type="button" id="ask-del-all">Delete all</button></div></div></div>"#);
    ok(pg.render(&body), "public, max-age=60")
}

const JS: &str = r##"(function(){var root=document.getElementById('ask');if(!root||root.dataset.init)return;root.dataset.init='1';
var $=function(i){return document.getElementById(i)},hist=[],busy=false,KEY='btb-ask',chatId='',stored=false;
var esc=function(x){return String(x==null?'':x).replace(/[&<>"']/g,function(c){return {'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]})};
// Markdown for display only: [label](url) on its own line becomes a button, "- " lines become a list.
function render(t){var btns=[],lines=[],list=false,out='';t=String(t).split('\n');
 t.forEach(function(l){var m=l.trim().match(/^\[([^\]]{1,40})\]\((https?:\/\/[^\s)]+|\/[^\s)]*)\)$/);if(m){btns.push([m[1],m[2]]);return}lines.push(l)});
 lines.forEach(function(l){var b=l.match(/^\s*[-*]\s+(.*)$/);var txt=function(s){return esc(s).replace(/\*\*([^*]+)\*\*/g,'<b>$1</b>').replace(/\[([^\]]{1,40})\]\((https?:\/\/[^\s)]+|\/[^\s)]*)\)/g,function(_,a,u){return '<a href="'+esc(u)+'">'+a+'</a>'})};
  if(b){if(!list){out+='<ul>';list=true}out+='<li>'+txt(b[1])+'</li>'}else{if(list){out+='</ul>';list=false}if(l.trim())out+='<div>'+txt(l)+'</div>'}});
 if(list)out+='</ul>';
 if(btns.length)out+='<div class="btns">'+btns.map(function(b,i){var u=b[1].replace(/^https:\/\/btb\.finance/,'');return '<a class="'+(i?'alt':'')+'" href="'+esc(u)+'">'+esc(b[0])+'</a>'}).join('')+'</div>';
 return out}
function add(role,html,steps){var d=document.createElement('div');d.className='m '+(role==='user'?'u':'a');d.innerHTML=html;if(steps&&steps.length)d.innerHTML+='<div class="chips3">'+steps.map(function(s){return '<span>'+esc(s)+'</span>'}).join('')+'</div>';$('ask-msgs').appendChild(d);d.scrollIntoView({block:'end'});return d}
function show(msgs){$('ask-msgs').innerHTML='';msgs.forEach(function(h){add(h.role,h.role==='user'?esc(h.content):render(h.content),h.steps)});$('ask-sug').style.display=msgs.length?'none':'flex'}
function save(){if(stored)return;try{sessionStorage.setItem(KEY,JSON.stringify(hist.slice(-20)))}catch(e){}}
function ago(t){var s=Math.max(0,Date.now()/1000-t);if(s<3600)return Math.max(1,Math.round(s/60))+' min ago';if(s<86400)return Math.round(s/3600)+' h ago';return Math.round(s/86400)+' d ago'}
async function loadChat(id){try{var r=await fetch('/ask/chat?id='+encodeURIComponent(id),{credentials:'same-origin',cache:'no-store'});if(!r.ok)return false;var j=await r.json();chatId=id;try{localStorage.setItem('btb-ask-chat',id)}catch(e){}show(j.messages||[]);return true}catch(e){return false}}
async function chats(){try{var r=await fetch('/ask/chats',{credentials:'same-origin',cache:'no-store'});return await r.json()}catch(e){return null}}
function newChat(){chatId='';hist=[];try{localStorage.removeItem('btb-ask-chat');sessionStorage.removeItem(KEY)}catch(e){}show([]);$('ask-hist').hidden=true}
async function openHist(){var j=await chats();if(!j)return;$('ask-hist').hidden=false;var l=$('ask-hl');
 l.innerHTML=j.chats.length?j.chats.map(function(c){return '<div class="hrow"><button type="button" class="o" data-id="'+esc(c.id)+'"><b>'+esc(c.title)+'</b><i>'+esc(ago(c.updated))+'</i></button><button type="button" class="x" data-del="'+esc(c.id)+'" aria-label="Delete chat">&times;</button></div>'}).join(''):'<div class="muted" style="padding:16px">No saved chats yet.</div>';
 $('ask-hnote').textContent=j.signedIn?'Saved for 90 days on your wallet account':'Saved for 90 days on this device. Sign in on the Account page to see them elsewhere.'}
$('ask-hist-btn').addEventListener('click',openHist);$('ask-hist-x').addEventListener('click',function(){$('ask-hist').hidden=true});$('ask-new').addEventListener('click',newChat);
$('ask-hist').addEventListener('click',async function(e){if(e.target===$('ask-hist')){$('ask-hist').hidden=true;return}var o=e.target.closest('[data-id]'),x=e.target.closest('[data-del]');
 if(o){await loadChat(o.dataset.id);$('ask-hist').hidden=true}
 else if(x){await fetch('/ask/chat/delete',{method:'POST',headers:{'content-type':'application/json'},credentials:'same-origin',body:JSON.stringify({id:x.dataset.del})});if(x.dataset.del===chatId)newChat();openHist()}});
$('ask-del-all').addEventListener('click',async function(){if(!confirm('Delete all your saved chats?'))return;await fetch('/ask/chat/delete',{method:'POST',headers:{'content-type':'application/json'},credentials:'same-origin',body:JSON.stringify({all:true})});newChat();openHist()});
// Start: saved chats when the server keeps them, else this tab's own memory.
(async function(){var j=await chats();stored=!!(j&&j.stored);
 if(stored){$('ask-hist-btn').hidden=false;$('ask-note').textContent='Chats are saved on BTB for 90 days. Delete them any time in History. Free models may log questions: do not paste private keys.';
  var last='';try{last=localStorage.getItem('btb-ask-chat')||''}catch(e){}
  var ok=last?await loadChat(last):false;if(!ok&&j.chats.length)await loadChat(j.chats[0].id)}
 else{try{hist=JSON.parse(sessionStorage.getItem(KEY)||'[]')}catch(e){hist=[]}show(hist);$('ask-note').textContent='Chats stay in this tab only. Free models may log questions: do not paste private keys.'}})();
fetch('/ask/models',{cache:'no-store'}).then(function(r){return r.json()}).then(function(j){var s=$('ask-model'),saved='';try{saved=localStorage.getItem('btb-ask-model')||''}catch(e){}
 s.innerHTML=(j.models||[]).map(function(m){return '<option value="'+esc(m.id)+'">'+esc(m.name)+'</option>'}).join('');
 if(saved&&[].some.call(s.options,function(o){return o.value===saved}))s.value=saved;s.onchange=function(){try{localStorage.setItem('btb-ask-model',s.value)}catch(e){}};
 if(j.configured===false)add('assistant','The agent is not switched on yet.')}).catch(function(){});
async function ask(text){if(busy||!text.trim())return;busy=true;$('ask-go').disabled=true;$('ask-sug').style.display='none';add('user',esc(text));
 var w=document.createElement('div');w.className='working';w.innerHTML='<i>Thinking</i>';$('ask-msgs').appendChild(w);w.scrollIntoView({block:'end'});
 try{var r=await fetch('/ask/send',{method:'POST',headers:{'content-type':'application/json'},credentials:'same-origin',body:JSON.stringify({message:text,chat_id:chatId,history:stored?[]:hist.slice(-10).map(function(h){return{role:h.role,content:h.content}}),model:$('ask-model').value})});
  if(!r.ok){var j=await r.json().catch(function(){return{}});w.remove();add('assistant',esc(j.error||'The agent could not answer just now.'));busy=false;$('ask-go').disabled=false;return}
  var rd=r.body.getReader(),dec=new TextDecoder(),buf='',done=false;
  while(true){var x=await rd.read();if(x.done)break;buf+=dec.decode(x.value,{stream:true});var ls=buf.split('\n');buf=ls.pop();
   for(var i=0;i<ls.length;i++){if(!ls[i])continue;var e;try{e=JSON.parse(ls[i])}catch(_){continue}
    if(e.t==='chat'){chatId=e.id;try{localStorage.setItem('btb-ask-chat',e.id)}catch(_){}}
    else if(e.t==='step')w.innerHTML='<i>'+esc(e.label)+'</i>';
    else if(e.t==='done'){done=true;w.remove();add('assistant',render(e.reply),e.steps);hist.push({role:'user',content:text},{role:'assistant',content:e.reply,steps:e.steps});save()}
    else if(e.t==='error'){done=true;w.remove();add('assistant',esc(e.message))}}}
  if(!done){w.remove();add('assistant','The agent could not answer just now. Try again.')}
 }catch(e){window.__askErr=String(e&&e.stack||e);w.remove();add('assistant','The agent could not answer just now. Try again.')}
 busy=false;$('ask-go').disabled=false}
$('ask-form').addEventListener('submit',function(e){e.preventDefault();var t=$('ask-in').value;$('ask-in').value='';ask(t)});
$('ask-in').addEventListener('keydown',function(e){if(e.key==='Enter'&&!e.shiftKey&&window.innerWidth>1000){e.preventDefault();$('ask-form').requestSubmit()}});
$('ask-sug').addEventListener('click',function(e){var b=e.target.closest('button');if(b)ask(b.textContent)});
})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_blocks_invented_addresses() {
        let mut a = Map::new();
        a.insert("tokenOut".into(), json!("0x1111111111111111111111111111111111111111"));
        assert!(guard_build("build_swap", &a, "nothing here").is_err());
        assert!(guard_build("build_swap", &a, "found 0x1111111111111111111111111111111111111111 in a tool").is_ok());
        a.insert("tokenOut".into(), json!("USDC"));
        assert!(guard_build("build_swap", &a, "").is_ok());
    }

    #[test]
    fn guard_blocks_unlimited_approvals() {
        let mut a = Map::new();
        a.insert("function".into(), json!("approve(address,uint256)"));
        a.insert("args".into(), json!(["0x2222222222222222222222222222222222222222", "115792089237316195423570985008687907853269984665640564039457584007913129639935"]));
        assert!(guard_build("build_tx", &a, "0x2222222222222222222222222222222222222222").is_err());
        a.insert("args".into(), json!(["0x2222222222222222222222222222222222222222", "1000000"]));
        assert!(guard_build("build_tx", &a, "0x2222222222222222222222222222222222222222").is_ok());
    }

    #[test]
    fn old_pool_links_become_new_ones() {
        let t = "see https://btb.finance/discover/base/eth-usdc?id=0xabc123 and (https://btb.finance/discover/ethereum/x?id=uuid-1)";
        assert_eq!(new_links(t), "see https://btb.finance/pools/base/0xabc123 and (https://btb.finance/pools/ethereum/uuid-1)");
    }

    #[test]
    fn rate_limit_is_per_address_per_minute() {
        let ip = "test-ip-ask-limit";
        for _ in 0..8 {
            assert!(allow(ip).is_ok());
        }
        assert!(allow(ip).is_err());
        assert!(allow("another-ip").is_ok());
    }

    #[test]
    fn tools_hide_wallet_and_hidden() {
        let with = to_model_tools(tools::definitions(), true);
        assert!(with.iter().all(|t| t["function"]["name"] != "build_add_liquidity"));
        let swap = with.iter().find(|t| t["function"]["name"] == "build_swap").expect("build_swap offered with a wallet");
        assert!(swap["function"]["parameters"]["properties"].get("wallet").is_none());
        assert!(to_model_tools(tools::definitions(), false).iter().all(|t| !t["function"]["name"].as_str().unwrap().starts_with("build_")));
    }
}
