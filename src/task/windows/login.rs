//! What opens with the session: the startup programs still switched on.

use super::Outcome;
use super::agents::{self, Agent, Scope};
use crate::format;

#[derive(Debug, Clone, serde::Serialize)]
pub struct LoginItem {
    pub name: String,
    pub path: String,
    #[serde(skip)]
    agent: Agent,
}

pub fn list() -> Vec<LoginItem> {
    agents::collect()
        .into_iter()
        .filter(|agent| agent.loaded && !agent.apple && agent.scope != Scope::Daemon)
        .map(|agent| LoginItem {
            name: agent.label.clone(),
            path: format::tilde(&agent.path),
            agent,
        })
        .collect()
}

/// Stops a program from opening at login. The program itself is not touched.
pub fn remove(item: &LoginItem, dry_run: bool) -> Outcome {
    agents::switch(&item.agent, false, dry_run)
        .with(format!("undo: detox agents enable \"{}\"", item.name))
}
