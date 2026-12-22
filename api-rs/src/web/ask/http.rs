//! The HTTP side: send a question, list and read saved chats, delete them.
use super::*;

pub(super) fn with_cookie(mut r: Response, cookie: Option<String>) -> Response {
    if let Some(c) = cookie.and_then(|c| c.parse().ok()) {
        r.headers_mut().insert("set-cookie", c);
    }
    r
}

pub(super) fn json_reply(status: StatusCode, v: Value) -> Response {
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
    if let Err(e) = allow(&crate::client_ip(&h)) {
        return json_reply(StatusCode::TOO_MANY_REQUESTS, json!({ "error": e }));
    }
    // The wallet chip: off means the agent is not given the connected wallet at all.
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w)).filter(|_| b["wallet"] != false);
    let plan_first = b["plan"] == true;
    // Asked from psxlens.com: the same agent, introduced as the PSX Lens assistant with PSX Lens links.
    let psx = h.get("host").and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("psxlens.") || v.contains(".psxlens.") || v.starts_with("www.psxlens."));
    let wanted = b["model"].as_str().unwrap_or("").to_string();
    let (owner_id, set_cookie) = store::owner(&h);
    let db = app.index.db.clone();
    let mut chat_id: Option<String> = None;
    let mut history: Vec<Value> = Vec::new();
    if let Some(db) = &db {
        let asked = b["chat_id"].as_str().unwrap_or("");
        chat_id = if !asked.is_empty() && store::owns(db, &owner_id, asked).await { Some(asked.to_string()) } else { store::create(db, &owner_id, &message).await };
        if let Some(id) = &chat_id {
            history = store::history(db, id, 10).await;
            store::add(db, &owner_id, id, "user", &message, None, None, None).await;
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
    tokio::spawn(run(app, message, history, wallet, wanted, plan_first, psx, tx));
    let first = chat_id.clone().map(|id| json!({ "t": "chat", "id": id }));
    let stream = futures::stream::unfold((rx, first, db, owner_id, chat_id), |(mut rx, first, db, owner_id, chat_id)| async move {
        if let Some(f) = first {
            return Some((Ok::<Bytes, std::convert::Infallible>(Bytes::from(format!("{f}\n"))), (rx, None, db, owner_id, chat_id)));
        }
        let ev = match tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await {
            Ok(Some(ev)) => ev,
            Ok(None) => return None,
            Err(_) => {
                // Keep-alive ping every 5s so Cloudflare/Cloud Run/browsers never drop an active stream.
                return Some((Ok(Bytes::from("{\"t\":\"ping\"}\n")), (rx, None, db, owner_id, chat_id)));
            }
        };
        let v = match ev {
            Ev::Thought(t) => json!({ "t": "thought", "text": t }),
            Ev::Action { i, label, doing, state, detail } => json!({ "t": "action", "i": i, "label": label, "doing": doing, "state": state, "detail": detail }),
            Ev::Chart(c) => json!({ "t": "chart", "chart": c }),
            Ev::Plan { title, steps } => json!({ "t": "plan", "title": title, "steps": steps }),
            Ev::Progress { i, state, note } => json!({ "t": "progress", "i": i, "state": state, "note": note }),
            Ev::Card(c) => json!({ "t": "card", "card": c }),
            Ev::Done { reply, steps, model, extra } => {
                if let (Some(db), Some(id)) = (&db, &chat_id) {
                    store::add(db, &owner_id, id, "assistant", &reply, Some(&steps), Some(&model), Some(&extra)).await;
                }
                json!({ "t": "done", "reply": reply, "steps": steps, "model": model, "extra": extra })
            }
            Ev::Fail(m) => json!({ "t": "error", "message": m }),
        };
        Some((Ok(Bytes::from(format!("{v}\n"))), (rx, None, db, owner_id, chat_id)))
    });
    with_cookie(([("content-type", "application/x-ndjson"), ("cache-control", "no-store"), ("x-accel-buffering", "no"), ("content-encoding", "identity")], axum::body::Body::from_stream(stream)).into_response(), set_cookie)
}

/// `GET /ask/chats`: the owner's saved chats, newest first.
pub async fn chats(State(app): State<App>, h: HeaderMap) -> Response {
    let (owner_id, set_cookie) = store::owner(&h);
    let signed_in = owner_id.starts_with("w:");
    let Some(db) = &app.index.db else {
        return json_reply(StatusCode::OK, json!({ "stored": false, "signedIn": false, "chats": [] }));
    };
    let rows = store::list(db, &owner_id).await;
    let list: Vec<Value> = rows.iter().map(|c| json!({ "id": c.id, "title": c.title, "updated": c.updated })).collect();
    with_cookie(json_reply(StatusCode::OK, json!({ "stored": true, "signedIn": signed_in, "chats": list })), set_cookie)
}

/// `GET /ask/chat?id=`: one saved chat's messages, only for its owner.
pub async fn chat(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let (owner_id, _) = store::owner(&h);
    let Some(db) = &app.index.db else { return json_reply(StatusCode::NOT_FOUND, json!({ "error": "Chats are not saved here." })) };
    match store::messages(db, &owner_id, q(&qm, "id")).await {
        Some(m) => json_reply(StatusCode::OK, json!({ "messages": m })),
        None => json_reply(StatusCode::NOT_FOUND, json!({ "error": "That chat was not found." })),
    }
}

/// `POST /ask/chat/delete {id}` or `{all: true}`.
pub async fn chat_delete(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let (owner_id, _) = store::owner(&h);
    let Some(db) = &app.index.db else { return json_reply(StatusCode::NOT_FOUND, json!({ "error": "Chats are not saved here." })) };
    let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if b["all"] == true {
        store::delete_all(db, &owner_id).await;
    } else if !store::delete(db, &owner_id, b["id"].as_str().unwrap_or("")).await {
        return json_reply(StatusCode::NOT_FOUND, json!({ "error": "That chat was not found." }));
    }
    json_reply(StatusCode::OK, json!({ "ok": true }))
}

/// `GET /ask/sign?link=`: the steps of a sign link made in the chat, for the page to send to the person's wallet itself.
/// The link is a signed token: only the wallet it was made for can use it, and it expires after 15 minutes.
pub async fn sign_steps(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return json_reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    let link = q(&qm, "link");
    if link.is_empty() {
        return json_reply(StatusCode::BAD_REQUEST, json!({ "error": "No link." }));
    }
    swap_page::plan_response(&app, &wallet, &json!({ "signLink": link })).await
}

fn share_json(h: &HeaderMap, share: Option<(String, i64)>) -> Value {
    match share {
        Some((id, expires)) => json!({ "on": true, "url": format!("{}/ask/s/{}", crate::base_url(h), id), "expires": expires }),
        None => json!({ "on": false }),
    }
}

/// `GET /ask/share?chat_id=`: whether the owner's chat is shared, with its link and expiry.
pub async fn share_state(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let (owner_id, _) = store::owner(&h);
    let Some(db) = &app.index.db else { return json_reply(StatusCode::NOT_FOUND, json!({ "error": "Chats are not saved here." })) };
    let id = q(&qm, "chat_id");
    if !store::owns(db, &owner_id, id).await {
        return json_reply(StatusCode::NOT_FOUND, json!({ "error": "That chat was not found." }));
    }
    json_reply(StatusCode::OK, share_json(&h, store::share_get(db, &owner_id, id).await))
}

/// `POST /ask/share {chat_id, on, days}`: share a chat with anyone who has the link, or stop sharing. `days` 0 is never.
pub async fn share(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let (owner_id, _) = store::owner(&h);
    let Some(db) = &app.index.db else { return json_reply(StatusCode::NOT_FOUND, json!({ "error": "Chats are not saved here." })) };
    let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = b["chat_id"].as_str().unwrap_or("");
    if !store::owns(db, &owner_id, id).await {
        return json_reply(StatusCode::NOT_FOUND, json!({ "error": "That chat was not found." }));
    }
    if b["on"] == false {
        store::share_off(db, &owner_id, id).await;
        return json_reply(StatusCode::OK, share_json(&h, None));
    }
    let days = b["days"].as_i64().unwrap_or(7).clamp(0, 365);
    json_reply(StatusCode::OK, share_json(&h, store::share_set(db, &owner_id, id, days).await))
}

/// `GET /ask/s/{id}/data`: a shared chat's messages for its public page.
pub async fn shared_data(State(app): State<App>, Path(id): Path<String>) -> Response {
    let Some(db) = &app.index.db else { return json_reply(StatusCode::NOT_FOUND, json!({ "error": "Not found." })) };
    match store::shared(db, &id).await {
        Some((title, messages)) => json_reply(StatusCode::OK, json!({ "title": title, "messages": messages })),
        None => json_reply(StatusCode::NOT_FOUND, json!({ "error": "This link has expired or was turned off." })),
    }
}
