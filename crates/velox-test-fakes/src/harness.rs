//! The test Front-end: drives a real Core against the fake provider and the fake tools.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::Arc;
use tempfile::TempDir;
use velox_engine::{
    Config, Core, CredentialStore, Environment, Event, Events, ModelRef, Registry, RunOutcome,
    Selection, Session, SessionStore, Submission, SubmitError,
};
use velox_protocol::{
    AssistantMessage, Credential, DialogKind, Message, StyledLine, ThinkingLevel,
};
use velox_sdk::Plugin;

use crate::provider::{FakeProviderHandle, fake_plugin, keyed_fake_plugin};
use crate::scripted_ui::{Respond, ScriptedUi};
use crate::tools::{ToolLog, tools_plugin};

const CONFIG: &str = r#"
model = "fake/fake-1"

[retry]
attempts = 3
base_delay = "1s"
max_delay = "10s"

[[plugin]]
id = "fake"

[[plugin]]
id = "tools"
"#;

/// A plugin a harness loads besides the fake provider and the tools.
struct Extra {
    id: String,
    /// The TOML after its `[[plugin]]` entry, which gives the plugin its config.
    config: String,
    plugin: Arc<dyn Plugin>,
}

impl Extra {
    fn new(id: &str, config: &str, plugin: Arc<dyn Plugin>) -> Self {
        Self {
            id: id.to_owned(),
            config: config.to_owned(),
            plugin,
        }
    }
}

