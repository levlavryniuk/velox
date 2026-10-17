//! The test Front-end: drives a real Core against the fake provider and the fake tools.

use tempfile::TempDir;
use velox_core::{Config, Core, Environment, Event, Events, Registry, RunOutcome, SubmitError};
use velox_protocol::Message;

use crate::provider::{FakeProviderHandle, fake_plugin};
use crate::tools::{ToolLog, tools_plugin};

const CONFIG: &str = r#"
model = "fake/fake-1"

[[plugin]]
id = "fake"

[[plugin]]
id = "tools"
"#;

/// A Core wired to the fake provider and the [`tools_plugin`], with its config in a tempdir.
pub struct Harness {
    /// Keeps the tempdir holding the config alive.
    _dir: TempDir,
    /// Drives the fake provider.
    pub provider: FakeProviderHandle,
    /// What the timed fake tools logged.
    pub tool_log: ToolLog,
    core: Core,
}

impl Harness {
    /// Writes a config into a fresh tempdir and starts a Core from it.
    ///
    /// # Panics
    ///
    /// Panics when the tempdir or the Core cannot be set up; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    pub async fn new() -> Self {
        let dir = TempDir::new().expect("create tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, CONFIG).expect("write config");
        let config = Config::load(&path).expect("load config");
        let (plugin, provider) = fake_plugin();
        let (tools, tool_log) = tools_plugin("tools");
        let registry = Registry::new().with("fake", plugin).with("tools", tools);
        let core = Core::start(config, registry, environment())
            .await
            .expect("start core");
        Self {
            _dir: dir,
            provider,
            tool_log,
            core,
        }
    }

    /// Submits input to the Core.
    ///
    /// # Errors
    ///
    /// Returns [`SubmitError::Busy`] while a run is in progress.
    pub fn submit(&self, text: &str) -> Result<Events, SubmitError> {
        self.core.submit(text)
    }
}

/// An [`Environment`] that never changes: working directory `/work/project`, date `2026-10-17`.
#[must_use]
pub fn environment() -> Environment {
    Environment {
        cwd: "/work/project".into(),
        today: || "2026-10-17".to_owned(),
    }
}

/// Collects a run's events up to and including `RunEnd`.
pub async fn collect(mut events: Events) -> Vec<Event> {
    let mut collected = Vec::new();
    while let Some(event) = events.recv().await {
        collected.push(event);
    }
    collected
}

/// One short line naming an event, for asserting the order things happened in: `run_start`,
/// `user`, `assistant`, `tool_result <id>`, `tool_start <id>`, `tool_progress <id>`,
/// `tool_end <id>`, `text_delta <text>`, `warning <text>`, `run_end completed`.
#[must_use]
pub fn describe(event: &Event) -> String {
    match event {
        Event::RunStart => "run_start".to_owned(),
        Event::Warning { text } => format!("warning {text}"),
        Event::TextDelta { text } => format!("text_delta {text}"),
        Event::ThinkingDelta { text } => format!("thinking_delta {text}"),
        Event::MessageEnd(Message::User { .. }) => "user".to_owned(),
        Event::MessageEnd(Message::Assistant(_)) => "assistant".to_owned(),
        Event::MessageEnd(Message::ToolResult { call_id, .. }) => format!("tool_result {call_id}"),
        Event::ToolStart(call) => format!("tool_start {}", call.id),
        Event::ToolProgress { id, .. } => format!("tool_progress {id}"),
        Event::ToolEnd { id, .. } => format!("tool_end {id}"),
        Event::RunEnd(RunOutcome::Completed) => "run_end completed".to_owned(),
        Event::RunEnd(RunOutcome::Failed(_)) => "run_end failed".to_owned(),
    }
}
