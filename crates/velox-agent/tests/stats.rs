//! `vx stats`: what the sessions of a working directory took, as a summary and as JSON lines.

#![cfg(test)]

use std::path::PathBuf;

use assert_cmd::Command;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use tempfile::TempDir;
use velox_engine::{ModelRef, Selection, Session, SessionStore};
use velox_protocol::{
    AssistantBlock, AssistantMessage, Cost, Message, Origin, StopReason, ThinkingLevel, ToolCall,
    ToolOutput, ToolResult, Usage,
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

/// When the entries of a session a test saves were written.
#[derive(Clone, Copy)]
enum Entries {
    /// One every ten seconds, the first ten seconds after the session started.
    TenSecondsApart,
    /// Nobody knows, as in a session from before velox dated its entries.
    Undated,
}

impl Env {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("config.toml"), "").unwrap();
        std::fs::create_dir(dir.path().join("project")).unwrap();
        Self { dir }
    }

    /// An `Env` with the two sessions most tests look at.
    fn with_two_sessions() -> Self {
        let env = Self::new();
        env.session(
            "2026-01-05T10:00:00Z",
            Entries::TenSecondsApart,
            two_runs_on_a_priced_model,
        );
        env.session(
            "2026-01-14T10:00:00Z",
            Entries::Undated,
            one_run_on_an_unpriced_model,
        );
        env
    }

    /// The working directory as `vx` reads it, which is where a symlink in its path leads.
    fn project(&self) -> PathBuf {
        self.dir.path().join("project").canonicalize().unwrap()
    }

    /// Saves a session of the project that holds what `write` puts in it, as one that `started`
    /// then and wrote its `entries` when they say.
    fn session(&self, started: &str, entries: Entries, write: impl FnOnce(&mut Session)) {
        let store = SessionStore::new(self.dir.path().join("data/sessions"));
        let mut session = store.create(&self.project());
        write(&mut session);
        let (written_to, id) = (
            session.file().unwrap().to_owned(),
            session.id().unwrap().to_owned(),
        );
        drop(session);

        // A session file is named after when the session started, which is what orders them.
        let started: Timestamp = started.parse().unwrap();
        let name = format!("{}_{id}.jsonl", started.strftime("%Y-%m-%dT%H-%M-%SZ"));
        let file = written_to.with_file_name(name);
        std::fs::rename(&written_to, &file).unwrap();
        let saved = std::fs::read_to_string(&file).unwrap();
        let dated = saved.lines().zip(0..).map(|(line, index)| {
            let mut line: Value = serde_json::from_str(line).unwrap();
            let fields = line.as_object_mut().unwrap();
            let written = started + SignedDuration::from_secs(10 * index);
            match (index, entries) {
                (0, _) | (_, Entries::TenSecondsApart) => {
                    fields.insert("timestamp".to_owned(), json!(written.to_string()));
                }
                (_, Entries::Undated) => {
                    fields.remove("timestamp");
                }
            }
            format!("{line}\n")
        });
        std::fs::write(&file, dated.collect::<String>()).unwrap();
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
        let project = self.project();
        let anonymised = |bytes: &[u8]| {
            String::from_utf8_lossy(bytes).replace(project.to_str().unwrap(), "[project]")
        };
        Output {
            code: output.status.code(),
            stdout: anonymised(&output.stdout),
            stderr: anonymised(&output.stderr),
        }
    }

    /// The rows of `kind` that `vx stats --json` prints, in the order it prints them.
    fn exported(&self, kind: &str) -> Vec<Value> {
        let output = self.stats(&["--json"]);
        assert_eq!(output.code, Some(0), "{}", output.stderr);
        let rows = output
            .stdout
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap());
        rows.filter(|row| row["type"] == kind).collect()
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

fn select(session: &mut Session, model: &str, level: ThinkingLevel) {
    let model = ModelRef {
        provider: "fake".to_owned(),
        model: model.to_owned(),
    };
    session.record_model(&Selection { model, level }).unwrap();
}

fn append(session: &mut Session, messages: impl IntoIterator<Item = Message>) {
    for message in messages {
        session.append_message(message).unwrap();
    }
}

