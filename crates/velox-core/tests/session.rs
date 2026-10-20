//! Session files: what is written reloads equal, torn writes are tolerated, one process at a
//! time, and sessions can be found again.

#![cfg(test)]

use std::path::{Path, PathBuf};

use proptest::prelude::*;
use tempfile::TempDir;
use velox_core::{ModelRef, Selection, Session, SessionError, SessionStore};
use velox_protocol::{
    AssistantBlock, AssistantMessage, Cost, Message, Origin, StopReason, ThinkingLevel, ToolCall,
    ToolResult, Usage,
};

const CWD: &str = "/work/project";

fn store(dir: &TempDir) -> SessionStore {
    SessionStore::new(dir.path())
}

fn cwd() -> PathBuf {
    PathBuf::from(CWD)
}

/// The one session file under `dir`.
fn session_file(dir: &TempDir) -> PathBuf {
    let mut files = Vec::new();
    for cwd_dir in std::fs::read_dir(dir.path()).unwrap() {
        for file in std::fs::read_dir(cwd_dir.unwrap().path()).unwrap() {
            files.push(file.unwrap().path());
        }
    }
    assert_eq!(files.len(), 1, "{files:?}");
    files.remove(0)
}

fn model(name: &str) -> Selection {
    at_level(name, ThinkingLevel::Off)
}

fn at_level(name: &str, level: ThinkingLevel) -> Selection {
    Selection {
        model: ModelRef {
            provider: "fake".to_owned(),
            model: name.to_owned(),
        },
        level,
    }
}

fn assistant(blocks: Vec<AssistantBlock>, stop_reason: StopReason) -> Message {
    Message::Assistant(AssistantMessage {
        content: blocks,
        origin: Origin {
            provider: "fake".to_owned(),
            model: "fake-1".to_owned(),
        },
        usage: Some(Usage {
            input: 3,
            output: 4,
            cache_read: 5,
            cache_write: 6,
            cache_write_1h: Some(7),
            reasoning: Some(2),
            cost: Some(Cost {
                input: 0.1,
                output: 0.000_002_5,
                cache_read: 0.3,
                cache_write: 1.0 / 3.0,
            }),
        }),
        stop_reason,
    })
}

fn answer(text: &str) -> Message {
    assistant(
        vec![AssistantBlock::Text {
            text: text.to_owned(),
        }],
        StopReason::Stop,
    )
}

fn call(id: &str) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        name: "read".to_owned(),
        args: serde_json::json!({ "path": "a.txt" }),
    }
}

fn append_all(session: &mut Session, messages: &[Message]) {
    for message in messages {
        session.append_message(message.clone()).unwrap();
    }
}

#[test]
fn nothing_is_written_until_the_first_entry() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    session.append_message(Message::user("hi")).unwrap();

    let text = std::fs::read_to_string(session_file(&dir)).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["type"], "session");
    assert_eq!(lines[0]["version"], 1);
    assert_eq!(lines[0]["id"], session.id().unwrap());
    assert_eq!(lines[0]["cwd"], CWD);
    assert_eq!(lines[1]["type"], "message");
    assert_eq!(lines[1]["message"]["role"], "user");
}

#[test]
fn an_ephemeral_session_keeps_its_messages_and_writes_nothing() {
    let mut session = Session::ephemeral();
    session.append_message(Message::user("hi")).unwrap();
    session.record_model(&model("fake-1")).unwrap();

    assert_eq!(session.messages(), [Message::user("hi")]);
    assert_eq!(session.id(), None);
}

#[test]
fn a_model_change_is_written_only_when_the_model_or_level_differs() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session.record_model(&model("a")).unwrap();
    session.record_model(&model("a")).unwrap();
    session.record_model(&model("b")).unwrap();
    session
        .record_model(&at_level("b", ThinkingLevel::High))
        .unwrap();
    drop(session);

    let text = std::fs::read_to_string(session_file(&dir)).unwrap();
    assert_eq!(text.matches("model_change").count(), 3);
    let reopened = store(&dir).open_latest(&cwd()).unwrap().unwrap();
    assert_eq!(
        reopened.model(),
        Some(&at_level("b", ThinkingLevel::High)),
        "the level is restored with the model"
    );
}

