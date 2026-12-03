//! The `subagent` tool through the `Plugin` trait, against a fake `vx`: a bash script that records
//! how it was started and plays a scripted run for each start.

#![cfg(test)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;
use velox_plugin_subagents::plugin;
use velox_sdk::{
    ActiveModel, Answer, AssistantBlock, AssistantMessage, AvailableModel, BoxFuture, Cancel,
    CommandCx, CoreHandle, CoreLink, CoreRequest, Cost, Dialog, DialogOutcome, DisplayRequest,
    HostInfo, InitializeParams, Manifest, Message, Model, Origin, PROTOCOL_VERSION, Plugin,
    PluginError, Role, StopReason, StyledLine, ThinkingLevel, ToolCall, ToolCx, ToolOutput,
    ToolResult, Usage,
};
use velox_test_fakes::plain;

const TASK: &str = "Find where retries are decided.\nLook in the engine first.";

/// What one start of a fake `vx` does: prints `lines`, then runs the bash in `then`.
struct Run<'a> {
    lines: Vec<String>,
    then: &'a str,
}

/// A run that prints `lines` and then runs `then`.
fn run(lines: Vec<String>, then: &str) -> Run<'_> {
    Run { lines, then }
}

/// A `vx` that records its arguments and stdin for each start, and its working directory,
/// `VELOX_SUBAGENT` and pid, then plays the run of that start: the last run plays for every start
/// after it.
struct FakeVx {
    dir: TempDir,
}