/// Two runs on `fake/big` at a high thinking level. The first calls two tools, one of which
/// fails and the other loads a skill, while a plugin stores an entry. The second has a skill
/// attached and is aborted after a subagent's call.
fn two_runs_on_a_priced_model(session: &mut Session) {
    select(session, "big", ThinkingLevel::High);
    let calls = vec![
        call(
            "c1",
            "bash",
            json!({ "command": "just test", "timeout": 60 }),
        ),
        call("c2", "read", json!({ "path": "/skills/grilling/SKILL.md" })),
    ];
    append(
        session,
        [
            Message::user("fix the parser"),
            Message::Assistant(AssistantMessage {
                usage: Some(usage(100, 900, 50, 0.02)),
                ..answer("big", calls, StopReason::ToolUse)
            }),
        ],
    );
    session
        .append_plugin_entry("files", "file_change", json!({ "path": "src/parser.rs" }))
        .unwrap();
    let attached = "<skill name=\"review\" location=\"/skills/review/SKILL.md\">\n\
                    References are relative to /skills/review.\n\nBe strict.\n</skill>\n\nreview it";
    let reviewed = ToolOutput {
        details: json!({ "status": "done", "activity": ["read src/parser.rs"] }),
        ..ToolOutput::text("Looks right.").with_usage(usage(5000, 0, 400, 0.5))
    };
    append(
        session,
        [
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
            result("c3", ToolResult::success(reviewed)),
            Message::Assistant(answer("big", text("The rev"), StopReason::Aborted)),
        ],
    );
}

/// One run on `fake/small`, which has no cost rates: two messages, then an answer.
fn one_run_on_an_unpriced_model(session: &mut Session) {
    select(session, "small", ThinkingLevel::Off);
    let unpriced = Usage {
        input: 10,
        output: 5,
        ..Usage::default()
    };
    append(
        session,
        [
            Message::user("hi"),
            Message::user("and be brief"),
            Message::Assistant(AssistantMessage {
                usage: Some(unpriced),
                ..answer("small", text("Hello."), StopReason::Stop)
            }),
        ],
    );
}

