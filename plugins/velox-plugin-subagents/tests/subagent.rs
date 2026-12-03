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
    ActiveModel, AssistantBlock, AssistantMessage, BoxFuture, Cancel, CoreHandle, CoreLink,
    CoreRequest, DisplayRequest, HostInfo, InitializeParams, Manifest, Message, Model, Origin,
    PROTOCOL_VERSION, Plugin, PluginError, Role, StopReason, StyledLine, ThinkingLevel, ToolCx,
    ToolOutput, ToolResult,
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
    serde_json::to_string(&Message::Assistant(AssistantMessage {
        content: vec![AssistantBlock::Text {
            text: text.to_owned(),
        }],
        origin: Origin {
            provider: "local".to_owned(),
            model: "llama".to_owned(),
        },
        usage: None,
        stop_reason,
    }))
    .unwrap()
}

/// The part of the Core the plugin asks: where it runs and the active model.
struct Host {
    cwd: PathBuf,
    session_file: Option<PathBuf>,
    config_path: Option<PathBuf>,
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
                    model: Model {
                        id: "llama".to_owned(),
                        name: "Llama".to_owned(),
                        context_window: 8000,
                        max_output: 1000,
                        input: Vec::new(),
                        thinking_levels: vec![ThinkingLevel::Off, ThinkingLevel::High],
                        cost: None,
                    },
                    thinking: ThinkingLevel::High,
                })
                .unwrap()),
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
}

impl Parent {
    fn saved() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
            saved: true,
            watchdog: Duration::from_secs(30),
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
        })));
        let manifest = plugin
            .initialize(InitializeParams {
                protocol: PROTOCOL_VERSION.to_owned(),
                config: json!({}),
            })
            .await
            .unwrap();
        (plugin, manifest)
    }

    async fn delegate(&self, vx: &FakeVx, cancel: Cancel) -> ToolResult {
        self.delegate_watching(vx, cancel).await.0
    }

    /// Delegates [`TASK`] to a scout: the result, and the last progress the call reported.
    async fn delegate_watching(&self, vx: &FakeVx, cancel: Cancel) -> (ToolResult, String) {
        let (plugin, _) = self.load(vx).await;
        let progress = Arc::new(Mutex::new(String::new()));
        let reported = Arc::clone(&progress);
        let cx = ToolCx::new(cancel, move |output: ToolOutput| {
            *reported.lock().unwrap() = ToolResult::success(output).text();
        })
        .with_call_id("call_1");
        let result = plugin
            .call_tool("subagent", json!({ "agent": "scout", "task": TASK }), &cx)
            .await;
        let progress = progress.lock().unwrap().clone();
        (result, progress)
    }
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
    assert_eq!(result.details, json!({ "transcript": session }));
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
    assert_eq!(result.details, Value::Null);
    let args = vx.args();
    assert!(!args.contains(&"--config".to_owned()), "{args:?}");
    let session = PathBuf::from(&args[3]);
    assert!(
        !session.parent().unwrap().exists(),
        "{} outlived the call",
        session.display()
    );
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
        &[user(TASK), says("Half way there.")],
        "echo 'provider exploded' >&2\nexit 1",
    );

    let (result, progress) = parent.delegate_watching(&vx, Cancel::new()).await;

    assert!(result.is_error);
    assert_eq!(vx.started(), 4);
    insta::assert_snapshot!(progress, @r"
    ⚠ restarted (1 of 3): it exited with code 1
    ⚠ restarted (2 of 3): it exited with code 1
    ⚠ restarted (3 of 3): it exited with code 1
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
    assert_eq!(progress, "⚠ restarted (1 of 3): it exited with code 1");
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
        run(vec![user(TASK)], "exit 1"),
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
    assert_eq!(
        progress,
        "⚠ turn limit (50) reached, asked for an answer now"
    );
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

#[tokio::test]
async fn a_finished_card_is_the_answer_then_the_transcript() {
    let body = rendered(DisplayRequest::Result {
        tool: "subagent".to_owned(),
        args: json!({ "agent": "scout", "task": TASK }),
        result: ToolResult::success(
            ToolOutput::text("## Answer\n- in retry.rs")
                .with_details(json!({ "transcript": "/s/a.subagents/call_1.jsonl" })),
        ),
        partial: false,
    })
    .await;

    insta::assert_snapshot!(plain(&body).join("\n"), @r"
    ## Answer
    - in retry.rs
    transcript /s/a.subagents/call_1.jsonl
    ");
}

#[tokio::test]
async fn a_failed_card_is_left_to_the_front_end() {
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