impl FakeVx {
    fn starts(runs: &[Run<'_>]) -> Self {
        let dir = TempDir::new().unwrap();
        for (index, run) in runs.iter().enumerate() {
            let start = index + 1;
            let out: String = run
                .lines
                .iter()
                .flat_map(|line| [line.as_str(), "\n"])
                .collect();
            std::fs::write(dir.path().join(format!("out.{start}")), out).unwrap();
            std::fs::write(dir.path().join(format!("then.{start}")), run.then).unwrap();
        }
        let script = format!(
            r#"#!/bin/bash
rec='{}'
n=1
while [ -e "$rec/args.$n" ]; do n=$((n + 1)); done
printf '%s\0' "$@" > "$rec/args.$n"
cat > "$rec/stdin.$n"
pwd -P > "$rec/cwd"
printf '%s' "$VELOX_SUBAGENT" > "$rec/nested"
echo $$ > "$rec/pid"
r=$(( n < {runs} ? n : {runs} ))
cat "$rec/out.$r"
. "$rec/then.$r"
"#,
            dir.path().display(),
            runs = runs.len(),
        );
        let vx = dir.path().join("vx");
        std::fs::write(&vx, script).unwrap();
        std::fs::set_permissions(&vx, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        Self { dir }
    }

    /// A `vx` that prints `lines` and runs `then` on every start.
    fn new(lines: &[String], then: &str) -> Self {
        Self::starts(&[run(lines.to_vec(), then)])
    }

    /// A `vx` that answers `text` and exits 0.
    fn answering(text: &str) -> Self {
        Self::new(&[user(TASK), says(text)], "")
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("vx")
    }

    fn recorded(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    /// The arguments of the first start.
    fn args(&self) -> Vec<String> {
        self.args_of(1)
    }

    fn args_of(&self, start: usize) -> Vec<String> {
        self.recorded(&format!("args.{start}"))
            .split_terminator('\0')
            .map(str::to_owned)
            .collect()
    }

    fn stdin_of(&self, start: usize) -> String {
        self.recorded(&format!("stdin.{start}"))
    }

    /// How many times it was started.
    fn started(&self) -> usize {
        std::fs::read_dir(self.dir.path())
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("args.")
            })
            .count()
    }

    /// Whether the process of its last start has ended.
    fn has_ended(&self) -> bool {
        let pid: i32 = self.recorded("pid").trim().parse().unwrap();
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err()
    }
}

/// A `--json` line for the user's message.
fn user(text: &str) -> String {
    serde_json::to_string(&Message::user(text)).unwrap()
}

/// A `--json` line for an assistant message that says `text`.
fn says(text: &str) -> String {
    turn(text, StopReason::Stop)
}

/// A `--json` line for an assistant message that says `text` and asks for tools.
fn asks_for_tools(text: &str) -> String {
    turn(text, StopReason::ToolUse)
}

/// `count` turns that ask for tools.
fn tool_turns(count: usize) -> Vec<String> {
    (1..=count)
        .map(|turn| asks_for_tools(&format!("turn {turn}")))
        .collect()
}

fn turn(text: &str, stop_reason: StopReason) -> String {
    assistant(
        vec![AssistantBlock::Text {
            text: text.to_owned(),
        }],
        None,
        stop_reason,
    )
}

/// A `--json` line for an assistant message that says `text` and used `usage`.
fn says_spending(text: &str, usage: Usage) -> String {
    assistant(
        vec![AssistantBlock::Text {
            text: text.to_owned(),
        }],
        Some(usage),
        StopReason::Stop,
    )
}

/// A `--json` line for a turn that calls tools, each as `(id, name, args)`, and used `usage`.
fn calls(calls: &[(&str, &str, Value)], usage: Usage) -> String {
    let content = calls
        .iter()
        .map(|(id, name, args)| {
            AssistantBlock::ToolCall(ToolCall {
                id: (*id).to_owned(),
                name: (*name).to_owned(),
                args: args.clone(),
            })
        })
        .collect();
    assistant(content, Some(usage), StopReason::ToolUse)
}

fn assistant(
    content: Vec<AssistantBlock>,
    usage: Option<Usage>,
    stop_reason: StopReason,
) -> String {
    serde_json::to_string(&Message::Assistant(AssistantMessage {
        content,
        origin: Origin {
            provider: "local".to_owned(),
            model: "llama".to_owned(),
        },
        usage,
        stop_reason,
    }))
    .unwrap()
}

/// A `--json` line for the result of call `id`: a success, or an error when not `ok`.
fn result(id: &str, ok: bool) -> String {
    let result = if ok {
        ToolResult::success(ToolOutput::text("fine"))
    } else {
        ToolResult::error("no such file")
    };
    serde_json::to_string(&Message::ToolResult {
        call_id: id.to_owned(),
        result,
    })
    .unwrap()
}

/// 1000 tokens in and 100 out that cost `dollars`, or nothing when the model has no price.
fn used(dollars: Option<f64>) -> Usage {
    Usage {
        input: 1000,
        output: 100,
        cost: dollars.map(|dollars| Cost {
            input: dollars,
            ..Cost::default()
        }),
        ..Usage::default()
    }
}

/// What the call reports its models cost.
fn dollars(result: &ToolResult) -> Option<f64> {
    result.usage?.cost.map(|cost| cost.total())
}

/// The part of the Core the plugin asks: where it runs, the active model and the models on
/// offer, and the user, who answers each select with the next of their answers.
struct Host {
    cwd: PathBuf,
    session_file: Option<PathBuf>,
    config_path: Option<PathBuf>,
    user: Arc<User>,
}

/// The user of a parent, and what the plugin saved as its config.
#[derive(Default)]
struct User {
    /// The index each select is answered with, in turn; a select with none left is cancelled.
    answers: Mutex<Vec<usize>>,
    /// Each select asked, as its title and options.
    asked: Mutex<Vec<(String, Vec<String>)>>,
    /// Each config the plugin saved.
    saved: Mutex<Vec<Value>>,
}

/// A model of the `local` provider, at the thinking levels `levels`.
fn local(id: &str, levels: &[ThinkingLevel]) -> Model {
    Model {
        id: id.to_owned(),
        name: id.to_owned(),
        context_window: 8000,
        max_output: 1000,
        input: Vec::new(),
        thinking_levels: levels.to_vec(),
        cost: None,
    }
}

/// The session's model.
fn llama() -> Model {
    local("llama", &[ThinkingLevel::Off, ThinkingLevel::High])
}

/// What the providers offer: the session's `local/llama`, and `local/qwen`.
fn offered() -> Vec<AvailableModel> {
    [
        llama(),
        local("qwen", &[ThinkingLevel::Off, ThinkingLevel::Low]),
    ]
    .map(|model| AvailableModel {
        provider: "local".to_owned(),
        model,
    })
    .to_vec()
}

impl CoreLink for Host {
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<Value, PluginError>> {
        Box::pin(async move {
            match request {
                CoreRequest::Info => Ok(serde_json::to_value(HostInfo {
                    cwd: self.cwd.clone(),
                    velox_version: "0".to_owned(),
                    plugins: vec!["subagents".to_owned()],
                    session_generation: 0,
                    data_dir: None,
                    session_file: self.session_file.clone(),
                    config_path: self.config_path.clone(),
                })
                .unwrap()),
                CoreRequest::Model => Ok(serde_json::to_value(ActiveModel {
                    provider: "local".to_owned(),
                    model: llama(),
                    thinking: ThinkingLevel::High,
                })
                .unwrap()),
                CoreRequest::Models => Ok(serde_json::to_value(offered()).unwrap()),
                CoreRequest::Ask {
                    dialog: Dialog::Select { title, options },
                    ..
                } => {
                    self.user.asked.lock().unwrap().push((title, options));
                    let mut answers = self.user.answers.lock().unwrap();
                    let outcome = if answers.is_empty() {
                        DialogOutcome::Cancelled
                    } else {
                        DialogOutcome::Answered {
                            value: Answer::Select {
                                index: answers.remove(0),
                            },
                        }
                    };
                    Ok(serde_json::to_value(outcome).unwrap())
                }
                CoreRequest::SetConfig { config } => {
                    self.user.saved.lock().unwrap().push(config);
                    Ok(Value::Null)
                }
                other @ (CoreRequest::Messages { .. }
                | CoreRequest::Entries
                | CoreRequest::SendMessage { .. }
                | CoreRequest::Abort
                | CoreRequest::AppendEntry { .. }
                | CoreRequest::Ask { .. }
                | CoreRequest::NotifyUser { .. }
                | CoreRequest::NotifyAgent { .. }
                | CoreRequest::NotifyLogin { .. }
                | CoreRequest::SetStatus { .. }
                | CoreRequest::SetWidget { .. }) => Err(PluginError::new(format!(
                    "not a call of this test: {other:?}"
                ))),
            }
        })
    }
}

/// Where a parent runs: its working directory, and its session file and config when it has them.
struct Parent {
    dir: TempDir,
    saved: bool,
    watchdog: Duration,
    /// The plugin's `[plugin.config]`.
    config: Value,
    user: Arc<User>,
}

impl Parent {
    fn saved() -> Self {
        Self {
            // Long, so that the paths of its subagents' sessions are longer than a card's lines.
            dir: TempDir::with_prefix("a-parent-in-a-directory-named-at-some-length-").unwrap(),
            saved: true,
            watchdog: Duration::from_secs(30),
            config: json!({}),
            user: Arc::default(),
        }
    }

