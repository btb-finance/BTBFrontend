//! The plan card. For a job that needs several lookups or actions, the model first calls `make_plan` with a title and a few
//! steps. The page shows them as a card and ticks them off as the model works: each round of tool calls is one step.

use super::*;

pub(super) const NAME: &str = "make_plan";

pub(super) struct Plan {
    pub title: String,
    pub steps: Vec<String>,
    pub notes: Vec<String>,
    pub state: Vec<&'static str>,
}

impl Plan {
    /// A plan from the model's arguments: 2 to 6 short steps.
    pub fn from_args(args: &Map<String, Value>) -> Option<Plan> {
        let steps: Vec<String> = args.get("steps")?.as_array()?.iter().filter_map(|s| s.as_str()).map(|s| s.trim().chars().take(70).collect::<String>()).filter(|s| !s.is_empty()).take(6).collect();
        if steps.len() < 2 {
            return None;
        }
        let title: String = args.get("title").and_then(|t| t.as_str()).map(|t| t.trim().chars().take(60).collect()).filter(|t: &String| !t.is_empty()).unwrap_or_else(|| "Plan".into());
        let n = steps.len();
        Some(Plan { title, steps, notes: vec![String::new(); n], state: vec!["pending"; n] })
    }

    /// The card as it stands, to save with the answer.
    pub fn json(&self) -> Value {
        json!({ "title": self.title, "steps": self.steps.iter().enumerate().map(|(i, s)| json!({ "title": s, "state": self.state[i], "note": self.notes[i] })).collect::<Vec<_>>() })
    }

    pub fn mark(&mut self, i: usize, state: &'static str, note: &str) {
        if let Some(s) = self.state.get_mut(i) {
            *s = state;
            if !note.is_empty() {
                self.notes[i] = note.to_string();
            }
        }
    }
}

/// The tool definition shown to the model (it is handled here, not by the API).
pub(super) fn tool_def() -> Value {
    json!({ "type": "function", "function": { "name": NAME, "description": "Show the person a short plan before you start, for a request that needs more than one lookup or action. Give a short title and 2 to 6 steps, each under 8 words, in the order you will do them. Then do the steps with the other tools. Do not use it for a simple question.",
        "parameters": { "type": "object", "properties": {
            "title": { "type": "string", "description": "What you are doing, 3 to 6 words." },
            "steps": { "type": "array", "items": { "type": "string" }, "description": "The steps, in order." } }, "required": ["title", "steps"] } } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_needs_two_to_six_steps() {
        let mut a = Map::new();
        a.insert("title".into(), json!("Check a token"));
        a.insert("steps".into(), json!(["Find the token"]));
        assert!(Plan::from_args(&a).is_none());
        a.insert("steps".into(), json!(["Find the token", "Run the safety check", "", "Read the pools", "a", "b", "c", "d"]));
        let p = Plan::from_args(&a).expect("plan");
        assert_eq!(p.steps.len(), 6);
        assert_eq!(p.title, "Check a token");
        assert!(p.state.iter().all(|s| *s == "pending"));
    }

    #[test]
    fn marking_a_step_keeps_its_note() {
        let mut a = Map::new();
        a.insert("steps".into(), json!(["One", "Two"]));
        let mut p = Plan::from_args(&a).expect("plan");
        assert_eq!(p.title, "Plan");
        p.mark(1, "done", "8 rows");
        assert_eq!(p.json()["steps"][1]["state"], "done");
        assert_eq!(p.json()["steps"][1]["note"], "8 rows");
        p.mark(9, "done", "ignored");
    }
}
