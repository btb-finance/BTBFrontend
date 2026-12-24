//! Ask: the BTB Agent chat. A person writes what they want in plain English, a language model picks from the same tools the
//! BTB connector gives outside agents, and the answer comes back with charts, steps and buttons. The model never signs
//! anything: actions end in a sign link, where the person confirms in their own wallet.
//!
//! One folder, one job per file:
//! - `config`, `labels`, `prompt`: settings, the phrase shown for each tool, the agent's instructions
//! - `models`: OpenRouter's free models and one call to a model
//! - `skills/`: one recipe per subject, added to the instructions when a question needs it
//! - `tools`: the tools the model may call and the checks it cannot talk its way past
//! - `agent`: the loop that ties them together; `exec`: one tool call; `sign`: the sign card;
//!   `finish`: the last pass over an answer; `events`: what it tells the page while it works
//! - `charts`: charts drawn from tool results; `store`: saved chats
//! - `limits`, `http`, `page`, `ui/`: who may ask, the routes, the page, its styles and script

use super::*;
use bytes::Bytes;
use std::sync::{Mutex, OnceLock};

mod agent;
mod charts;
mod config;
mod events;
mod exec;
mod finish;
mod http;
mod labels;
mod limits;
mod models;
mod page;
mod prompt;
mod sign;
mod skills;
pub(crate) mod store;
mod tools;

use {agent::*, config::*, events::*, limits::*, models::*, prompt::*, tools::*};

pub use http::{chat, chat_delete, chats, send, share, share_state, shared_data, sign_steps};
pub use models::models;
pub use page::{markup, page, script, shared_page};
