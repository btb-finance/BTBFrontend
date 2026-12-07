//! What the agent tells the page while it works.

use super::*;

pub(super) enum Ev {
    Thought(String),
    Action { i: usize, label: String, doing: String, state: &'static str, detail: String },
    Chart(Value),
    Plan { title: String, steps: Vec<String> },
    Progress { i: usize, state: &'static str, note: String },
    Card(Value),
    Done { reply: String, steps: Vec<String>, model: String, extra: Value },
    Fail(String),
}