    fn ephemeral() -> Self {
        Self {
            saved: false,
            ..Self::saved()
        }
    }

    /// The same parent, whose subagents may go quiet for `watchdog`.
    fn with_watchdog(self, watchdog: Duration) -> Self {
        Self { watchdog, ..self }
    }

    /// The same parent, with `config` as the plugin's `[plugin.config]`.
    fn configured(self, config: Value) -> Self {
        Self { config, ..self }
    }

    /// The same parent, whose user answers each select with the next of `answers`.
    fn answering(self, answers: &[usize]) -> Self {
        *self.user.answers.lock().unwrap() = answers.to_vec();
        self
    }

    fn cwd(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn session_file(&self) -> PathBuf {
        self.cwd().join("2026-12-03_parent.jsonl")
    }

    fn config_path(&self) -> PathBuf {
        self.cwd().join("config.toml")
    }

    async fn load(&self, vx: &FakeVx) -> (Arc<dyn Plugin>, Manifest) {
        let plugin = plugin(vx.path(), self.watchdog);
        plugin.connect(CoreHandle::new(Arc::new(Host {
            cwd: self.cwd(),
            session_file: self.saved.then(|| self.session_file()),
            config_path: self.saved.then(|| self.config_path()),
            user: Arc::clone(&self.user),
        })));
        let manifest = plugin
            .initialize(InitializeParams {
                protocol: PROTOCOL_VERSION.to_owned(),
                config: self.config.clone(),
            })
            .await
            .unwrap();
        (plugin, manifest)
    }

    async fn delegate(&self, vx: &FakeVx, cancel: Cancel) -> ToolResult {
        let (plugin, _) = self.load(vx).await;
        delegate_to(&plugin, cancel, |_| {}).await
    }

    /// Delegates [`TASK`] to a scout: the result, and every progress the call reported.
    async fn delegate_watching(
        &self,
        vx: &FakeVx,
        cancel: Cancel,
    ) -> (ToolResult, Vec<ToolOutput>) {
        let (plugin, _) = self.load(vx).await;
        let progress = Arc::new(Mutex::new(Vec::new()));
        let reported = Arc::clone(&progress);
        let result = delegate_to(&plugin, cancel, move |output: ToolOutput| {
            reported.lock().unwrap().push(output);
        })
        .await;
        let progress = progress.lock().unwrap().clone();
        (result, progress)
    }
}

/// Delegates [`TASK`] to `plugin`'s scout, reporting progress to `on_progress`.
async fn delegate_to(
    plugin: &Arc<dyn Plugin>,
    cancel: Cancel,
    on_progress: impl Fn(ToolOutput) + Send + Sync + 'static,
) -> ToolResult {
    let cx = ToolCx::new(cancel, on_progress).with_call_id("call_1");
    plugin
        .call_tool("subagent", json!({ "agent": "scout", "task": TASK }), &cx)
        .await
}

#[tokio::test]
async fn the_tool_offers_each_agent_by_name() {
    let (_, manifest) = Parent::saved().load(&FakeVx::answering("")).await;

    let tool = &manifest.tools[0];
    assert_eq!(tool.name, "subagent");
    assert_eq!(
        tool.parameters["properties"]["agent"]["enum"],
        json!(["scout", "reviewer"])
    );
    assert!(tool.description.contains("- scout:"));
    assert!(tool.description.contains("- reviewer:"));
}

#[tokio::test]
async fn the_child_is_vx_on_the_task_with_the_agents_prompt_and_the_active_model() {
    let parent = Parent::saved();
    let vx = FakeVx::answering("Retries are decided in retry.rs.");

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(!result.is_error, "{}", result.text());
    assert_eq!(result.text(), "Retries are decided in retry.rs.");
    let session = parent
        .cwd()
        .join("2026-12-03_parent.subagents/call_1.jsonl");
    assert_eq!(result.details["transcript"], json!(session));
    let args = vx.args();
    let prompt = &args[7];
    assert!(prompt.starts_with("# You are a subagent"), "{prompt}");
    assert!(prompt.contains("# Scout"), "{prompt}");
    assert_eq!(
        args,
        [
            "-p",
            "--json",
            "--session-file",
            session.to_str().unwrap(),
            "--config",
            parent.config_path().to_str().unwrap(),
            "--append-system-prompt",
            prompt,
            "--model",
            "local/llama",
            "--thinking",
            "high",
        ]
    );
    assert_eq!(vx.stdin_of(1), TASK);
    assert_eq!(vx.recorded("cwd").trim(), parent.cwd().to_str().unwrap());
    assert_eq!(vx.recorded("nested"), "1");
}

#[tokio::test]
async fn without_a_saved_session_the_child_keeps_one_only_for_the_call() {
    let parent = Parent::ephemeral();
    let vx = FakeVx::answering("Found it.");

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert_eq!(result.text(), "Found it.");
    assert_eq!(result.details.get("transcript"), None);
    let args = vx.args();
    assert!(!args.contains(&"--config".to_owned()), "{args:?}");
    let session = PathBuf::from(&args[3]);
    assert!(
        !session.parent().unwrap().exists(),
        "{} outlived the call",
        session.display()
    );
}

/// The `--model` and `--thinking` the first start of `vx` was given.
fn model_and_level(vx: &FakeVx) -> (String, String) {
    let args = vx.args();
    let after = |flag: &str| {
        let at = args.iter().position(|arg| arg == flag).unwrap();
        args[at + 1].clone()
    };
    (after("--model"), after("--thinking"))
}

#[tokio::test]
async fn an_agents_own_model_and_level_reach_the_child() {
    let parent = Parent::saved().configured(json!({
        "scout": { "model": "local/qwen", "thinking": "low" },
        "reviewer": { "model": "local/llama" },
    }));
    let vx = FakeVx::answering("Found it.");

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert_eq!(result.text(), "Found it.");
    assert_eq!(
        model_and_level(&vx),
        ("local/qwen".to_owned(), "low".to_owned())
    );
}

#[tokio::test]
async fn what_an_agent_leaves_unset_is_the_sessions() {
    let only_the_level = Parent::saved().configured(json!({ "scout": { "thinking": "off" } }));
    let only_the_model = Parent::saved().configured(json!({ "scout": { "model": "local/qwen" } }));
    let (first, second) = (FakeVx::answering("a"), FakeVx::answering("b"));

    only_the_level.delegate(&first, Cancel::new()).await;
    only_the_model.delegate(&second, Cancel::new()).await;

    assert_eq!(
        model_and_level(&first),
        ("local/llama".to_owned(), "off".to_owned())
    );
    assert_eq!(
        model_and_level(&second),
        ("local/qwen".to_owned(), "high".to_owned())
    );
}

#[tokio::test]
async fn a_model_that_is_not_available_fails_the_call_and_starts_no_child() {
    let parent = Parent::saved().configured(json!({ "scout": { "model": "gone/model" } }));
    let vx = FakeVx::answering("Found it.");

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(result.is_error);
    assert_eq!(
        result.text(),
        "gone/model is not available. scout's model is set in [plugin.config.scout]; \
         /subagents changes it."
    );
    assert_eq!(vx.started(), 0);
}

#[tokio::test]
async fn config_for_an_agent_there_is_none_of_fails_the_handshake() {
    let parent = Parent::saved();
    let plugin = plugin(FakeVx::answering("").path(), parent.watchdog);

    let error = plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({ "scuot": { "model": "local/qwen" } }),
        })
        .await
        .unwrap_err();

