//! `vx stats`: what the sessions of a working directory took, as a summary and as JSON lines.

#![cfg(test)]

use std::path::PathBuf;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;
use velox_engine::SessionStore;
use velox_protocol::{
    AssistantBlock, AssistantMessage, Cost, Message, Origin, StopReason, ToolCall, ToolOutput,
    ToolResult, Usage,
};

/// A home directory with a config, and a project directory to run `vx` in.
struct Env {
    dir: TempDir,
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Env {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("config.toml"), "").unwrap();
        std::fs::create_dir(dir.path().join("project")).unwrap();
        Self { dir }
    }

    /// The working directory as `vx` reads it, which is where a symlink in its path leads.
    fn project(&self) -> PathBuf {
        self.dir.path().join("project").canonicalize().unwrap()
    }

    fn store(&self) -> SessionStore {
        SessionStore::new(self.dir.path().join("data/sessions"))
    }

    /// Saves a session of the project that holds `messages`.
    fn session(&self, messages: Vec<Message>) {
        let mut session = self.store().create(&self.project());
        for message in messages {
            session.append_message(message).unwrap();
        }
    }

    fn stats(&self, args: &[&str]) -> Output {
        let output = Command::cargo_bin("vx")
            .unwrap()
            .arg("stats")
            .args(args)
            .arg("--config")
            .arg(self.dir.path().join("config.toml"))
            .current_dir(self.project())
            .env_clear()
            .env("HOME", self.dir.path())
            .env("VELOX_DATA_DIR", self.dir.path().join("data"))
            .output()
            .unwrap();
        Output {
            code: output.status.code(),
            stdout: self.anonymised(&output.stdout),
            stderr: self.anonymised(&output.stderr),
        }
    }

    /// Output with what differs between runs made the same: where the project is and when its
    /// sessions started.
    fn anonymised(&self, bytes: &[u8]) -> String {
        let mut text =
            String::from_utf8_lossy(bytes).replace(self.project().to_str().unwrap(), "[project]");
        for history in self.store().histories(&self.project()).unwrap() {
            let day = history.started.strftime("%Y-%m-%d").to_string();
            let week = history.started.strftime("%G-W%V").to_string();
            text = text.replace(&day, "YYYY-MM-DD").replace(&week, "YYYY-Www");
        }
        text
    }
}

fn answer(model: &str, content: Vec<AssistantBlock>, stop_reason: StopReason) -> AssistantMessage {
    AssistantMessage {
        content,
        origin: Origin {
            provider: "fake".to_owned(),
            model: model.to_owned(),
        },
        usage: None,
        stop_reason,
    }
}

fn text(text: &str) -> Vec<AssistantBlock> {
    vec![AssistantBlock::Text {
        text: text.to_owned(),
    }]
}

fn call(id: &str, name: &str, args: Value) -> AssistantBlock {
    AssistantBlock::ToolCall(ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        args,
    })
}

fn result(call_id: &str, result: ToolResult) -> Message {
    Message::ToolResult {
        call_id: call_id.to_owned(),
        result,
    }
}

/// Usage of a request that cost `dollars`.
fn usage(input: u64, cache_read: u64, output: u64, dollars: f64) -> Usage {
    Usage {
        input,
        cache_read,
        output,
        cost: Some(Cost {
            input: dollars,
            ..Cost::default()
        }),
        ..Usage::default()
    }
}

/// A session of two runs on `fake/big`: one that calls two tools, one of which fails and the
/// other loads a skill, and one with a skill attached that is aborted after a subagent's call.
fn a_session_of_two_runs() -> Vec<Message> {
    let attached = "<skill name=\"review\" location=\"/skills/review/SKILL.md\">\n\
                    References are relative to /skills/review.\n\nBe strict.\n</skill>\n\nreview it";
    vec![
        Message::user("fix the parser"),
        Message::Assistant(AssistantMessage {
            usage: Some(usage(100, 900, 50, 0.02)),
            ..answer(
                "big",
                vec![
                    call("c1", "bash", json!({ "command": "just test" })),
                    call("c2", "read", json!({ "path": "/skills/grilling/SKILL.md" })),
                ],
                StopReason::ToolUse,
            )
        }),
        result("c1", ToolResult::error("exit 1")),
        result("c2", ToolResult::success(ToolOutput::text("Grill."))),
        Message::Assistant(AssistantMessage {
            usage: Some(usage(200, 1800, 150, 0.03)),
            ..answer("big", text("Fixed."), StopReason::Stop)
        }),
        Message::user(attached),
        Message::Assistant(AssistantMessage {
            usage: Some(usage(100, 2900, 20, 0.01)),
            ..answer(
                "big",
                vec![call("c3", "subagent", json!({ "agent": "reviewer" }))],
                StopReason::ToolUse,
            )
        }),
        result(
            "c3",
            ToolResult::success(
                ToolOutput::text("Looks right.").with_usage(usage(5000, 0, 400, 0.5)),
            ),
        ),
        Message::Assistant(answer("big", text("The rev"), StopReason::Aborted)),
    ]
}

/// A session of one run on `fake/small`, which has no cost rates: two messages, then an answer.
fn a_session_of_one_unpriced_run() -> Vec<Message> {
    vec![
        Message::user("hi"),
        Message::user("and be brief"),
        Message::Assistant(AssistantMessage {
            usage: Some(Usage {
                input: 10,
                output: 5,
                ..Usage::default()
            }),
            ..answer("small", text("Hello."), StopReason::Stop)
        }),
    ]
}

#[test]
fn stats_summarise_the_sessions_of_the_working_directory() {
    let env = Env::new();
    env.session(a_session_of_two_runs());
    env.session(a_session_of_one_unpriced_run());

    let output = env.stats(&[]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    insta::assert_snapshot!(output.stdout);
}

#[test]
fn stats_as_json_are_a_line_for_each_run() {
    let env = Env::new();
    env.session(a_session_of_two_runs());
    env.session(a_session_of_one_unpriced_run());

    let output = env.stats(&["--json"]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    let runs: Vec<Value> = output
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let on = |model: &str| -> Vec<&Value> {
        let model = format!("fake/{model}");
        runs.iter().filter(|run| run["model"] == model).collect()
    };
    let [first, second] = on("big")[..] else {
        panic!("expected two runs on fake/big: {runs:?}");
    };
    assert_eq!(first["turns"], 2);
    assert_eq!(first["input_tokens"], 3000);
    assert_eq!(first["cached_input_tokens"], 2700);
    assert_eq!(first["output_tokens"], 200);
    assert_eq!(first["cost"], 0.05);
    assert_eq!(first["tool_calls"], json!({ "bash": 1, "read": 1 }));
    assert_eq!(first["failed_tool_calls"], 1);
    assert_eq!(first["skills_loaded"], json!(["grilling"]));
    assert_eq!(first["ended"], "stop");
    assert_eq!(second["skills_attached"], json!(["review"]));
    assert_eq!(second["cost"], 0.51);
    assert_eq!(second["ended"], "aborted");
    assert_eq!(second["session"], first["session"]);
    let [unpriced] = on("small")[..] else {
        panic!("expected the two messages to be one run on fake/small: {runs:?}");
    };
    assert_eq!(unpriced["turns"], 1);
    assert_eq!(unpriced["cost"], 0.0);
}

#[test]
fn stats_of_a_working_directory_without_sessions_say_so() {
    let env = Env::new();

    let output = env.stats(&[]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert_eq!(output.stdout, "");
    assert_eq!(output.stderr, "no sessions in this working directory yet\n");
}