/// A Core wired to the fake provider and the [`tools_plugin`], with its config, session files
/// and credentials in a tempdir. A request is tried up to 3 times, waiting 1s, then 2s between tries.
pub struct Harness {
    /// Holds the config, the session files and the credential store.
    dir: TempDir,
    /// Whether the fake provider needs an API key.
    keyed: bool,
    /// The plugins started after the fake provider and the tools, as `(id, plugin)`.
    extra: Vec<Extra>,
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
        Self::start(dir, session, false, Vec::new()).await
    }

    /// Like [`new`](Self::new), with `plugins` loaded after the fake provider and the tools, in
    /// the order given.
    ///
    /// # Panics
    ///
    /// Panics when the tempdir or the Core cannot be set up; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    pub async fn with_plugins(plugins: Vec<(&str, Arc<dyn Plugin>)>) -> Self {
        let dir = TempDir::new().expect("create tempdir");
        let session = Self::store_in(&dir).create(&environment().cwd);
        let extra = plugins
            .into_iter()
            .map(|(id, plugin)| Extra::new(id, "", plugin))
            .collect();
        Self::start(dir, session, false, extra).await
    }

    /// Like [`with_plugins`](Self::with_plugins), with the `[plugin.config]` of each plugin given
    /// as the TOML that follows its `[[plugin]]` entry, as `(id, config, plugin)`.
    ///
    /// # Panics
    ///
    /// Panics when the tempdir or the Core cannot be set up; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    pub async fn with_configured_plugins(plugins: Vec<(&str, &str, Arc<dyn Plugin>)>) -> Self {
        let dir = TempDir::new().expect("create tempdir");
        let session = Self::store_in(&dir).create(&environment().cwd);
        let extra = plugins
            .into_iter()
            .map(|(id, config, plugin)| Extra::new(id, config, plugin))
            .collect();
        Self::start(dir, session, false, extra).await
    }

    /// Like [`new`](Self::new), but the fake provider needs an API key, and `stored` is the one
    /// in the credential store.
    ///
    /// # Panics
    ///
    /// Panics when the tempdir, the store or the Core cannot be set up; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    pub async fn keyed(stored: Credential) -> Self {
        let dir = TempDir::new().expect("create tempdir");
        Self::credential_store_in(&dir)
            .put("fake", stored)
            .await
            .expect("store the credential");
        let session = Self::store_in(&dir).create(&environment().cwd);
        Self::start(dir, session, true, Vec::new()).await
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
        let Self {
            dir,
            core,
            keyed,
            extra,
            ..
        } = self;
        drop(core);
        let session = Self::store_in(&dir)
            .open_latest(&environment().cwd)
            .expect("open the latest session")
            .expect("a session to resume");
        Self::start(dir, session, keyed, extra).await
    }

    fn credential_store_in(dir: &TempDir) -> CredentialStore {
        CredentialStore::new(dir.path().join("credentials.json"))
    }

    fn data_dir_in(dir: &TempDir) -> std::path::PathBuf {
        dir.path().join("data")
    }

    fn store_in(dir: &TempDir) -> SessionStore {
        SessionStore::new(dir.path().join("sessions"))
    }

    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    async fn start(dir: TempDir, session: Session, keyed: bool, extra: Vec<Extra>) -> Self {
        let path = dir.path().join("config.toml");
        let mut source = CONFIG.to_owned();
        for Extra { id, config, .. } in &extra {
            writeln!(source, "\n[[plugin]]\nid = \"{id}\"\n{config}").expect("write to a string");
        }
        std::fs::write(&path, source).expect("write config");
        let config = Config::load(&path).expect("load config");
        let (plugin, provider) = if keyed {
            keyed_fake_plugin()
        } else {
            fake_plugin()
        };
        let (tools, tool_log) = tools_plugin("tools");
        let registry = extra.iter().fold(
            Registry::new().with("fake", plugin).with("tools", tools),
            |registry, extra| registry.with(extra.id.as_str(), Arc::clone(&extra.plugin)),
        );
        let credentials = Self::credential_store_in(&dir);
        let environment = Environment {
            data_dir: Some(Self::data_dir_in(&dir)),
            config_path: Some(path),
            ..environment()
        };
        let core = Core::start(config, registry, environment, session, credentials)
            .await
            .expect("start core")
            .with_session_store(Self::store_in(&dir));
        core.await_model().await.expect("list the models");
        Self {
            dir,
            keyed,
            extra,
            provider,
            tool_log,
            core,
        }
    }

    /// The data directory the Core was started with, which holds each plugin's own.
    #[must_use]
    pub fn data_dir(&self) -> std::path::PathBuf {
        Self::data_dir_in(&self.dir)
    }

    /// The config file the Core was started from, which is where it saves favourites.
    #[must_use]
    pub fn config_path(&self) -> std::path::PathBuf {
        self.dir.path().join("config.toml")
    }

    /// The credential stored for the fake provider.
    #[must_use]
    pub fn stored_credential(&self) -> Option<Credential> {
        self.stored_credential_of("fake")
    }

    /// The credential stored for `provider`.
    ///
    /// # Panics
    ///
    /// Panics when the store cannot be read; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    #[must_use]
    pub fn stored_credential_of(&self, provider: &str) -> Option<Credential> {
        Self::credential_store_in(&self.dir)
            .get(provider)
            .expect("read the credential store")
    }

    /// The session's file; `None` before anything was written.
    ///
    /// # Panics
    ///
    /// Panics when the session directory cannot be read or has no file.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    #[must_use]
    pub fn session_file(&self) -> Option<std::path::PathBuf> {
        let cwd_dir = std::fs::read_dir(self.dir.path().join("sessions"))
            .ok()
            .and_then(|mut dirs| dirs.next())
            .map(|entry| entry.expect("read sessions dir").path())?;
        let file = std::fs::read_dir(cwd_dir)
            .expect("read session dir")
            .map(|entry| entry.expect("read session dir entry").path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "jsonl")
            })
            .expect("a session file");
        Some(file)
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
        let Some(file) = self.session_file() else {
            return Vec::new();
        };
        std::fs::read_to_string(file)
            .expect("read session file")
            .lines()
            .map(|line| serde_json::from_str(line).expect("session line is JSON"))
            .collect()
    }

    /// The messages in the session's file, in order; empty before anything was written.
    ///
    /// # Panics
    ///
    /// Panics when a message line is not a [`Message`]; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    #[must_use]
    pub fn session_messages(&self) -> Vec<Message> {
        self.session_lines()
            .into_iter()
            .filter_map(|mut line| {
                let message = line.get_mut("message")?.take();
                Some(serde_json::from_value(message).expect("a message line is a Message"))
            })
            .collect()
    }

    /// The store the session files are in, for a test that opens or lists them itself.
    #[must_use]
    pub fn session_store(&self) -> SessionStore {
        Self::store_in(&self.dir)
    }

    /// The Core under test, for a Front-end that drives it itself.
    #[must_use]
    pub fn core(&self) -> &Core {
        &self.core
    }

    /// The Core and the provider handle together, so a test can run a Front-end on the Core
    /// while answering the provider's requests.
    pub fn parts(&mut self) -> (&Core, &mut FakeProviderHandle) {
        (&self.core, &mut self.provider)
    }

    /// Stands in for the user at the Core's UI points, on a Front-end that draws every kind of
    /// dialog, who responds to the dialogs plugins open as `script` says. Present the Core with
    /// this or with a Front-end, not both.
    ///
    /// # Panics
    ///
    /// Panics when a Front-end already took the Core's UI; this is test support.
    pub fn script_ui(&self, script: impl IntoIterator<Item = Respond>) -> ScriptedUi {
        self.script_ui_drawing(&DialogKind::ALL, script)
    }

    /// Like [`script_ui`](Self::script_ui), on a Front-end that draws only the dialogs of kinds
    /// `draws`.
    ///
    /// # Panics
    ///
    /// Panics when a Front-end already took the Core's UI; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a harness used twice should fail the test loudly"
    )]
    pub fn script_ui_drawing(
        &self,
        draws: &[DialogKind],
        script: impl IntoIterator<Item = Respond>,
    ) -> ScriptedUi {
        let ui = self
            .core
            .take_ui(draws)
            .expect("the Core's UI is not taken yet");
        ScriptedUi::new(ui, script)
    }

    /// Submits input to the Core.
    ///
    /// # Errors
    ///
    /// Returns [`SubmitError::Busy`] while a run is in progress.
    pub fn submit(&self, submission: impl Into<Submission>) -> Result<Events, SubmitError> {
        self.core.submit(submission)
    }
}