    assert_eq!(
        error.message,
        "there is no agent `scuot`; the agents are scout and reviewer"
    );
}

/// Runs `/subagents` on `plugin`.
async fn choose(plugin: &Arc<dyn Plugin>) {
    plugin
        .run_command("subagents", "", &CommandCx::new(Cancel::new()))
        .await
        .unwrap();
}

#[tokio::test]
async fn the_command_saves_an_agents_model_and_level_and_the_next_call_uses_them() {
    // The scout, then local/qwen, then low.
    let parent = Parent::saved()
        .configured(json!({ "reviewer": { "thinking": "off" } }))
        .answering(&[0, 2, 2]);
    let vx = FakeVx::answering("Found it.");
    let (plugin, manifest) = parent.load(&vx).await;

    choose(&plugin).await;
    delegate_to(&plugin, Cancel::new(), |_| {}).await;

    assert_eq!(manifest.commands[0].name, "subagents");
    assert_eq!(
        *parent.user.asked.lock().unwrap(),
        [
            (
                "Which subagent?".to_owned(),
                vec![
                    "scout: the session's model and level".to_owned(),
                    "reviewer: the session's model, thinking off".to_owned(),
                ]
            ),
            (
                "Which model should the scout run on?".to_owned(),
                vec![
                    "Same as the session".to_owned(),
                    "local/llama".to_owned(),
                    "local/qwen".to_owned(),
                ]
            ),
            (
                "Which thinking level should the scout use?".to_owned(),
                vec![
                    "Same as the session".to_owned(),
                    "off".to_owned(),
                    "low".to_owned(),
                ]
            ),
        ]
    );
    assert_eq!(
        *parent.user.saved.lock().unwrap(),
        [json!({
            "scout": { "model": "local/qwen", "thinking": "low" },
            "reviewer": { "thinking": "off" },
        })]
    );
    assert_eq!(
        model_and_level(&vx),
        ("local/qwen".to_owned(), "low".to_owned())
    );
}

