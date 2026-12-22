//! What the agent tells the page while it works.

use super::*;

pub(super) enum Ev {
    Thought(String),
    Action { i: usize, label: String, doing: String, state: &'static str, detail: String },
    Chart(Value),
    Card(Value),
    Done { reply: String, steps: Vec<String>, model: String, extra: Value },
    Fail(String),
}
