//! The system prompt: the Core's base text followed by the sections plugins contribute.

use crate::config::GLOBAL_DIR;
use crate::event::Emitter;
use crate::hooks::Hooks;
use crate::instructions::Instructions;
use std::path::PathBuf;

/// Where the Core is running: what it tells the model and plugins, and where it keeps what they
/// ask it to.
#[derive(Debug, Clone)]
pub struct Environment {
    /// The working directory the model's tools operate in.
    pub cwd: PathBuf,
    /// The user's home directory, where the global skills and context file live; `None` means
    /// there are none.
    pub home: Option<PathBuf>,
    /// Today's local date as `YYYY-MM-DD`; asked at the start of every run, so a long session
    /// does not go stale.
    pub today: fn() -> String,
    /// The directory the Core keeps its data in, under which each plugin gets a directory of its
    /// own; `None` means plugins have none.
    pub data_dir: Option<PathBuf>,
    /// The directory the Core keeps what it can fetch again in, such as the models each provider
    /// last listed; `None` means nothing is kept.
    pub cache_dir: Option<PathBuf>,
    /// The config file the Core was started from: where favourites are saved, and what plugins
    /// are told. `None` means there is none, so a favourite cannot be saved.
    pub config_path: Option<PathBuf>,
    /// Text the caller adds after the rest of the system prompt.
    pub appended_prompt: Option<String>,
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
            home: std::env::home_dir(),
            today: || jiff::Zoned::now().date().to_string(),
            data_dir: None,
            cache_dir: None,
            config_path: None,
            appended_prompt: None,
        })
    }

    /// velox's global directory, `~/.config/velox`: the global `AGENTS.md` and `skills/`.
    pub(crate) fn global_dir(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|home| home.join(GLOBAL_DIR))
    }
}

/// Builds the system prompt for each run.
pub(crate) struct PromptPipeline {
    environment: Environment,
    instructions: Instructions,
}

impl PromptPipeline {
    pub(crate) fn new(environment: Environment, instructions: Instructions) -> Self {
        Self {
            environment,
            instructions,
        }
    }

    /// The skills and context files found around the working directory.
    pub(crate) fn instructions(&self) -> &Instructions {
        &self.instructions
    }

    /// The base prompt, every section the `system_prompt` hooks contribute in config order, the
    /// skills and the context files, then the appended prompt, separated by blank lines.
    pub(crate) async fn build(&self, hooks: &Hooks, emit: &Emitter) -> String {
        let mut parts = vec![self.base()];
        let sections = hooks.system_prompt(emit).await;
        parts.extend(sections.into_iter().map(|section| section.text));
        parts.extend(self.instructions.sections());
        parts.extend(self.environment.appended_prompt.clone());
        parts.join("\n\n")
    }

    fn base(&self) -> String {
        format!(
            "You are velox, a coding agent. You work with the user in their terminal, helping \
             with software engineering tasks through the tools you are given.\n\n\
             Text you write for the user to copy and use elsewhere, such as a message you wrote \
             or corrected for them, goes alone in a fenced code block, which they can copy \
             exactly as written.\n\n\
             Current working directory: {}\n\
             Current date: {}",
            self.environment.cwd.display(),
            (self.environment.today)(),
        )
    }
}
