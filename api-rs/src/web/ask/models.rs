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

/// Free models that did well on our own questions (asked through this agent, December 2026), best first. A part of the id
/// is enough, so a new version keeps its place. OpenRouter's own router is not among them: it also picks very small models.
const GOOD: &[&str] = &["particle-1", "glm-5", "nemotron-3.5-super", "intellect-4", "gemma-4-31b", "nemotron-3-ultra", "flint"];
/// Too small, or made for something else: only when nothing better answers.
const WEAK: &[&str] = &["lightning", "26b", "nano", "toolcall", "1.7b"];

fn rank(id: &str) -> usize {
    if let Some(i) = GOOD.iter().position(|g| id.contains(g)) {
        return i;
    }
    // A model we have not tried stands between the two lists; the router comes after everything.
    if id == AUTO_FREE { 1000 } else { WEAK.iter().position(|w| id.contains(w)).map_or(100, |i| 500 + i) }
}

fn trouble() -> &'static Mutex<HashMap<String, std::time::Instant>> {
    static T: OnceLock<Mutex<HashMap<String, std::time::Instant>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// A model that failed stands at the back of the line for a while, for everyone: two minutes when it was only full, half an
/// hour when it is gone, five minutes when it was slow or silent. The time kept is when it may come forward again.
pub(super) fn had_trouble(id: &str, why: &str) {
    let secs = if why.starts_with("429") { 120 } else if why.starts_with("404") { 1800 } else { 300 };
    let now = std::time::Instant::now();
    let mut t = trouble().lock().unwrap();
    t.retain(|_, until| *until > now);
    t.insert(id.to_string(), now + std::time::Duration::from_secs(secs));
}

/// The models for one call, at most three: OpenRouter takes the first that has room, and it counts as one call. The one
/// the person chose comes first, then from best to weakest, without those that already failed in this answer.
pub(super) fn next(list: &[Model], wanted: &str, tried: &std::collections::HashSet<String>) -> Vec<String> {
    let bad: std::collections::HashSet<String> = trouble().lock().unwrap().iter().filter(|(_, until)| **until > std::time::Instant::now()).map(|(k, _)| k.clone()).collect();
    line_up(list, wanted, &bad).into_iter().filter(|id| !tried.contains(id)).take(3).collect()
}

/// OpenRouter lets one account make 20 free calls a minute, all chats together, and a refused call counts too.
const A_MINUTE: usize = 18;

struct Line {
    sent: std::collections::VecDeque<std::time::Instant>,
    closed_until: Option<std::time::Instant>,
}

impl Line {
    /// Takes a place now (None), or says how long until one is free.
    fn take(&mut self, now: std::time::Instant) -> Option<std::time::Duration> {
        let minute = std::time::Duration::from_secs(60);
        while self.sent.front().is_some_and(|t| now.duration_since(*t) >= minute) {
            self.sent.pop_front();
        }
        if let Some(until) = self.closed_until.filter(|u| *u > now) {
            return Some(until - now);
        }
        if self.sent.len() >= A_MINUTE {
            return Some(minute - now.duration_since(self.sent[0]));
        }
        self.sent.push_back(now);
        None
    }
}

fn line() -> &'static Mutex<Line> {
    static L: OnceLock<Mutex<Line>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(Line { sent: Default::default(), closed_until: None }))
}

/// A place for one call: None when it is taken, otherwise how long to wait before asking again.
pub(super) fn place() -> Option<std::time::Duration> {
    line().lock().unwrap().take(std::time::Instant::now())
}

/// OpenRouter said the minute is used up (another server may share the account): nobody calls until it starts again.
fn close_until(reset_ms: Option<i64>) {
    let wait = reset_ms.map(|r| r - chrono::Utc::now().timestamp_millis()).unwrap_or(10_000).clamp(1_000, 60_000);
    line().lock().unwrap().closed_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(wait as u64));
}

fn line_up(list: &[Model], wanted: &str, bad: &std::collections::HashSet<String>) -> Vec<String> {
    // "~maker/name-latest" is another name for a model already in the list.
    let mut ids: Vec<&String> = list.iter().map(|m| &m.id).filter(|id| !id.starts_with('~')).collect();
    ids.sort_by_key(|id| (id.as_str() == AUTO_FREE, bad.contains(*id), rank(id)));
    let first = list.iter().find(|m| m.id == wanted && m.id != AUTO_FREE).map(|m| &m.id);
    first.into_iter().chain(ids.into_iter().filter(|id| Some(*id) != first)).cloned().collect()
}

pub async fn models(State(app): State<App>) -> Response {
    let list = free_models(&app).await;
    let configured = crate::keys::get("OPENROUTER_API_KEY").is_some();
    let rows: Vec<Value> = list.iter().map(|m| json!({ "id": m.id, "name": if m.id == AUTO_FREE { "Auto".to_string() } else { m.name.clone() }, "ctx": m.ctx })).collect();
    ([("content-type", "application/json"), ("cache-control", "no-store")], json!({ "models": rows, "default": rows.first().map(|m| m["id"].clone()), "configured": configured }).to_string()).into_response()
}