/// The fake provider's model `model` at `level`, as a user would stage it for their next message.
///
#[must_use]
pub fn fake_selection(model: &str, level: ThinkingLevel) -> Selection {
    Selection {
        model: ModelRef {
            provider: "fake".to_owned(),
            model: model.to_owned(),
        },
        level,
    }
}

/// A Core on an ephemeral session with the fake provider, the fake tools and `plugins`, in that
/// order. `settings` is top-level config, such as a `[hooks]` table, and `entries` the
/// `[[plugin]]` entries of `plugins`, which a test writes itself to give them config.
///
/// # Panics
///
/// Panics when the config is invalid or the Core cannot start; this is test support.
#[expect(
    clippy::expect_used,
    reason = "test support: a broken setup should fail the test loudly"
)]
pub async fn start_core(
    settings: &str,
    entries: &str,
    plugins: Vec<(&str, Arc<dyn Plugin>)>,
) -> (Core, FakeProviderHandle) {
    let source = format!(
        "model = \"fake/fake-1\"\n{settings}\n\
         [[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"tools\"\n{entries}"
    );
    let dir = TempDir::new().expect("create tempdir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).expect("write config");
    let (fake, provider) = fake_plugin();
    let registry = plugins.into_iter().fold(
        Registry::new()
            .with("fake", fake)
            .with("tools", tools_plugin("tools").0),
        |registry, (id, plugin)| registry.with(id, plugin),
    );
    let core = Core::start(
        Config::load(&path).expect("load config"),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .expect("start core");
    core.await_model().await.expect("list the models");
    (core, provider)
}

/// An [`Environment`] that never changes: working directory `/work/project`, no home directory, date `2026-10-17`.
#[must_use]
pub fn environment() -> Environment {
    Environment {
        cwd: "/work/project".into(),
        home: None,
        today: || "2026-10-17".to_owned(),
        data_dir: None,
        cache_dir: None,
        config_path: None,
        appended_prompt: None,
    }
}

/// A credential store with nothing in it, which no test writes to.
#[must_use]
pub fn no_credentials() -> CredentialStore {
    CredentialStore::new("/nonexistent/velox-test/credentials.json")
}

/// Collects a run's events up to and including `RunEnd`.
pub async fn collect(mut events: Events) -> Vec<Event> {
    let mut collected = Vec::new();
    while let Some(event) = events.recv().await {
        collected.push(event);
    }
    collected
}

/// Receives events until one is described (see [`describe`]) as `wanted`, and returns what
/// the events before it were described as.
///
/// # Panics
///
/// Panics when the run ends first; this is test support.
#[expect(
    clippy::panic,
    reason = "test support: a run that never reaches the moment a test waits for should fail it"
)]
pub async fn until(events: &mut Events, wanted: &str) -> Vec<String> {
    let mut seen = Vec::new();
    while let Some(event) = events.recv().await {
        let described = describe(&event);
        if described == wanted {
            return seen;
        }
        seen.push(described);
    }
    panic!("the run ended before `{wanted}`: {seen:?}");
}

/// [`describe`] for each of `events`.
#[must_use]
pub fn describe_all(events: &[Event]) -> Vec<String> {
    events.iter().map(describe).collect()
}