#[test]
fn stats_summarise_the_sessions_of_the_working_directory() {
    let env = Env::with_two_sessions();

    let output = env.stats(&[]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    insta::assert_snapshot!(output.stdout);
}

#[test]
fn stats_as_json_are_a_row_for_each_session_run_turn_tool_call_and_plugin_entry() {
    let env = Env::with_two_sessions();

    let count = |kind: &str| env.exported(kind).len();

    assert_eq!(count("session"), 2);
    assert_eq!(count("run"), 3);
    assert_eq!(count("turn"), 5);
    assert_eq!(count("tool_call"), 3);
    assert_eq!(count("plugin_entry"), 1);
}

#[test]
fn a_run_row_sums_up_its_turns_and_what_its_tools_spent() {
    let env = Env::with_two_sessions();

    let runs = env.exported("run");

    let [first, second, unpriced] = &runs[..] else {
        panic!("expected three runs: {runs:?}");
    };
    assert_eq!(first["run"], 1);
    assert_eq!(first["model"], "fake/big");
    assert_eq!(first["thinking"], "high");
    assert_eq!(first["turns"], 2);
    assert_eq!(first["input_tokens"], 300);
    assert_eq!(first["cache_read_tokens"], 2700);
    assert_eq!(first["total_input_tokens"], 3000);
    assert_eq!(first["output_tokens"], 200);
    assert_eq!(first["largest_context_tokens"], 2150);
    assert_eq!(first["cost"], 0.05);
    assert_eq!(first["tools_cost"], Value::Null);
    assert_eq!(first["total_cost"], 0.05);
    assert_eq!(first["tool_calls"], 2);
    assert_eq!(first["failed_tool_calls"], 1);
    assert_eq!(first["prompt_chars"], 14);
    assert_eq!(first["skills_loaded"], json!(["grilling"]));
    assert_eq!(first["stop_reason"], "stop");
    assert_eq!(first["answer_chars"], 6);
    assert_eq!(second["run"], 2);
    assert_eq!(second["session"], first["session"]);
    assert_eq!(second["skills_attached"], json!(["review"]));
    assert_eq!(second["cost"], 0.01);
    assert_eq!(second["tools_cost"], 0.5);
    assert_eq!(second["total_cost"], 0.51);
    assert_eq!(second["stop_reason"], "aborted");
    assert_eq!(unpriced["model"], "fake/small");
    assert_eq!(unpriced["turns"], 1);
    assert_eq!(unpriced["user_messages"], 2);
    assert_eq!(unpriced["output_tokens"], 5);
    assert_eq!(unpriced["cost"], Value::Null);
    assert_eq!(unpriced["total_cost"], Value::Null);
}

#[test]
fn rows_say_how_long_things_took_where_the_entries_are_dated() {
    let env = Env::with_two_sessions();

    let (sessions, runs, turns) = (
        env.exported("session"),
        env.exported("run"),
        env.exported("turn"),
    );

    assert_eq!(runs[0]["started"], "2026-01-05T10:00:20Z");
    assert_eq!(runs[0]["ended"], "2026-01-05T10:01:10Z");
    assert_eq!(runs[0]["seconds"], 50.0);
    assert_eq!(runs[0]["request_seconds"], 20.0);
    assert_eq!(runs[0]["tools_seconds"], 30.0);
    assert_eq!(runs[1]["seconds"], 30.0);
    assert_eq!(turns[0]["at"], "2026-01-05T10:00:30Z");
    assert_eq!(turns[0]["request_seconds"], 10.0);
    assert_eq!(turns[0]["tools_seconds"], 30.0);
    assert_eq!(turns[1]["tools_seconds"], Value::Null);
    assert_eq!(sessions[0]["active_seconds"], 80.0);
    assert_eq!(sessions[0]["ended"], "2026-01-05T10:01:50Z");
    assert_eq!(sessions[1]["active_seconds"], Value::Null);
    assert_eq!(runs[2]["seconds"], Value::Null);
    assert_eq!(turns[4]["at"], Value::Null);
    assert_eq!(turns[4]["request_seconds"], Value::Null);
}

#[test]
fn a_tool_call_row_holds_its_arguments_and_its_result_in_brief() {
    let env = Env::with_two_sessions();

    let calls = env.exported("tool_call");

    let [bash, read, subagent] = &calls[..] else {
        panic!("expected three tool calls: {calls:?}");
    };
    assert_eq!(
        (&bash["run"], &bash["turn"], &bash["call"]),
        (&json!(1), &json!(1), &json!(1))
    );
    assert_eq!(bash["tool"], "bash");
    assert_eq!(
        bash["args"],
        json!({ "command": "just test", "timeout": 60 })
    );
    assert_eq!(bash["failed"], true);
    assert_eq!(bash["result_chars"], 6);
    assert_eq!(bash["cost"], Value::Null);
    assert_eq!(read["call"], 2);
    assert_eq!(read["failed"], false);
    assert_eq!(read["skill_loaded"], "grilling");
    assert_eq!(
        (&subagent["run"], &subagent["turn"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(subagent["details"], json!({ "status": "done" }));
    assert_eq!(subagent["total_input_tokens"], 5000);
    assert_eq!(subagent["cost"], 0.5);
}

#[test]
fn a_plugin_entry_row_holds_what_the_plugin_stored_and_the_run_it_fell_in() {
    let env = Env::with_two_sessions();

    let entries = env.exported("plugin_entry");

    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["run"], 1);
    assert_eq!(entries[0]["at"], "2026-01-05T10:00:40Z");
    assert_eq!(entries[0]["plugin"], "files");
    assert_eq!(entries[0]["kind"], "file_change");
    assert_eq!(entries[0]["data"], json!({ "path": "src/parser.rs" }));
}

#[test]
fn a_long_string_in_a_tool_calls_arguments_is_cut() {
    let env = Env::new();
    env.session("2026-01-05T10:00:00Z", Entries::Undated, |session| {
        let content = "x".repeat(5000);
        let write = call(
            "c1",
            "write",
            json!({ "path": "a.txt", "content": content }),
        );
        append(
            session,
            [
                Message::user("write it"),
                Message::Assistant(answer("big", vec![write], StopReason::ToolUse)),
            ],
        );
    });

    let calls = env.exported("tool_call");

    assert_eq!(calls[0]["args"]["path"], "a.txt");
    assert_eq!(calls[0]["args"]["content"], "x".repeat(200));
    assert!(calls[0]["args_chars"].as_u64().unwrap() > 5000);
    assert_eq!(calls[0]["failed"], Value::Null);
}

#[test]
fn stats_of_a_working_directory_without_sessions_say_so() {
    let env = Env::new();

    let output = env.stats(&[]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert_eq!(output.stdout, "");
    assert_eq!(output.stderr, "no sessions in this working directory yet\n");
}