/// How an error starts when no model said no, but nothing came back in time.
pub(super) const NO_ANSWER: &str = "no answer from the model";

pub(super) async fn chat_once(app: &App, key: &str, models: &[String], messages: &[Value], tools: Option<&[Value]>, timeout: u64) -> Result<Value, String> {
    let model = models.first().map(String::as_str).unwrap_or(AUTO_FREE);
    let mut body = json!({ "model": model, "models": models, "messages": messages, "max_tokens": if timeout > 60 { 12_000 } else { 4000 }, "temperature": 0.3 });
    if timeout <= 60 {
        // Short thinking: the recipes already say what to do, and people wait for the answer.
        body["reasoning"] = json!({ "effort": "low" });
    }
    if let Some(t) = tools {
        body["tools"] = json!(t);
        body["tool_choice"] = json!("auto");
    }
    let t0 = std::time::Instant::now();
    let res = app.http.post(format!("{}/chat/completions", base()))
        .bearer_auth(key).header("HTTP-Referer", "https://btb.finance").header("X-Title", "BTB Finance")
        .timeout(std::time::Duration::from_secs(timeout)).json(&body).send().await.map_err(|e| format!("{NO_ANSWER} ({})", e.without_url()))?;
    let status = res.status();
    // The time runs out while the body is read: the status is fine by then, the answer never came.
    let v: Value = res.json().await.map_err(|e| format!("{NO_ANSWER} ({e})"))?;
    tracing::debug!("ask {model} -> {} {status} in {:.1}s, {} messages, error: {}", v["model"].as_str().unwrap_or("?"), t0.elapsed().as_secs_f32(), messages.len(), v["error"].to_string().chars().take(260).collect::<String>());
    if !status.is_success() || v.get("error").is_some() {
        let m = v["error"]["message"].as_str().unwrap_or("").to_string();
        if m.contains("free-models-per-min") {
            let at = &v["error"]["metadata"]["headers"]["X-RateLimit-Reset"];
            close_until(at.as_i64().or_else(|| at.as_str()?.parse().ok()));
        }
        return Err(format!("{}{}", status.as_u16(), if m.is_empty() { String::new() } else { format!(" {m}") }));
    }
    let msg = v["choices"][0]["message"].clone();
    if msg.is_null() {
        return Err("empty answer".into());
    }
    // Through the free router the model that really answered is named in the reply.
    let real = v["model"].as_str().unwrap_or(model).to_string();
    // Those named before the one that answered had no room.
    if let Some(i) = models.iter().position(|m| *m == real) {
        models[..i].iter().for_each(|m| had_trouble(m, "429"));
    }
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
    use super::*;

    #[test]
    fn the_minute_is_never_overrun() {
        let t0 = std::time::Instant::now();
        let at = |s: u64| t0 + std::time::Duration::from_secs(s);
        let mut l = Line { sent: Default::default(), closed_until: None };
        assert!((0..A_MINUTE as u64).all(|i| l.take(at(i)).is_none()));
        assert_eq!(l.take(at(20)).map(|d| d.as_secs()), Some(40), "until the first call is a minute old");
        assert!(l.take(at(60)).is_none());
        l.closed_until = Some(at(300));
        assert_eq!(l.take(at(200)).map(|d| d.as_secs()), Some(100));
    }

    #[test]
    fn auto_starts_with_a_strong_model_that_is_working() {
        let m = |id: &str| Model { id: id.into(), name: id.into(), ctx: 1 };
        let list = [m(AUTO_FREE), m("liquid/lfm-3-1.7b:free"), m("new/unknown:free"), m("~z-ai/glm-latest:free"), m("z-ai/glm-5.3:free"), m("particle-ai/particle-1:free")];
        let none = Default::default();
        assert_eq!(line_up(&list, AUTO_FREE, &none), ["particle-ai/particle-1:free", "z-ai/glm-5.3:free", "new/unknown:free", "liquid/lfm-3-1.7b:free", AUTO_FREE]);
        let bad = ["particle-ai/particle-1:free".to_string()].into_iter().collect();
        assert_eq!(line_up(&list, "", &bad)[0], "z-ai/glm-5.3:free");
        let tried = ["z-ai/glm-5.3:free".to_string()].into_iter().collect();
        assert_eq!(next(&list, "", &tried).len(), 3, "three to a call");
        assert!(!next(&list, "", &tried).contains(&"z-ai/glm-5.3:free".to_string()));
        assert_eq!(line_up(&list, "liquid/lfm-3-1.7b:free", &none)[..2], ["liquid/lfm-3-1.7b:free", "particle-ai/particle-1:free"]);
    }

    #[test]
    fn free_tag_is_dropped() {
        assert_eq!(super::clean_name("NVIDIA: Nemotron 3 Ultra (free)"), "NVIDIA: Nemotron 3 Ultra");
        assert_eq!(super::clean_name("Liquid: LFM 7B"), "Liquid: LFM 7B");
    }
}
