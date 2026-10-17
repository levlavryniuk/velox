//! The system prompt: the Core's base text followed by the sections plugins contribute.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::mpsc::UnboundedSender;
use velox_plugin::Plugin;

use crate::event::{Event, send};

/// What the Core tells the model about where it is running.
#[derive(Debug, Clone)]
pub struct Environment {
    /// The working directory the model's tools operate in.
    pub cwd: PathBuf,
    /// Today's local date as `YYYY-MM-DD`; asked at the start of every run, so a long session
    /// does not go stale.
    pub today: fn() -> String,
}

impl Environment {
    /// The process's working directory and the system clock.
    ///
    /// # Errors
    ///
    /// Returns the error from reading the working directory.
    pub fn detect() -> std::io::Result<Self> {
        Ok(Self {
            cwd: std::env::current_dir()?,
            today: || jiff::Zoned::now().date().to_string(),
        })
    }
}

/// A plugin subscribed to the `system_prompt` hook.
pub(crate) struct PromptHook {
    pub(crate) owner: String,
    pub(crate) plugin: Arc<dyn Plugin>,
}

/// Builds the system prompt for each run.
pub(crate) struct PromptPipeline {
    environment: Environment,
    hooks: Vec<PromptHook>,
}

impl PromptPipeline {
    pub(crate) fn new(environment: Environment, hooks: Vec<PromptHook>) -> Self {
        Self { environment, hooks }
    }

    /// The base prompt, then every subscribed plugin's sections in config order, separated by
    /// blank lines.
    ///
    /// A plugin whose hook fails is left out of this run and the Front-end is told.
    pub(crate) async fn build(&self, events: &UnboundedSender<Event>) -> String {
        let mut parts = vec![self.base()];
        for hook in &self.hooks {
            match hook.plugin.system_prompt().await {
                Ok(sections) => parts.extend(sections.into_iter().map(|section| section.text)),
                Err(error) => send(
                    events,
                    Event::Warning {
                        text: format!(
                            "plugin `{}`: system_prompt hook failed, its sections are left out of this run: {error}",
                            hook.owner
                        ),
                    },
                ),
            }
        }
        parts.join("\n\n")
    }

    fn base(&self) -> String {
        format!(
            "You are velox, a coding agent. You work with the user in their terminal, helping \
             with software engineering tasks through the tools you are given.\n\n\
             Be concise and direct. When you change something, say what and why. When a request \
             is ambiguous, ask rather than guess.\n\n\
             Current working directory: {}\n\
             Current date: {}",
            self.environment.cwd.display(),
            (self.environment.today)(),
        )
    }
}
