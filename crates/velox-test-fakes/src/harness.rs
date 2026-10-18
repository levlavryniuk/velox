//! The test Front-end: drives a real Core against the fake provider and the fake tools.

use tempfile::TempDir;
use velox_core::{
    Config, Core, Environment, Event, Events, Registry, RunOutcome, Session, SessionStore,
    SubmitError,
};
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

/// A Core wired to the fake provider and the [`tools_plugin`], with its config and its session
/// files in a tempdir.
pub struct Harness {
    /// Holds the config and the session files.
    dir: TempDir,
    /// Drives the fake provider.
    pub provider: FakeProviderHandle,
    /// What the timed fake tools logged.
    pub tool_log: ToolLog,
    core: Core,
}

impl Harness {
    /// Writes a config into a fresh tempdir and starts a Core from it, on a new session.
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
        let session = Self::store_in(&dir).create(&environment().cwd);
        Self::start(dir, session).await
    }

    /// A fresh Core on the latest session of this one, which is shut down first. The new Core
    /// has a new fake provider and tool log.
    ///
    /// # Panics
    ///
    /// Panics when there is no session to resume or the Core cannot start.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    pub async fn resumed(self) -> Self {
        let Self { dir, core, .. } = self;
        drop(core);
        let session = Self::store_in(&dir)
            .open_latest(&environment().cwd)
            .expect("open the latest session")
            .expect("a session to resume");
        Self::start(dir, session).await
    }

    fn store_in(dir: &TempDir) -> SessionStore {
        SessionStore::new(dir.path().join("sessions"))
    }

    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    async fn start(dir: TempDir, session: Session) -> Self {
        let path = dir.path().join("config.toml");
        std::fs::write(&path, CONFIG).expect("write config");
        let config = Config::load(&path).expect("load config");
        let (plugin, provider) = fake_plugin();
        let (tools, tool_log) = tools_plugin("tools");
        let registry = Registry::new().with("fake", plugin).with("tools", tools);
        let core = Core::start(config, registry, environment(), session)
            .await
            .expect("start core");
        Self {
            dir,
            provider,
            tool_log,
            core,
        }
    }

    /// The session's file as JSON values, one per line; empty before anything was written.
    ///
    /// # Panics
    ///
    /// Panics when the session directory has no file or a line is not JSON.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    #[must_use]
    pub fn session_lines(&self) -> Vec<serde_json::Value> {
        let cwd_dir = std::fs::read_dir(self.dir.path().join("sessions"))
            .ok()
            .and_then(|mut dirs| dirs.next())
            .map(|entry| entry.expect("read sessions dir").path());
        let Some(cwd_dir) = cwd_dir else {
            return Vec::new();
        };
        let files: Vec<_> = std::fs::read_dir(cwd_dir)
            .expect("read session dir")
            .map(|entry| entry.expect("read session dir entry").path())
            .collect();
        let file = files.first().expect("a session file");
        std::fs::read_to_string(file)
            .expect("read session file")
            .lines()
            .map(|line| serde_json::from_str(line).expect("session line is JSON"))
            .collect()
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

/// An [`Environment`] that never changes: working directory `/work/project`, no home directory, date `2026-10-17`.
#[must_use]
pub fn environment() -> Environment {
    Environment {
        cwd: "/work/project".into(),
        home: None,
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