#[tokio::test]
async fn same_as_the_session_clears_the_setting() {
    let parent = Parent::saved()
        .configured(json!({ "scout": { "model": "local/qwen", "thinking": "low" } }))
        .answering(&[0, 0, 0]);
    let vx = FakeVx::answering("Found it.");
    let (plugin, _) = parent.load(&vx).await;

    choose(&plugin).await;
    delegate_to(&plugin, Cancel::new(), |_| {}).await;

    assert_eq!(*parent.user.saved.lock().unwrap(), [json!({})]);
    assert_eq!(
        model_and_level(&vx),
        ("local/llama".to_owned(), "high".to_owned())
    );
}

#[tokio::test]
async fn a_command_given_up_on_saves_nothing() {
    // The scout, then no model.
    let parent = Parent::saved().answering(&[0]);
    let (plugin, _) = parent.load(&FakeVx::answering("")).await;

    choose(&plugin).await;

    assert_eq!(parent.user.asked.lock().unwrap().len(), 2);
    assert!(parent.user.saved.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_long_answer_keeps_its_head_and_says_it_was_cut() {
    let long: Vec<String> = (1..=2500).map(|n| format!("finding {n}")).collect();
    let parent = Parent::saved();

    let result = parent
        .delegate(&FakeVx::answering(&long.join("\n")), Cancel::new())
        .await;

    let text = result.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "finding 1");
    assert_eq!(lines[1999], "finding 2000");
    assert!(
        lines[2001].starts_with("[The answer was cut here: it is longer than 2000 lines or 50 KB."),
        "{}",
        lines[2001]
    );
    assert!(lines[2001].contains("call_1.jsonl"), "{}", lines[2001]);
}

#[tokio::test]
async fn a_failed_child_says_why_what_it_printed_its_last_words_and_where_its_session_is() {
    let parent = Parent::saved();
    let vx = FakeVx::new(
        &[
            user(TASK),
            says_spending("Half way there.", used(Some(0.25))),
        ],
        "echo 'provider exploded' >&2\nexit 1",
    );

    let (result, progress) = parent.delegate_watching(&vx, Cancel::new()).await;

    assert!(result.is_error);
    assert_eq!(vx.started(), 4);
    assert_eq!(dollars(&result), Some(1.0));
    insta::assert_snapshot!(running(progress.last().unwrap()).await, @r"
    ⚠ restarted (1 of 3): it exited with code 1
    ⚠ restarted (2 of 3): it exited with code 1
    ⚠ restarted (3 of 3): it exited with code 1
    turn 4 · $1.000 · _m __s · local/llama · high
    ");
    let session = parent
        .cwd()
        .join("2026-12-03_parent.subagents/call_1.jsonl");
    assert_eq!(
        result.text(),
        format!(
            "The subagent failed: it exited with code 1, after 3 restarts.\n\n\
             The end of its stderr:\nprovider exploded\n\n\
             Its last message:\nHalf way there.\n\n\
             Its session: {}",
            session.display()
        )
    );
}

#[tokio::test]
async fn a_crashed_child_is_started_again_on_its_session_and_told_to_continue() {
    let parent = Parent::saved();
    let vx = FakeVx::starts(&[
        run(vec![user(TASK), asks_for_tools("Reading.")], "exit 1"),
        run(vec![says("Retries are decided in retry.rs.")], ""),
    ]);

    let (result, progress) = parent.delegate_watching(&vx, Cancel::new()).await;

    assert_eq!(result.text(), "Retries are decided in retry.rs.");
    assert_eq!(vx.started(), 2);
    assert_eq!(vx.args_of(2), vx.args_of(1));
    assert_eq!(
        vx.stdin_of(2),
        "You were interrupted. Continue the task where you left off."
    );
    insta::assert_snapshot!(running(progress.last().unwrap()).await, @r"
    ⚠ restarted (1 of 3): it exited with code 1
    turn 2 · 0 tokens · _m __s · local/llama · high
    ");
}

#[tokio::test]
async fn a_child_that_goes_quiet_is_stopped_and_started_again_until_the_restarts_run_out() {
    let parent = Parent::saved().with_watchdog(Duration::from_millis(200));
    let vx = FakeVx::new(&[user(TASK), asks_for_tools("Reading.")], "sleep 30");

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(result.is_error);
    assert!(
        result.text().starts_with(
            "The subagent failed: it added nothing to its conversation for 200ms, after 3 restarts."
        ),
        "{}",
        result.text()
    );
    assert_eq!(vx.started(), 4);
    assert!(vx.has_ended(), "the last child is still running");
}

#[tokio::test]
async fn a_usage_config_or_credential_error_fails_at_once() {
    let parent = Parent::saved();
    let vx = FakeVx::new(
        &[],
        "echo 'vx: provider error: HTTP 401; log in again with `vx login local`' >&2\nexit 2",
    );

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(result.is_error);
    assert!(
        result.text().starts_with(
            "The subagent failed: it exited with code 2, a usage, config or credential error \
             that a restart can't fix.\n\nThe end of its stderr:\nvx: provider error: HTTP 401"
        ),
        "{}",
        result.text()
    );
    assert_eq!(vx.started(), 1);
}

#[tokio::test]
async fn an_abort_after_a_restart_stops_the_child_and_starts_no_other() {
    let parent = Parent::saved();
    let vx = FakeVx::starts(&[
        run(
            vec![
                user(TASK),
                calls(
                    &[("a", "read", json!({ "path": "a.rs" }))],
                    used(Some(0.25)),
                ),
            ],
            "exit 1",
        ),
        run(vec![], "touch \"$rec/ready\"\nsleep 30"),
    ]);
    let cancel = Cancel::new();

    let (result, ()) = tokio::join!(parent.delegate(&vx, cancel.clone()), async {
        while !vx.dir.path().join("ready").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cancel.cancel();
    });

    assert!(
        result
            .text()
            .starts_with("The subagent failed: it was cancelled."),
        "{}",
        result.text()
    );
    assert_eq!(vx.started(), 2);
    assert!(vx.has_ended(), "the child is still running");
    assert_eq!(dollars(&result), Some(0.25));
}

#[tokio::test]
async fn at_its_turn_limit_a_child_still_asking_for_tools_is_told_once_to_answer() {
    let parent = Parent::saved();
    let mut first = vec![user(TASK)];
    first.extend(tool_turns(50));
    let vx = FakeVx::starts(&[
        run(first, "sleep 30"),
        run(vec![says("Best effort: retry.rs, probably.")], ""),
    ]);

    let (result, progress) = parent.delegate_watching(&vx, Cancel::new()).await;

    assert_eq!(
        result.text(),
        "[The subagent reached its turn limit and was told to answer, so this answer may be \
         incomplete.]\n\nBest effort: retry.rs, probably."
    );
    assert_eq!(vx.started(), 2);
    assert_eq!(
        vx.stdin_of(2),
        "Turn limit reached. Don't call tools. Answer now with your best findings and say what \
         you couldn't check."
    );
    insta::assert_snapshot!(running(progress.last().unwrap()).await, @r"
    ⚠ turn limit (50) reached, asked for an answer now
    turn 51 · 0 tokens · _m __s · local/llama · high
    ");
}

#[tokio::test]
async fn the_answer_now_restart_does_not_count_toward_the_three() {
    let parent = Parent::saved();
    let mut first = vec![user(TASK)];
    first.extend(tool_turns(50));
    let vx = FakeVx::starts(&[
        run(first, "sleep 30"),
        run(vec![], "exit 1"),
        run(vec![], "exit 1"),
        run(vec![], "exit 1"),
        run(vec![says("Found it.")], ""),
    ]);

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(!result.is_error, "{}", result.text());
    assert!(result.text().ends_with("Found it."), "{}", result.text());
    assert_eq!(vx.started(), 5);
}

#[tokio::test]
async fn turns_count_across_restarts_and_asking_for_tools_after_the_limit_fails() {
    let parent = Parent::saved();
    let mut first = vec![user(TASK)];
    first.extend(tool_turns(49));
    let vx = FakeVx::starts(&[
        run(first, "exit 1"),
        run(vec![asks_for_tools("turn 50")], "sleep 30"),
        run(vec![asks_for_tools("Still looking.")], "sleep 30"),
    ]);

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(result.is_error);
    assert!(
        result.text().starts_with(
            "The subagent failed: it still asked for tools after its turn limit (50).\n\n\
             Its last message:\nStill looking."
        ),
        "{}",
        result.text()
    );
    assert_eq!(vx.started(), 3);
    assert!(vx.has_ended(), "the child is still running");
}

#[tokio::test]
async fn a_vx_that_cannot_start_fails_the_call() {
    let parent = Parent::saved();
    let vx = FakeVx::answering("");
    std::fs::remove_file(vx.path()).unwrap();

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(result.is_error);
    assert!(
        result.text().starts_with("cannot start the subagent with "),
        "{}",
        result.text()
    );
}

#[tokio::test]
async fn an_abort_kills_a_child_that_ignores_sigterm_within_the_cancel_grace() {
    let parent = Parent::saved();
    let vx = FakeVx::new(
        &[user(TASK)],
        "trap '' TERM\ntouch \"$rec/ready\"\nsleep 30",
    );
    let cancel = Cancel::new();

    let (result, cancelled_at) = tokio::join!(parent.delegate(&vx, cancel.clone()), async {
        while !vx.dir.path().join("ready").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cancel.cancel();
        Instant::now()
    });

    let took = cancelled_at.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(result.is_error);
    assert!(
        result
            .text()
            .starts_with("The subagent failed: it was cancelled."),
        "{}",
        result.text()
    );
    assert!(vx.has_ended(), "the child is still running");
}

#[tokio::test]
async fn parallel_calls_run_at_the_same_time() {
    let parent = Parent::saved();
    // Each call waits for the other to have started; run one after the other, both time out.
    let vx = FakeVx::new(
        &[user(TASK), says("met")],
        r#"touch "$rec/started.$$"
for _ in $(seq 100); do
  [ "$(ls "$rec" | grep -c '^started\.')" -ge 2 ] && exit 0
  sleep 0.05
done
exit 1"#,
    );
    let (plugin, _) = parent.load(&vx).await;
    let call = |id: &'static str| {
        let plugin = Arc::clone(&plugin);
        async move {
            let cx = ToolCx::new(Cancel::new(), |_| {}).with_call_id(id);
            plugin
                .call_tool(
                    "subagent",
                    json!({ "agent": "reviewer", "task": TASK }),
                    &cx,
                )
                .await
        }
    };

    let (first, second) = tokio::join!(call("call_a"), call("call_b"));

    assert_eq!(first.text(), "met");
    assert_eq!(second.text(), "met");
}

/// What the plugin draws for `request`.
async fn rendered(request: DisplayRequest) -> Vec<StyledLine> {
    let (plugin, _) = Parent::saved().load(&FakeVx::answering("")).await;
    plugin.display(vec![request]).await.remove(0).unwrap()
}

/// The body of a scout's card on [`TASK`] for `result`, `partial` or finished, as plain text
/// with the time taken written `_m __s`.
async fn card(result: &ToolResult, partial: bool) -> String {
    let body = rendered(DisplayRequest::Result {
        tool: "subagent".to_owned(),
        args: json!({ "agent": "scout", "task": TASK }),
        result: result.clone(),
        partial,
    })
    .await;
    plain(&body)
        .iter()
        .map(|line| calm(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The body of the card while the call had reported `progress`.
async fn running(progress: &ToolOutput) -> String {
    card(&ToolResult::success(progress.clone()), true).await
}

/// `line` with each time taken, such as `1m 05s`, written `_m __s`.
fn calm(line: &str) -> String {
    line.split(" · ")
        .map(|part| {
            let elapsed = part
                .strip_suffix('s')
                .and_then(|rest| rest.split_once("m "))
                .is_some_and(|(minutes, seconds)| {
                    [minutes, seconds]
                        .iter()
                        .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                });
            if elapsed { "_m __s" } else { part }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[tokio::test]
async fn the_card_header_is_the_agent_and_the_first_line_of_the_task_cut_to_80_characters() {
    let task = format!(
        "{}\nsecond line",
        "Find every caller of the retry policy ".repeat(4)
    );

    let header = rendered(DisplayRequest::Call {
        tool: "subagent".to_owned(),
        args: json!({ "agent": "scout", "task": task }),
    })
    .await;

    insta::assert_snapshot!(plain(&header).join("\n"), @"scout Find every caller of the retry policy Find every caller of the retry policy Fin…");
    assert_eq!(header[0].spans[0].role, Role::Accent);
    assert!(header[0].spans[0].bold);
}

/// A scout that reads a file, fails to read another and searches, then answers; each turn costs
/// `dollars`, or has no price.
fn working_scout(parent: &Parent, dollars: Option<f64>) -> FakeVx {
    let cwd = parent.cwd();
    FakeVx::new(
        &[
            user(TASK),
            calls(
                &[
                    ("a", "read", json!({ "path": cwd.join("src/retry.rs") })),
                    ("b", "read", json!({ "path": cwd.join("src/gone.rs") })),
                    ("c", "grep", json!({ "pattern": "retry", "path": "crates" })),
                ],
                used(dollars),
            ),
            result("a", true),
            result("b", false),
            result("c", true),
            says_spending("## Answer\n- in retry.rs", used(dollars)),
        ],
        "",
    )
}

/// `text` with the parent's working directory written `<cwd>`.
fn in_cwd(text: &str, parent: &Parent) -> String {
    text.replace(parent.cwd().to_str().unwrap(), "<cwd>")
}

#[tokio::test]
async fn a_running_card_shows_each_call_as_it_stands_and_what_was_spent() {
    let parent = Parent::saved();

    let (_, progress) = parent
        .delegate_watching(&working_scout(&parent, Some(0.25)), Cancel::new())
        .await;

    // After the user's message, the turn that calls, and the first two results.
    insta::assert_snapshot!(running(&progress[3]).await, @r"
    ✓ read src/retry.rs
    ✗ read src/gone.rs
    · grep path=crates pattern=retry
    turn 1 · $0.250 · _m __s · local/llama · high
    ");
}

#[tokio::test]
async fn a_running_card_counts_tokens_when_the_model_has_no_price() {
    let parent = Parent::saved();

    let (_, progress) = parent
        .delegate_watching(&working_scout(&parent, None), Cancel::new())
        .await;

    insta::assert_snapshot!(running(&progress[3]).await, @r"
    ✓ read src/retry.rs
    ✗ read src/gone.rs
    · grep path=crates pattern=retry
    turn 1 · 1.1k tokens · _m __s · local/llama · high
    ");
}

#[tokio::test]
async fn a_finished_card_is_the_task_the_answer_the_activity_a_summary_and_the_transcript() {
    let parent = Parent::saved();

    let result = parent
        .delegate(&working_scout(&parent, Some(0.25)), Cancel::new())
        .await;

    insta::assert_snapshot!(in_cwd(&card(&result, false).await, &parent), @r"
    Task
    Find where retries are decided.
    Look in the engine first.

    Answer
    ## Answer
    - in retry.rs

    Activity
    ✓ read src/retry.rs
    ✗ read src/gone.rs
    ✓ grep path=crates pattern=retry
    2 turns · $0.500 · _m __s · local/llama · high
    transcript <cwd>/2026-12-03_parent.subagents/call_1.jsonl
    ");
}

#[tokio::test]
async fn a_failed_card_is_a_finished_one_with_the_error_in_place_of_the_answer() {
    let parent = Parent::saved();
    let vx = FakeVx::new(
        &[
            user(TASK),
            calls(
                &[("a", "read", json!({ "path": "README.md" }))],
                used(Some(0.25)),
            ),
            result("a", true),
        ],
        "echo 'provider exploded' >&2\nexit 1",
    );

    let result = parent.delegate(&vx, Cancel::new()).await;

    insta::assert_snapshot!(in_cwd(&card(&result, false).await, &parent), @r"
    Task
    Find where retries are decided.
    Look in the engine first.

    Activity
    ✓ read README.md
    ⚠ restarted (1 of 3): it exited with code 1
    ✓ read README.md
    ⚠ restarted (2 of 3): it exited with code 1
    ✓ read README.md
    ⚠ restarted (3 of 3): it exited with code 1
    ✓ read README.md
    4 turns · $1.000 · _m __s · local/llama · high

    The subagent failed: it exited with code 1, after 3 restarts.

    The end of its stderr:
    provider exploded

    Its session: <cwd>/2026-12-03_parent.subagents/call_1.jsonl
    ");
}

#[tokio::test]
async fn a_long_call_keeps_its_tool_and_its_file_and_the_transcript_is_never_cut() {
    let parent = Parent::saved();
    let far = format!("/usr/share/{}/the_file.rs", "deeply/nested".repeat(8));
    let vx = FakeVx::new(
        &[
            user(TASK),
            calls(&[("a", "read", json!({ "path": far }))], used(None)),
            result("a", true),
            says("Found it."),
        ],
        "",
    );

    let result = parent.delegate(&vx, Cancel::new()).await;

    let body = card(&result, false).await;
    let call = body
        .lines()
        .find(|line| line.starts_with("✓ read"))
        .unwrap();
    assert_eq!(call.chars().count(), 80, "{call}");
    assert!(
        call.contains('…') && call.ends_with("/the_file.rs"),
        "{call}"
    );
    let transcript = parent
        .cwd()
        .join("2026-12-03_parent.subagents/call_1.jsonl");
    assert!(transcript.to_str().unwrap().chars().count() > 80);
    assert_eq!(
        body.lines().last().unwrap(),
        format!("transcript {}", transcript.display())
    );
}

#[tokio::test]
async fn usage_is_summed_across_restarts() {
    let parent = Parent::saved();
    let vx = FakeVx::starts(&[
        run(
            vec![
                user(TASK),
                calls(
                    &[("a", "read", json!({ "path": "a.rs" }))],
                    used(Some(0.25)),
                ),
            ],
            "exit 1",
        ),
        run(vec![says_spending("Found it.", used(Some(0.5)))], ""),
    ]);

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert_eq!(result.text(), "Found it.");
    assert_eq!(dollars(&result), Some(0.75));
    assert_eq!(result.usage.unwrap().input, 2000);
}

#[tokio::test]
async fn a_call_that_failed_before_any_subagent_ran_is_left_to_the_front_end() {
    let (plugin, _) = Parent::saved().load(&FakeVx::answering("")).await;

    let body = plugin
        .display(vec![DisplayRequest::Result {
            tool: "subagent".to_owned(),
            args: json!({ "agent": "scout", "task": TASK }),
            result: ToolResult::error("The subagent failed: it exited with code 1."),
            partial: false,
        }])
        .await;

    assert_eq!(body, [None]);
}
