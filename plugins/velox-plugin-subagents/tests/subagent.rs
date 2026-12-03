//! The `subagent` tool through the `Plugin` trait, against a fake `vx`: a bash script that records
//! how it was started and plays a scripted run.

#![cfg(test)]

use std::path::PathBuf;
use std::sync::Arc;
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

/// A `vx` that records its arguments, stdin, working directory and `VELOX_SUBAGENT`, then
/// prints the lines given to it and runs `then`.
struct FakeVx {
    dir: TempDir,
}

impl FakeVx {
    fn new(lines: &[String], then: &str) -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("out"), lines.join("\n") + "\n").unwrap();
        let script = format!(
            r#"#!/bin/bash
rec='{}'
printf '%s\0' "$@" > "$rec/args"
cat > "$rec/stdin"
pwd -P > "$rec/cwd"
printf '%s' "$VELOX_SUBAGENT" > "$rec/nested"
echo $$ > "$rec/pid"
cat "$rec/out"
{then}
"#,
            dir.path().display()
        );
        let vx = dir.path().join("vx");
        std::fs::write(&vx, script).unwrap();
        std::fs::set_permissions(&vx, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        Self { dir }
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

    fn args(&self) -> Vec<String> {
        self.recorded("args")
            .split_terminator('\0')
            .map(str::to_owned)
            .collect()
    }
}

/// A `--json` line for the user's message.
fn user(text: &str) -> String {
    serde_json::to_string(&Message::user(text)).unwrap()
}

/// A `--json` line for an assistant message that says `text`.
fn says(text: &str) -> String {
    serde_json::to_string(&Message::Assistant(AssistantMessage {
        content: vec![AssistantBlock::Text {
            text: text.to_owned(),
        }],
        origin: Origin {
            provider: "local".to_owned(),
            model: "llama".to_owned(),
        },
        usage: None,
        stop_reason: StopReason::Stop,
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
}

impl Parent {
    fn saved() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
            saved: true,
        }
    }

    fn ephemeral() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
            saved: false,
        }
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
        let plugin = plugin(vx.path());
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
        let (plugin, _) = self.load(vx).await;
        let cx = ToolCx::new(cancel, |_| {}).with_call_id("call_1");
        plugin
            .call_tool("subagent", json!({ "agent": "scout", "task": TASK }), &cx)
            .await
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
    assert_eq!(vx.recorded("stdin"), TASK);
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

    let result = parent.delegate(&vx, Cancel::new()).await;

    assert!(result.is_error);
    let session = parent
        .cwd()
        .join("2026-12-03_parent.subagents/call_1.jsonl");
    assert_eq!(
        result.text(),
        format!(
            "The subagent failed: it exited with code 1.\n\n\
             The end of its stderr:\nprovider exploded\n\n\
             Its last message:\nHalf way there.\n\n\
             Its session: {}",
            session.display()
        )
    );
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
    let pid: i32 = vx.recorded("pid").trim().parse().unwrap();
    assert!(
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err(),
        "the child is still running"
    );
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
