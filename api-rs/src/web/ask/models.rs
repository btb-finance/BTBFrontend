//! The models: OpenRouter's free list (kept an hour) and one call to a model.
use super::*;

#[derive(Clone)]
pub(super) struct Model {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) ctx: i64,
}

pub(super) fn models_cache() -> &'static Mutex<(std::time::Instant, Vec<Model>)> {
    static C: OnceLock<Mutex<(std::time::Instant, Vec<Model>)>> = OnceLock::new();
    C.get_or_init(|| Mutex::new((std::time::Instant::now() - std::time::Duration::from_secs(86_400), Vec::new())))
}

/// The free models that can call tools, from OpenRouter, kept for an hour. Larger context first.
pub(super) async fn free_models(app: &App) -> Vec<Model> {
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
            ((free && tools && text_out) || id == AUTO_FREE).then(|| Model { id: id.to_string(), name: clean_name(m["name"].as_str().unwrap_or(id)), ctx: m["context_length"].as_i64().unwrap_or(0) })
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
            if c.1.is_empty() { vec![Model { id: AUTO_FREE.into(), name: "Auto".into(), ctx: 0 }] } else { c.1.clone() }
        }
    }
}

pub async fn models(State(app): State<App>) -> Response {
    let list = free_models(&app).await;
    let configured = crate::keys::get("OPENROUTER_API_KEY").is_some();
    let rows: Vec<Value> = list.iter().map(|m| json!({ "id": m.id, "name": if m.id == AUTO_FREE { "Auto".to_string() } else { m.name.clone() }, "ctx": m.ctx })).collect();
    ([("content-type", "application/json"), ("cache-control", "no-store")], json!({ "models": rows, "default": rows.first().map(|m| m["id"].clone()), "configured": configured }).to_string()).into_response()
}

pub(super) async fn chat_once(app: &App, key: &str, model: &str, messages: &[Value], tools: Option<&[Value]>, timeout: u64) -> Result<Value, String> {
    let mut body = json!({ "model": model, "messages": messages, "max_tokens": 4000, "temperature": 0.3 });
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
    // Through the free router the model that really answered is named in the reply.
    let real = v["model"].as_str().unwrap_or(model).to_string();
    let mut msg = msg;
    msg["_model"] = json!(real);
    Ok(msg)
}

/// "NVIDIA: Nemotron 3 Ultra (free)" shows as "NVIDIA: Nemotron 3 Ultra": every model here is free, so the tag says nothing.
fn clean_name(n: &str) -> String {
    let t = n.trim();
    let t = t.strip_suffix("(free)").or_else(|| t.strip_suffix("(Free)")).unwrap_or(t);
    t.trim_end().to_string()
}

#[cfg(test)]
mod name_tests {
    #[test]
    fn free_tag_is_dropped() {
        assert_eq!(super::clean_name("NVIDIA: Nemotron 3 Ultra (free)"), "NVIDIA: Nemotron 3 Ultra");
        assert_eq!(super::clean_name("Liquid: LFM 7B"), "Liquid: LFM 7B");
    }
}