fn text() -> impl Strategy<Value = String> {
    // Quotes, newlines and non-ASCII are what break hand-rolled line formats.
    "\\PC{0,24}|[a-z\"\\\\\\n ]{0,12}"
}

fn arb_call() -> impl Strategy<Value = ToolCall> {
    (text(), text(), text(), any::<i64>()).prop_map(|(id, name, key, number)| ToolCall {
        id,
        name,
        args: serde_json::json!({ key: number }),
    })
}

/// A well-formed stretch of conversation: no call is left without a result.
fn arb_turn() -> impl Strategy<Value = Vec<Message>> {
    let user = text().prop_map(|text| vec![Message::user(text)]);
    let plain = text().prop_map(|text| vec![answer(&text)]);
    let tools = (
        text(),
        prop::option::of(text()),
        prop::collection::vec(arb_call(), 1..4),
    )
        .prop_map(|(thought, signature, calls)| {
            let mut blocks = vec![AssistantBlock::Thinking {
                text: thought,
                provider_data: signature
                    .map(|signature| serde_json::json!({ "signature": signature })),
            }];
            blocks.extend(calls.iter().cloned().map(AssistantBlock::ToolCall));
            let mut turn = vec![assistant(blocks, StopReason::ToolUse)];
            turn.extend(calls.into_iter().map(|call| Message::ToolResult {
                call_id: call.id,
                result: ToolResult::error("boom"),
            }));
            turn
        });
    prop_oneof![user, plain, tools]
}

proptest! {
    #[test]
    fn what_is_written_reloads_equal(
        turns in prop::collection::vec((arb_turn(), prop::option::of("[a-z0-9-]{1,8}")), 0..8),
    ) {
        let dir = TempDir::new().unwrap();
        let mut session = store(&dir).create(&cwd());
        let mut written = Vec::new();
        let mut last_model = None;
        for (turn, switched_to) in turns {
            if let Some(name) = switched_to {
                session.record_model(&model(&name)).unwrap();
                last_model = Some(model(&name));
            }
            append_all(&mut session, &turn);
            written.extend(turn);
        }
        drop(session);

        let Some(reloaded) = store(&dir).open_latest(&cwd()).unwrap() else {
            // Nothing was written, so there is no file.
            prop_assert!(written.is_empty() && last_model.is_none());
            return Ok(());
        };

        prop_assert_eq!(reloaded.messages(), written.as_slice());
        prop_assert_eq!(reloaded.model(), last_model.as_ref());
        prop_assert_eq!(reloaded.warnings(), Vec::<String>::new());
    }

    #[test]
    fn a_torn_last_line_is_dropped_whatever_the_cut(
        texts in prop::collection::vec(text(), 1..6),
        cut_at in any::<prop::sample::Index>(),
    ) {
        let dir = TempDir::new().unwrap();
        let written: Vec<Message> = texts.iter().map(|text| Message::user(text.clone())).collect();
        let mut session = store(&dir).create(&cwd());
        append_all(&mut session, &written);
        drop(session);

        let path = session_file(&dir);
        let bytes = std::fs::read(&path).unwrap();
        let last_line_start = bytes[..bytes.len() - 1].iter().rposition(|b| *b == b'\n').unwrap() + 1;
        // Cut strictly inside the last line's text, so the line is incomplete JSON.
        let inside = bytes.len() - 1 - last_line_start;
        let cut = last_line_start + 1 + cut_at.index(inside - 1);
        std::fs::write(&path, &bytes[..cut]).unwrap();

        let mut reloaded = store(&dir).open_latest(&cwd()).unwrap().unwrap();

        prop_assert_eq!(reloaded.messages(), &written[..written.len() - 1]);
        prop_assert_eq!(reloaded.warnings().len(), 1);
        // Appending after the repair must not glue onto the torn bytes.
        reloaded.append_message(Message::user("after")).unwrap();
        drop(reloaded);
        let again = store(&dir).open_latest(&cwd()).unwrap().unwrap();
        prop_assert_eq!(again.messages().last(), Some(&Message::user("after")));
        prop_assert!(again.warnings().is_empty());
    }
}

