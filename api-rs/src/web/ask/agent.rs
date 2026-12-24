//! The agent loop: ask a model, run the tools it calls, show charts and sign cards as they come, then answer.
//! Up to 10 rounds (3 minutes at most, 30s per-model failover timeout). Stops immediately if the user clicks Stop.

use super::*;

pub(super) async fn run(app: App, message: String, history: Vec<Value>, wallet: Option<String>, wanted: String, psx: bool, tx: tokio::sync::mpsc::UnboundedSender<Ev>) {
    let Some(key) = crate::keys::get("OPENROUTER_API_KEY") else {
        let _ = tx.send(Ev::Fail("The agent is not configured on this server yet.".into()));
        return;
    };
    let started = std::time::Instant::now();
    let left = || 180_i64 - started.elapsed().as_secs() as i64;
    let list = free_models(&app).await;
    let chosen: Vec<&skills::Skill> = if psx { Vec::new() } else { skills::pick(&message, &history) };
    let recipes = chosen.iter().map(|s| skills::render(s, wallet.as_deref())).collect::<Vec<_>>().join("\n\n");
    let mut with_psx = psx || chosen.iter().any(|s| s.name == "psx");
    let mut tools = model_tools(&app, wallet.is_some(), with_psx).await;
    let mut offered: std::collections::HashSet<String> = tools.iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect();
    let mut messages: Vec<Value> = vec![json!({ "role": "system", "content": system_prompt(wallet.as_deref(), psx, super::config::AUTO_FREE, &recipes) })];
    messages.extend(history);
    messages.push(json!({ "role": "user", "content": message }));

    let mut steps: Vec<String> = Vec::new();
    let mut actions: Vec<Value> = Vec::new();
    let mut thought = String::new();
    let mut charts: Vec<Value> = Vec::new();
    let mut cards: Vec<Value> = Vec::new();
    let mut ran: Vec<Value> = Vec::new();
    let mut sign_link: Option<String> = None;
    let mut reply = String::new();
    let mut used = String::new();
    let mut last_err = String::new();
    let mut tried: std::collections::HashSet<String> = Default::default();
    let mut waited = 0;
    // A whole page of HTML takes a model longer to write than an answer.
    let longest = if chosen.iter().any(|s| s.name == "page") { 120 } else { 30 };
    let mut asked: std::collections::HashSet<String> = Default::default();
    let mut repeats = 0;
    'rounds: for round in 0..10 {
        if tx.is_closed() {
            return;
        }
        // A small model can go round in circles: after enough calls, or two repeats, it gets no tools and has to answer.
        let final_round = round == 9 || repeats >= 2 || asked.len() >= 14 || (round > 0 && left() < 45);
        if final_round && round > 0 {
            messages.push(json!({ "role": "user", "content": "Write the final answer to my question now, from the results above. Do not call a tool. If something is missing, say so." }));
        }
        // Ask the current model; if it fails or returns an empty answer with no tool calls, move down the fallback list.
        let msg = loop {
            let now = models::next(&list, &wanted, &tried);
            if now.is_empty() || waited > 150 {
                tracing::warn!("ask: every model failed, last error: {}", last_err.chars().take(400).collect::<String>());
                let _ = tx.send(Ev::Fail(if waited > 150 || last_err.starts_with("429") || last_err.contains("rate") { "The free models are busy right now. Try again in a minute.".into() } else { "The agent could not answer just now. Try again in a little while.".into() }));
                return;
            }
            if left() < 10 {
                break 'rounds;
            }
            if let Some(wait) = models::place() {
                // The card to sign is on the page already: the closing sentence is not worth a wait.
                if !cards.is_empty() {
                    break 'rounds;
                }
                if waited == 0 {
                    let _ = tx.send(Ev::Thought("Many people are asking right now. Waiting for a free place…".into()));
                }
                let secs = wait.as_secs().clamp(1, 6);
                waited += secs;
                tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                continue;
            }
            match chat_once(&app, &key, &now, &messages, if final_round { None } else { Some(&tools) }, left().clamp(10, if cards.is_empty() { longest } else { 15 }) as u64).await {
                Ok(m) => {
                    let has_calls = m["tool_calls"].as_array().is_some_and(|a| !a.is_empty());
                    let has_text = m["content"].as_str().is_some_and(|s| !s.trim().is_empty());
                    let who = m["_model"].as_str().unwrap_or("").to_string();
                    if !has_calls && !has_text {
                        last_err = format!("{who}: empty response");
                        models::had_trouble(&who, "empty");
                        // Whoever was named first is not asked again either, so this always ends.
                        tried.insert(now[0].clone());
                        tried.insert(who);
                        continue;
                    }
                    used = who;
                    break m;
                }
                // The minute is used up: no model is at fault, the next place decides when to go on.
                Err(e) if e.contains("free-models-per-min") => last_err = e,
                Err(e) if e.contains("free-models-per-day") => {
                    tracing::warn!("ask: {e}");
                    let _ = tx.send(Ev::Fail("The free AI models have reached their limit for today. They start again at midnight UTC.".into()));
                    return;
                }
                Err(_) if !cards.is_empty() => break 'rounds,
                Err(e) => {
                    // No answer in time says something about the first one only, and nothing at all when the network was down.
                    let silent = e.starts_with(models::NO_ANSWER);
                    for m in now.iter().take(if silent { 1 } else { now.len() }) {
                        models::had_trouble(m, &e);
                        tried.insert(m.clone());
                    }
                    last_err = e;
                }
            }
        };
        let calls: Vec<Value> = msg["tool_calls"].as_array().cloned().unwrap_or_default().into_iter().take(5).collect();
        if calls.is_empty() || final_round {
            reply = msg["content"].as_str().unwrap_or("").to_string();
            break;
        }
        // The sentence a model writes before its tool calls (or its reasoning) is the thinking note.
        let note = msg["content"].as_str().unwrap_or("").trim();
        let t_new: String = note.chars().take(300).collect();
        if !note.is_empty() && thought.len() < 400 && !thought.contains(&t_new) {
            let t: String = t_new;
            thought = if thought.is_empty() { t } else { format!("{thought} {t}") };
            let _ = tx.send(Ev::Thought(thought.clone()));
        }
        messages.push(json!({ "role": "assistant", "content": msg["content"].as_str().unwrap_or(""), "tool_calls": calls }));
        let mut seen = messages.iter().filter(|m| m["role"] == "tool" || m["role"] == "assistant").map(|m| m["content"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(" ").to_lowercase();
        // Announce every call, run the read-only ones together (one wallet read can take many seconds), then the builds one by one.
        struct Job { name: String, args: Map<String, Value>, id: String, ai: usize, label: String, doing: String }
        let mut jobs: Vec<Job> = Vec::new();
        for c in &calls {
            let name = c["function"]["name"].as_str().unwrap_or("").to_string();
            let args: Map<String, Value> = serde_json::from_str(c["function"]["arguments"].as_str().unwrap_or("{}")).ok().and_then(|v: Value| v.as_object().cloned()).unwrap_or_default();
            let id = c["id"].as_str().unwrap_or("").to_string();
            if name == skills::NAME {
                let which = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if which.trim() == "psx" && !with_psx {
                    with_psx = true;
                    tools = model_tools(&app, wallet.is_some(), true).await;
                    offered = tools.iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect();
                }
                messages.push(json!({ "role": "tool", "tool_call_id": id, "content": skills::open(which, wallet.as_deref()) }));
                continue;
            }
            if name == charts::NAME {
                let text = if charts.len() >= 3 {
                    "Already showed 3 charts. Continue with your text answer."
                } else if let Some(ch) = charts::from_args(&args) {
                    let _ = tx.send(Ev::Chart(ch.clone()));
                    charts.push(ch);
                    "Chart shown to the person."
                } else {
                    "Chart skipped (needs title, headline, and at least 2 valid numeric items)."
                };
                messages.push(json!({ "role": "tool", "tool_call_id": id, "content": text }));
                continue;
            }
            if !asked.insert(exec::same_call(&name, &args)) {
                repeats += 1;
                messages.push(json!({ "role": "tool", "tool_call_id": id, "content": "You already made exactly this call; its result is above. Do not repeat it: answer from it, or call with different arguments." }));
                continue;
            }
            let label = labels::step_label_for(&name, &args);
            let doing = labels::step_doing_for(&name, &args);
            if !steps.contains(&label) {
                steps.push(label.clone());
            }
            let ai = actions.len();
            actions.push(json!({ "label": label, "state": "running", "detail": "" }));
            let _ = tx.send(Ev::Action { i: ai, label: label.clone(), doing: doing.clone(), state: "running", detail: String::new() });
            jobs.push(Job { name, args, id, ai, label, doing });
        }
        let budget = (left() - 8).clamp(3, 30) as u64;
        let mut outs: Vec<Option<exec::Outcome>> = (0..jobs.len()).map(|_| None).collect();
        let read_ix: Vec<usize> = jobs.iter().enumerate().filter(|(_, j)| !exec::is_build_call(&j.name)).map(|(i, _)| i).collect();
        let reads = futures::future::join_all(read_ix.iter().map(|&i| exec::call(&app, &jobs[i].name, jobs[i].args.clone(), &wallet, &offered, &seen, budget))).await;
        for (k, o) in reads.into_iter().enumerate() {
            if o.ok {
                seen.push_str(&o.text.to_lowercase());
            }
            outs[read_ix[k]] = Some(o);
        }
        for (i, j) in jobs.iter().enumerate() {
            if exec::is_build_call(&j.name) {
                outs[i] = Some(exec::call(&app, &j.name, j.args.clone(), &wallet, &offered, &seen, (left() - 8).clamp(3, 30) as u64).await);
            }
        }
        for (i, j) in jobs.iter().enumerate() {
            let Some(out) = outs[i].take() else { continue };
            if out.ok {
                ran.push(json!({ "label": j.label, "name": j.name, "rows": out.rows, "ms": out.ms }));
                for ch in out.charts {
                    if charts.len() < 3 && !charts.iter().any(|x| x["title"] == ch["title"]) {
                        let _ = tx.send(Ev::Chart(ch.clone()));
                        charts.push(ch);
                    }
                }
                if let Some(card) = out.card {
                    if cards.len() < 3 {
                        let _ = tx.send(Ev::Card(card.clone()));
                        cards.push(card);
                    }
                }
                if out.sign_link.is_some() {
                    sign_link = out.sign_link;
                }
            }
            let detail = if !out.ok { "failed".to_string() } else if out.rows > 1 { format!("{} rows", out.rows) } else { String::new() };
            actions[j.ai] = json!({ "label": j.label, "state": if out.ok { "done" } else { "failed" }, "detail": detail });
            let _ = tx.send(Ev::Action { i: j.ai, label: j.label.clone(), doing: j.doing.clone(), state: if out.ok { "done" } else { "failed" }, detail });
            messages.push(json!({ "role": "tool", "tool_call_id": j.id, "content": out.text }));
        }
    }
    // Never leave the user with a blank reply if the model ran out of time after calling tools.
    let reply = if reply.trim().is_empty() && !cards.is_empty() {
        "I built the steps. Review the card below, then sign in your wallet.".to_string()
    } else if reply.trim().is_empty() && !steps.is_empty() {
        format!("I checked live data ({}), but the free model timed out before writing the final summary. Try sending that again or pick another model from the selector below.", steps.join(", "))
    } else {
        reply
    };
    let reply = if cards.is_empty() { reply } else { finish::without_sign_links(&reply) };
    // An approval card already carries the sign button, so the text gets none.
    let reply = finish::clean(&reply, wallet.is_some(), if cards.is_empty() { sign_link.as_deref() } else { None }, &charts);
    let total_ms: u64 = ran.iter().map(|r| r["ms"].as_u64().unwrap_or(0)).sum();
    let total_rows: u64 = ran.iter().map(|r| r["rows"].as_u64().unwrap_or(0)).sum();
    // How much of the model's memory this chat uses: about four characters to a token.
    let tokens: usize = messages.iter().map(|m| m["content"].as_str().map(|c| c.len()).unwrap_or(0)).sum::<usize>() / 4;
    let window = list.iter().find(|m| m.id == used).map(|m| m.ctx).filter(|c| *c > 0).unwrap_or(32_000) as f64;
    let context = json!({ "tokens": tokens, "window": window, "pct": ((tokens as f64 / window * 1000.0).round() / 10.0).min(100.0) });
    // When the chosen model was busy or failed and a backup answered, say which one was chosen so the line under the answer is honest.
    let asked_for = if wanted != super::config::AUTO_FREE && !used.is_empty() && used != wanted && !used.starts_with(wanted.trim_end_matches(":free")) { Value::String(wanted.clone()) } else { Value::Null };
    let extra = json!({ "model": used, "chosen": asked_for, "context": context, "charts": charts, "cards": cards, "thought": thought, "actions": actions, "ran": { "tools": ran, "ms": total_ms, "rows": total_rows, "wall": started.elapsed().as_millis() as u64 } });
    let _ = tx.send(Ev::Done { reply, steps, model: used, extra });
}
