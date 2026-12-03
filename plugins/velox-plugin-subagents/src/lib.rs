//! First-party Extra: the `subagent` tool.
//!
//! The model delegates one task to a scout or a reviewer. Each call starts a child
//! `vx -p --json` with its own session, beside the parent's, and hands back only the child's final
//! answer (ADR 0006). Read-only is a rule of the subagent's prompt, not enforced.

mod activity;
mod agents;
mod card;
mod child;
mod command;
mod settings;
mod supervise;
mod tool;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use velox_sdk::{Plugin, PluginBuilder};

use crate::command::Configure;
use crate::settings::{Chosen, Settings};
use crate::tool::Subagent;

/// The plugin id, as used in `[[plugin]] id = "subagents"`.
pub const ID: &str = "subagents";

/// Set to `1` in a subagent's environment. The plugin there declares no tool, so a subagent can't
/// start subagents, and `vx` there dies with the velox that started it.
pub const NESTED: &str = "VELOX_SUBAGENT";

/// The `subagent` tool, which starts each subagent as `vx`, the velox binary at that path, and
/// starts one again that adds nothing to its conversation for `watchdog`, and the `/subagents`
/// command, which chooses each agent's model and level; neither inside a subagent.
#[must_use]
pub fn plugin(vx: PathBuf, watchdog: Duration) -> Arc<dyn Plugin> {
    // A subagent shares its parent's config, so it takes the same section, and ignores it.
    let builder = PluginBuilder::<Settings>::with_config(ID);
    if is_nested() {
        return builder.build();
    }
    let chosen = Chosen::default();
    let in_force = chosen.clone();
    builder
        .tools(move |settings: &Settings| {
            settings.check()?;
            // Each handshake (a reload too) puts the config's settings in force.
            in_force.set(settings.clone());
            Ok(vec![Subagent::new(vx.clone(), watchdog, in_force.clone())])
        })
        .command(Configure::new(chosen))
        .build()
}

/// Whether this process is a subagent.
#[must_use]
pub fn is_nested() -> bool {
    std::env::var_os(NESTED).is_some_and(|value| value == "1")
}