/// The tool results of `messages`, as `(call id, is_error, text)`.
#[must_use]
pub fn tool_results(messages: &[Message]) -> Vec<(String, bool, String)> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult { call_id, result } => {
                Some((call_id.clone(), result.is_error, result.text()))
            }
            Message::User { .. } | Message::AgentNotice { .. } | Message::Assistant(_) => None,
        })
        .collect()
}

/// The assistant messages of a run's events, in order.
#[must_use]
pub fn assistant_messages(events: &[Event]) -> Vec<&AssistantMessage> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::MessageEnd(Message::Assistant(message)) => Some(message),
            Event::RunStart
            | Event::Warning { .. }
            | Event::TextDelta { .. }
            | Event::ThinkingDelta { .. }
            | Event::MessageEnd(
                Message::User { .. } | Message::AgentNotice { .. } | Message::ToolResult { .. },
            )
            | Event::ToolStart { .. }
            | Event::ToolProgress { .. }
            | Event::ToolEnd { .. }
            | Event::RunEnd(_) => None,
        })
        .collect()
}

/// One short line naming an event, for asserting the order things happened in: `run_start`,
/// `user`, `agent_notice`, `assistant`, `tool_result <id>`, `tool_start <id>`, `tool_progress <id>`,
/// `tool_end <id>`, `text_delta <text>`, `warning <text>`, `run_end completed`, `run_end aborted`,
/// `run_end failed`.
#[must_use]
pub fn describe(event: &Event) -> String {
    match event {
        Event::RunStart => "run_start".to_owned(),
        Event::Warning { text } => format!("warning {text}"),
        Event::TextDelta { text } => format!("text_delta {text}"),
        Event::ThinkingDelta { text } => format!("thinking_delta {text}"),
        Event::MessageEnd(Message::User { .. }) => "user".to_owned(),
        Event::MessageEnd(Message::AgentNotice { .. }) => "agent_notice".to_owned(),
        Event::MessageEnd(Message::Assistant(_)) => "assistant".to_owned(),
        Event::MessageEnd(Message::ToolResult { call_id, .. }) => format!("tool_result {call_id}"),
        Event::ToolStart { call, .. } => format!("tool_start {}", call.id),
        Event::ToolProgress { id, .. } => format!("tool_progress {id}"),
        Event::ToolEnd { id, .. } => format!("tool_end {id}"),
        Event::RunEnd(RunOutcome::Completed) => "run_end completed".to_owned(),
        Event::RunEnd(RunOutcome::Aborted) => "run_end aborted".to_owned(),
        Event::RunEnd(RunOutcome::Failed(_)) => "run_end failed".to_owned(),
    }
}

/// Whether `messages` is a transcript every provider API accepts: each tool call is answered
/// by a result right after its assistant message, in call order, and nothing else is a result.
///
/// # Errors
///
/// Describes the first message that breaks the rule.
pub fn check_transcript(messages: &[Message]) -> Result<(), String> {
    let mut unanswered: Vec<&str> = Vec::new();
    let mut seen = HashSet::new();
    for (index, message) in messages.iter().enumerate() {
        match message {
            Message::ToolResult { call_id, .. } => {
                if unanswered.first() != Some(&call_id.as_str()) {
                    return Err(format!(
                        "message {index}: result for `{call_id}` is not the next call's"
                    ));
                }
                unanswered.remove(0);
            }
            Message::User { .. } | Message::AgentNotice { .. } | Message::Assistant(_)
                if !unanswered.is_empty() =>
            {
                return Err(format!(
                    "message {index}: calls {unanswered:?} are unanswered before it"
                ));
            }
            Message::User { .. } | Message::AgentNotice { .. } => {}
            Message::Assistant(assistant) => {
                unanswered = assistant
                    .tool_calls()
                    .map(|call| call.id.as_str())
                    .collect();
                if let Some(repeated) = unanswered.iter().find(|id| !seen.insert(**id)) {
                    return Err(format!("message {index}: call id `{repeated}` repeats"));
                }
            }
        }
    }
    if unanswered.is_empty() {
        Ok(())
    } else {
        Err(format!("calls {unanswered:?} are never answered"))
    }
}

/// The text of each line, without its styling.
#[must_use]
pub fn plain(lines: &[StyledLine]) -> Vec<String> {
    lines
        .iter()
        .map(|line| line.spans.iter().map(|span| span.text.as_str()).collect())
        .collect()
}