#[test]
fn a_complete_last_line_without_its_newline_is_kept() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    append_all(&mut session, &[Message::user("one"), Message::user("two")]);
    drop(session);
    let path = session_file(&dir);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();

    let mut reloaded = store(&dir).open_latest(&cwd()).unwrap().unwrap();
    assert_eq!(reloaded.messages().len(), 2);
    assert_eq!(reloaded.warnings(), Vec::<String>::new());
    reloaded.append_message(Message::user("three")).unwrap();
    drop(reloaded);

    let again = store(&dir).open_latest(&cwd()).unwrap().unwrap();
    assert_eq!(again.messages().len(), 3);
}

#[test]
fn a_bad_last_line_that_reached_its_newline_is_corruption_not_a_torn_write() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    append_all(&mut session, &[Message::user("one")]);
    drop(session);
    let path = session_file(&dir);
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();

    let error = store(&dir).open_latest(&cwd()).err().unwrap();

    assert!(
        matches!(error, SessionError::Corrupt { line: 3, .. }),
        "{error}"
    );
}

#[test]
fn a_bad_line_before_the_last_is_corruption() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    append_all(&mut session, &[Message::user("one"), Message::user("two")]);
    drop(session);
    let path = session_file(&dir);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines[1] = "{not json";
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();

    let error = store(&dir).open_latest(&cwd()).err().unwrap();

    assert!(
        matches!(error, SessionError::Corrupt { line: 2, .. }),
        "{error}"
    );
}

fn write_header(dir: &TempDir, header: &str) -> PathBuf {
    let cwd_dir = dir.path().join("-work-project");
    std::fs::create_dir_all(&cwd_dir).unwrap();
    let path = cwd_dir.join("2026-10-17T00-00-00Z_abc.jsonl");
    std::fs::write(&path, format!("{header}\n")).unwrap();
    path
}

#[test]
fn a_session_from_a_newer_velox_is_refused_with_a_clear_message() {
    let dir = TempDir::new().unwrap();
    write_header(
        &dir,
        r#"{"type":"session","version":99,"id":"abc","timestamp":"2026-10-17T00:00:00Z","cwd":"/work/project","future":true}"#,
    );

    let error = store(&dir).open("abc").err().unwrap();

    assert!(
        matches!(
            error,
            SessionError::TooNew {
                found: 99,
                supported: 1,
                ..
            }
        ),
        "{error}"
    );
    assert!(error.to_string().contains("update velox"), "{error}");
}

#[test]
fn continuing_refuses_a_newer_session_instead_of_resuming_an_older_one() {
    let dir = TempDir::new().unwrap();
    session_with(&store(&dir), &cwd(), &["old"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_header(
        &dir,
        r#"{"type":"session","version":99,"id":"abc","timestamp":"2026-10-17T00:00:00Z","cwd":"/work/project"}"#,
    );

    let error = store(&dir).open_latest(&cwd()).err().unwrap();

    assert!(matches!(error, SessionError::TooNew { .. }), "{error}");
    assert!(
        store(&dir).list_sessions(&cwd()).unwrap().len() == 1,
        "listing shows only what this velox can read"
    );
}

#[test]
fn a_file_without_a_session_header_is_not_a_session() {
    let dir = TempDir::new().unwrap();
    write_header(&dir, r#"{"hello":"world"}"#);

    let error = store(&dir).open("abc").err().unwrap();

    assert!(matches!(error, SessionError::NotASession { .. }), "{error}");
}

#[test]
fn a_second_open_of_the_same_session_is_refused_until_the_first_closes() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session.append_message(Message::user("hi")).unwrap();
    let id = session.id().unwrap().to_owned();

    let error = store(&dir).open(&id).err().unwrap();
    assert!(matches!(error, SessionError::Locked { .. }), "{error}");
    assert!(error.to_string().contains("another velox process"));

    drop(session);
    assert!(store(&dir).open(&id).is_ok());
}

#[test]
fn open_finds_a_session_by_id_and_reports_an_unknown_one() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session.append_message(Message::user("hi")).unwrap();
    let id = session.id().unwrap().to_owned();
    drop(session);

    let opened = store(&dir).open(&id).unwrap();
    assert_eq!(opened.messages(), [Message::user("hi")]);
    assert_eq!(opened.id(), Some(id.as_str()));
    let error = store(&dir).open("nope").err().unwrap();
    assert!(matches!(error, SessionError::NotFound { .. }), "{error}");
}

/// A session of `cwd` holding the given user texts, closed again.
fn session_with(store: &SessionStore, cwd: &Path, texts: &[&str]) -> String {
    let mut session = store.create(cwd);
    for text in texts {
        session.append_message(Message::user(*text)).unwrap();
    }
    session.id().unwrap().to_owned()
}

#[test]
fn listing_describes_the_sessions_of_one_working_directory_newest_first() {
    let dir = TempDir::new().unwrap();
    let store = store(&dir);
    let first = session_with(&store, &cwd(), &["\n  first question\nmore", "again"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let second = session_with(&store, &cwd(), &["second question"]);
    session_with(&store, Path::new("/elsewhere"), &["not mine"]);

    let listed = store.list_sessions(&cwd()).unwrap();

    let ids: Vec<_> = listed.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, [second.as_str(), first.as_str()]);
    assert_eq!(listed[0].preview, "second question");
    assert_eq!(listed[1].preview, "first question");
    assert_eq!(listed[1].message_count, 2);
}

#[test]
fn listing_skips_files_that_are_not_sessions_and_an_empty_store_lists_nothing() {
    let dir = TempDir::new().unwrap();
    let listed = store(&dir).list_sessions(&cwd()).unwrap();
    assert_eq!(listed, Vec::new());

    session_with(&store(&dir), &cwd(), &["real"]);
    let cwd_dir = std::fs::read_dir(dir.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(cwd_dir.join("junk.jsonl"), "garbage").unwrap();
    std::fs::write(cwd_dir.join("notes.txt"), "x").unwrap();

    assert_eq!(store(&dir).list_sessions(&cwd()).unwrap().len(), 1);
}

#[test]
fn open_latest_picks_the_most_recently_written_session() {
    let dir = TempDir::new().unwrap();
    let store = store(&dir);
    assert!(store.open_latest(&cwd()).unwrap().is_none());
    let older = session_with(&store, &cwd(), &["older"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    session_with(&store, &cwd(), &["newer"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    // Writing to the older session makes it the latest.
    let mut reopened = store.open(&older).unwrap();
    reopened.append_message(Message::user("touched")).unwrap();
    drop(reopened);

    let latest = store.open_latest(&cwd()).unwrap().unwrap();

    assert_eq!(latest.id(), Some(older.as_str()));
}

#[test]
fn resuming_answers_tool_calls_that_never_returned() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    append_all(
        &mut session,
        &[
            Message::user("go"),
            assistant(
                vec![AssistantBlock::ToolCall(call("c1"))],
                StopReason::ToolUse,
            ),
        ],
    );
    drop(session);

    let resumed = store(&dir).open_latest(&cwd()).unwrap().unwrap();

    let Some(Message::ToolResult { call_id, result }) = resumed.messages().last() else {
        panic!(
            "expected a result for the orphaned call: {:?}",
            resumed.messages()
        );
    };
    assert_eq!(call_id, "c1");
    assert!(result.is_error);
}
