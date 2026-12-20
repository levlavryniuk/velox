//! Session files: what is written reloads equal, torn writes are tolerated, one process at a
//! time, and sessions can be found again.

#![cfg(test)]

use std::path::{Path, PathBuf};

use proptest::prelude::*;
use serde_json::json;
use tempfile::TempDir;
use velox_engine::{ModelRef, Recorded, Selection, Session, SessionError, SessionStore};
use velox_protocol::{
    AssistantBlock, AssistantMessage, ContentBlock, Cost, Image, Message, Origin, PluginEntry,
    StopReason, TextWithImages, ThinkingLevel, ToolCall, ToolResult, Usage,
};

const CWD: &str = "/work/project";

fn store(dir: &TempDir) -> SessionStore {
    SessionStore::new(dir.path())
}

fn cwd() -> PathBuf {
    PathBuf::from(CWD)
}

/// Every session file under `dir`.
fn session_files(dir: &TempDir) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for cwd_dir in std::fs::read_dir(dir.path()).unwrap() {
        for file in std::fs::read_dir(cwd_dir.unwrap().path()).unwrap() {
            files.push(file.unwrap().path());
        }
    }
    files
}

/// The one session file under `dir`.
fn session_file(dir: &TempDir) -> PathBuf {
    let mut files = session_files(dir);
    assert_eq!(files.len(), 1, "{files:?}");
    files.remove(0)
}

/// The lines of the one session file under `dir` after the header, which names the session,
/// without when each was written.
fn entries_without_dates(dir: &TempDir) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(session_file(dir)).unwrap();
    let entries = text.lines().skip(1).map(|line| {
        let mut entry: serde_json::Value = serde_json::from_str(line).unwrap();
        entry.as_object_mut().unwrap().remove("timestamp").unwrap();
        entry
    });
    entries.collect()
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

fn png(bytes: &[u8]) -> Image {
    Image {
        data: bytes.to_vec(),
    }
}

/// A user message of `text` whose `[image 1]` token stands for an image of `bytes`.
fn with_image(text: &str, bytes: &[u8]) -> Message {
    Message::user(TextWithImages::new(text).with_image(1, png(bytes)))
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
    assert_eq!(lines[0]["version"], 2);
    assert_eq!(lines[0]["id"], session.id().unwrap());
    assert_eq!(lines[0]["cwd"], CWD);
    assert_eq!(lines[1]["type"], "message");
    assert_eq!(lines[1]["message"]["role"], "user");
}

#[test]
fn a_user_message_with_images_is_stored_inline_and_reloads_equal() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    let id = session.id().unwrap().to_owned();
    let message = with_image("look at [image 1] closely", b"pixels");

    session.append_message(message.clone()).unwrap();
    drop(session);

    let text = std::fs::read_to_string(session_file(&dir)).unwrap();
    let line: serde_json::Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(
        line["message"]["content"][1],
        json!({ "type": "image", "data": "cGl4ZWxz" })
    );
    assert_eq!(store(&dir).open(&id).unwrap().messages(), [message]);
}

#[test]
fn amending_drops_the_images_of_the_discarded_turns() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    let kept = with_image("one [image 1]", b"kept");
    append_all(
        &mut session,
        &[
            kept.clone(),
            answer("ok"),
            with_image("two [image 1]", b"discarded"),
        ],
    );

    session.amend(1).unwrap();
    drop(session);

    let text = std::fs::read_to_string(session_file(&dir)).unwrap();
    assert!(text.contains("a2VwdA=="), "the kept image stays: {text}");
    assert!(
        !text.contains("ZGlzY2FyZGVk"),
        "the discarded image is gone: {text}"
    );
    let reopened = store(&dir).open_latest(&cwd()).unwrap().unwrap();
    assert_eq!(reopened.messages(), [kept, answer("ok")]);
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

/// A conversation of `turns`, each optionally preceded by a model switch, written to a fresh
/// session in `dir`. Returns the session, still open.
fn converse(dir: &TempDir, turns: Vec<(Vec<Message>, Option<String>)>) -> Session {
    let mut session = store(dir).create(&cwd());
    for (turn, switched_to) in turns {
        if let Some(name) = switched_to {
            session.record_model(&model(&name)).unwrap();
        }
        append_all(&mut session, &turn);
    }
    session
}

fn user_texts(messages: &[Message]) -> Vec<String> {
    messages.iter().filter_map(Message::user_text).collect()
}

/// The position of the `n`th user message of `messages`.
fn nth_user_message(messages: &[Message], n: usize) -> usize {
    messages
        .iter()
        .enumerate()
        .filter(|(_, message)| matches!(message, Message::User { .. }))
        .nth(n)
        .map(|(position, _)| position)
        .unwrap()
}

proptest! {
    #[test]
    fn amending_at_any_user_message_leaves_exactly_the_prefix(
        turns in prop::collection::vec((arb_turn(), prop::option::of("[a-z0-9-]{1,8}")), 1..8),
        at in any::<prop::sample::Index>(),
        persisted in any::<bool>(),
    ) {
        let dir = TempDir::new().unwrap();
        let mut session = if persisted {
            converse(&dir, turns.clone())
        } else {
            let mut ephemeral = Session::ephemeral();
            for (turn, _) in &turns {
                append_all(&mut ephemeral, turn);
            }
            ephemeral
        };
        let all = session.messages().to_vec();
        let users = user_texts(&all).len();
        prop_assume!(users > 0);
        let n = at.index(users);
        let kept = all[..nth_user_message(&all, n)].to_vec();

        session.amend(n).unwrap();

        prop_assert_eq!(session.messages(), kept.as_slice());
        if persisted {
            let id = session.id().unwrap().to_owned();
            // What the session says it holds is what the file holds.
            drop(session);
            let reopened = store(&dir).open(&id).unwrap();
            prop_assert_eq!(reopened.messages(), kept.as_slice());
        }
    }

    #[test]
    fn the_amended_session_is_the_file_a_session_that_never_went_further_would_have(
        turns in prop::collection::vec((arb_turn(), prop::option::of("[a-z0-9-]{1,8}")), 1..8),
        at in any::<prop::sample::Index>(),
        edited in text(),
        later_switch in prop::option::of("[a-z0-9-]{1,8}"),
    ) {
        let users = turns.iter().map(|(turn, _)| user_texts(turn).len()).sum::<usize>();
        prop_assume!(users > 0);
        let n = at.index(users);

        // The conversation, amended at user message `n` and carried on...
        let amended_dir = TempDir::new().unwrap();
        let mut amended = converse(&amended_dir, turns.clone());
        amended.amend(n).unwrap();
        if let Some(name) = &later_switch {
            amended.record_model(&model(name)).unwrap();
        }
        amended.append_message(Message::user(edited.clone())).unwrap();
        let amended_model = amended.model().cloned();
        drop(amended);

        // ...is what a conversation that stopped just before that message and went on from there
        // would have written: no trace of what came after remains.
        let fresh_dir = TempDir::new().unwrap();
        let mut kept_turns = Vec::new();
        let mut seen = 0;
        'collect: for (turn, switched_to) in turns {
            let mut kept_of_turn = Vec::new();
            for message in turn {
                if matches!(message, Message::User { .. }) {
                    if seen == n {
                        kept_turns.push((kept_of_turn, switched_to));
                        break 'collect;
                    }
                    seen += 1;
                }
                kept_of_turn.push(message);
            }
            kept_turns.push((kept_of_turn, switched_to));
        }
        let mut fresh = converse(&fresh_dir, kept_turns);
        if let Some(name) = &later_switch {
            fresh.record_model(&model(name)).unwrap();
        }
        fresh.append_message(Message::user(edited)).unwrap();
        let fresh_model = fresh.model().cloned();
        drop(fresh);

        prop_assert_eq!(amended_model, fresh_model);
        prop_assert_eq!(
            entries_without_dates(&amended_dir),
            entries_without_dates(&fresh_dir)
        );
    }
}

#[test]
fn amending_forgets_a_model_change_that_came_after_the_message() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session.record_model(&model("a")).unwrap();
    session.append_message(Message::user("one")).unwrap();
    session.record_model(&model("b")).unwrap();
    session.append_message(Message::user("two")).unwrap();

    session.amend(1).unwrap();
    assert_eq!(
        session.model(),
        Some(&model("b")),
        "b was in force before two"
    );
    session.amend(0).unwrap();

    assert_eq!(session.model(), Some(&model("a")));
    let id = session.id().unwrap().to_owned();
    drop(session);
    assert_eq!(store(&dir).open(&id).unwrap().model(), Some(&model("a")));
}

#[test]
fn an_amended_session_can_be_amended_again_and_reopened_then_amended() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    append_all(
        &mut session,
        &[
            Message::user("one"),
            answer("1"),
            Message::user("two"),
            answer("2"),
            Message::user("three"),
        ],
    );
    session.amend(2).unwrap();
    session
        .append_message(Message::user("three, edited"))
        .unwrap();
    let id = session.id().unwrap().to_owned();
    drop(session);

    let mut reopened = store(&dir).open(&id).unwrap();
    reopened.amend(1).unwrap();

    assert_eq!(reopened.messages(), [Message::user("one"), answer("1")]);
    reopened
        .append_message(Message::user("two, edited"))
        .unwrap();
    drop(reopened);
    let again = store(&dir).open(&id).unwrap();
    assert_eq!(
        user_texts(again.messages()),
        ["one", "two, edited"],
        "{:?}",
        again.messages()
    );
}

fn entry(kind: &str, data: serde_json::Value) -> PluginEntry {
    PluginEntry {
        kind: kind.to_owned(),
        data,
    }
}

#[test]
fn a_plugin_entry_is_written_with_its_plugin_and_read_back_by_that_plugin_only() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session.append_message(Message::user("hi")).unwrap();

    session
        .append_plugin_entry("todo", "item", json!({ "text": "ship" }))
        .unwrap();
    session
        .append_plugin_entry("notes", "note", json!("remember"))
        .unwrap();
    session
        .append_plugin_entry("todo", "done", json!(1))
        .unwrap();

    assert_eq!(
        session.plugin_entries("todo"),
        [
            entry("item", json!({ "text": "ship" })),
            entry("done", json!(1))
        ]
    );
    assert_eq!(
        session.plugin_entries("notes"),
        [entry("note", json!("remember"))]
    );
    assert_eq!(session.plugin_entries("nobody"), []);
    assert_eq!(
        entries_without_dates(&dir)[1],
        json!({ "type": "plugin", "plugin": "todo", "kind": "item", "data": { "text": "ship" } })
    );
    assert_eq!(session.messages(), [Message::user("hi")], "not a message");
}

#[test]
fn plugin_entries_survive_reopening_including_those_of_a_plugin_that_is_not_asked() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session.append_message(Message::user("hi")).unwrap();
    session
        .append_plugin_entry("todo", "item", json!("a"))
        .unwrap();
    session
        .append_plugin_entry("away", "state", json!("kept"))
        .unwrap();
    let id = session.id().unwrap().to_owned();
    drop(session);

    let mut reopened = store(&dir).open(&id).unwrap();
    reopened
        .append_plugin_entry("todo", "item", json!("b"))
        .unwrap();

    assert_eq!(
        reopened.plugin_entries("todo"),
        [entry("item", json!("a")), entry("item", json!("b"))]
    );
    assert_eq!(
        reopened.plugin_entries("away"),
        [entry("state", json!("kept"))]
    );
}

#[test]
fn amending_discards_the_plugin_entries_written_after_the_message_and_keeps_earlier_ones() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session
        .append_plugin_entry("todo", "before everything", json!(0))
        .unwrap();
    session.append_message(Message::user("one")).unwrap();
    session
        .append_plugin_entry("todo", "after one", json!(1))
        .unwrap();
    session.append_message(Message::user("two")).unwrap();
    session
        .append_plugin_entry("todo", "after two", json!(2))
        .unwrap();

    session.amend(1).unwrap();

    assert_eq!(
        session.plugin_entries("todo"),
        [
            entry("before everything", json!(0)),
            entry("after one", json!(1))
        ]
    );
    session.amend(0).unwrap();
    assert_eq!(
        session.plugin_entries("todo"),
        [entry("before everything", json!(0))]
    );
    let id = session.id().unwrap().to_owned();
    drop(session);
    assert_eq!(
        store(&dir).open(&id).unwrap().plugin_entries("todo"),
        [entry("before everything", json!(0))],
        "the file was cut too"
    );
}

#[test]
fn amending_answers_what_it_discarded_with_the_entries_of_each_plugin() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    session.append_message(Message::user("one")).unwrap();
    session
        .append_plugin_entry("todo", "kept", json!(0))
        .unwrap();
    session.append_message(Message::user("two")).unwrap();
    session
        .append_plugin_entry("todo", "first", json!(1))
        .unwrap();
    session
        .append_plugin_entry("notes", "other", json!(2))
        .unwrap();
    session.append_message(Message::user("three")).unwrap();
    session
        .append_plugin_entry("todo", "second", json!(3))
        .unwrap();

    let discarded = session.amend(1).unwrap();

    assert_eq!(
        discarded.messages,
        [Message::user("two"), Message::user("three")]
    );
    assert_eq!(
        discarded.entries_of("todo"),
        [entry("first", json!(1)), entry("second", json!(3))]
    );
    assert_eq!(discarded.entries_of("notes"), [entry("other", json!(2))]);
    assert_eq!(session.messages(), [Message::user("one")]);
}

#[test]
fn amending_a_message_that_is_not_there_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    append_all(&mut session, &[Message::user("one"), answer("1")]);

    let error = session.amend(1).unwrap_err();

    assert!(
        matches!(error, SessionError::NoSuchMessage { index: 1, count: 1 }),
        "{error}"
    );
    assert_eq!(session.messages().len(), 2);
}

#[test]
fn amending_after_a_repaired_torn_line_cuts_where_the_file_is() {
    let dir = TempDir::new().unwrap();
    let mut session = store(&dir).create(&cwd());
    append_all(&mut session, &[Message::user("one"), Message::user("two")]);
    drop(session);
    let path = session_file(&dir);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend_from_slice(b"{\"type\":\"mess");
    std::fs::write(&path, &bytes).unwrap();

    let mut reopened = store(&dir).open_latest(&cwd()).unwrap().unwrap();
    reopened.amend(1).unwrap();
    reopened.append_message(Message::user("2")).unwrap();
    drop(reopened);

    let again = store(&dir).open_latest(&cwd()).unwrap().unwrap();
    assert_eq!(user_texts(again.messages()), ["one", "2"]);
    assert_eq!(again.warnings(), Vec::<String>::new());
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

// Keep one fixture for every header version forever: opening each is the migration contract.
#[test]
fn version_1_golden_session_stays_loadable() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sessions");
    let session = SessionStore::new(root).open("v1-release").unwrap();

    assert_eq!(
        session.model(),
        Some(&Selection {
            model: ModelRef {
                provider: "openai".to_owned(),
                model: "gpt-5".to_owned(),
            },
            level: ThinkingLevel::High,
        })
    );
    assert_eq!(
        session.messages(),
        [
            Message::user("Keep this session readable after upgrades."),
            Message::Assistant(AssistantMessage {
                content: vec![AssistantBlock::Text {
                    text: "This v1 session is a compatibility fixture.".to_owned(),
                }],
                origin: Origin {
                    provider: "openai".to_owned(),
                    model: "gpt-5".to_owned(),
                },
                usage: Some(Usage {
                    input: 12,
                    output: 9,
                    cache_read: 0,
                    cache_write: 0,
                    cache_write_1h: None,
                    reasoning: None,
                    cost: None,
                }),
                stop_reason: StopReason::Stop,
            }),
        ]
    );
    assert_eq!(
        session.plugin_entries("release-notes"),
        [entry("published", json!({ "version": "0.2.0" }))]
    );
}

#[test]
fn version_2_golden_session_stays_loadable() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sessions");
    let session = SessionStore::new(root).open("v2-images").unwrap();

    assert_eq!(
        session.messages()[0],
        Message::user(
            TextWithImages::new("compare [image 1] with this")
                .with_image(1, png(&[0x89, b'P', b'N', b'G']))
        )
    );
    assert_eq!(
        session.messages()[1],
        Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::Text {
                text: "This v2 session is a compatibility fixture.".to_owned(),
            }],
            origin: Origin {
                provider: "anthropic".to_owned(),
                model: "claude-sonnet-4-6".to_owned(),
            },
            usage: Some(Usage {
                input: 12,
                output: 9,
                ..Usage::default()
            }),
            stop_reason: StopReason::Stop,
        })
    );
}

#[test]
fn a_version_1_session_goes_on_as_version_2() {
    let dir = TempDir::new().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sessions/-work-project/2026-10-25T00-00-00Z_v1-release.jsonl");
    let cwd_dir = dir.path().join("-work-project");
    std::fs::create_dir_all(&cwd_dir).unwrap();
    std::fs::copy(
        &fixture,
        cwd_dir.join("2026-10-25T00-00-00Z_v1-release.jsonl"),
    )
    .unwrap();
    let with_image = Message::user(TextWithImages::new("now [image 1]").with_image(1, png(b"new")));

    let mut session = store(&dir).open("v1-release").unwrap();
    session.append_message(with_image.clone()).unwrap();
    drop(session);
    let reopened = store(&dir).open("v1-release").unwrap();

    assert_eq!(
        reopened.messages()[0],
        Message::User {
            content: vec![ContentBlock::text(
                "Keep this session readable after upgrades."
            )],
        }
    );
    assert_eq!(reopened.messages()[2], with_image);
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
                supported: 2,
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

/// A session with a user message, which stays open (and so locked) while the test holds it.
fn held_open(dir: &TempDir) -> Session {
    let mut held = store(dir).create(&cwd());
    held.append_message(Message::user("hi")).unwrap();
    held
}

#[test]
fn a_session_another_process_has_open_is_continued_in_a_copy_with_a_warning() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let id = held.id().unwrap().to_owned();

    let copy = store(&dir).open(&id).unwrap();

    assert_ne!(copy.id(), Some(id.as_str()));
    assert_eq!(copy.messages(), held.messages());
    assert_eq!(copy.warnings().len(), 1, "{:?}", copy.warnings());
    assert!(copy.warnings()[0].contains("another velox process"));
    assert!(copy.warnings()[0].contains(&id));
}

#[test]
fn opening_a_session_another_process_has_open_creates_no_file_until_something_is_written() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let id = held.id().unwrap().to_owned();

    let mut copy = store(&dir).open(&id).unwrap();

    assert_eq!(session_files(&dir).len(), 1, "only the original's file");
    copy.append_message(Message::user("first words in the copy"))
        .unwrap();
    assert_eq!(session_files(&dir).len(), 2, "the copy's file now exists");
}

#[test]
fn a_copy_carries_the_images_of_the_history_it_inherits() {
    let dir = TempDir::new().unwrap();
    let mut held = store(&dir).create(&cwd());
    let inherited = with_image("see [image 1]", b"inherited");
    held.append_message(inherited.clone()).unwrap();
    let mut copy = store(&dir).open(held.id().unwrap()).unwrap();
    let copy_id = copy.id().unwrap().to_owned();

    copy.append_message(Message::user("more")).unwrap();
    drop(copy);

    let reopened = store(&dir).open(&copy_id).unwrap();
    assert_eq!(reopened.messages(), [inherited, Message::user("more")]);
}

#[test]
fn a_copy_that_was_never_written_to_is_not_listed() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let id = held.id().unwrap().to_owned();

    let _copy = store(&dir).open(&id).unwrap();

    let listed = store(&dir).list_sessions(&cwd()).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
}

#[test]
fn a_copy_holds_the_inherited_history_and_the_first_message_once_written() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let id = held.id().unwrap().to_owned();
    let mut copy = store(&dir).open(&id).unwrap();
    let copy_id = copy.id().unwrap().to_owned();

    copy.append_message(Message::user("first words in the copy"))
        .unwrap();
    drop(copy);

    let reopened = store(&dir).open(&copy_id).unwrap();
    assert_eq!(
        user_texts(reopened.messages()),
        ["hi", "first words in the copy"]
    );
}

/// What a plugin keeps beside `session`: a directory named like it, as the files plugin keeps
/// before-images, and a draft file, which is the TUI's.
fn keep_beside(session: &Path) -> PathBuf {
    let images = session.with_extension("checkpoints");
    std::fs::create_dir(&images).unwrap();
    std::fs::write(images.join("ab12"), "old content").unwrap();
    std::fs::write(session.with_extension("draft"), "unsent").unwrap();
    images.join("ab12")
}

#[test]
fn a_copy_takes_what_plugins_keep_beside_the_original_once_it_is_written() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let image = keep_beside(held.file().unwrap());
    let mut copy = store(&dir).open(held.id().unwrap()).unwrap();
    let copied = copy
        .file()
        .unwrap()
        .with_extension("checkpoints")
        .join("ab12");
    assert!(!copied.exists(), "opening the copy leaves nothing behind");

    copy.append_message(Message::user("in the copy")).unwrap();

    assert_eq!(std::fs::read_to_string(&copied).unwrap(), "old content");
    let inode =
        |path: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(path).unwrap());
    assert_eq!(inode(&copied), inode(&image), "linked, not copied");
    assert!(
        !copy.file().unwrap().with_extension("draft").exists(),
        "a fork starts with its own draft"
    );
}

#[test]
fn a_copy_takes_what_plugins_keep_beside_the_original_before_it_amends() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    keep_beside(held.file().unwrap());
    let mut copy = store(&dir).open(held.id().unwrap()).unwrap();

    copy.amend(0).unwrap();

    let copied = copy
        .file()
        .unwrap()
        .with_extension("checkpoints")
        .join("ab12");
    assert_eq!(std::fs::read_to_string(copied).unwrap(), "old content");
}

#[test]
fn a_copy_can_amend_inherited_history_before_anything_is_written() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let id = held.id().unwrap().to_owned();
    let mut copy = store(&dir).open(&id).unwrap();
    let copy_id = copy.id().unwrap().to_owned();

    copy.amend(0).unwrap();
    copy.append_message(Message::user("edited")).unwrap();
    drop(copy);

    let reopened = store(&dir).open(&copy_id).unwrap();
    assert_eq!(user_texts(reopened.messages()), ["edited"]);
}

#[test]
fn the_copy_and_the_original_each_keep_only_their_own_entries() {
    let dir = TempDir::new().unwrap();
    let mut held = held_open(&dir);
    let id = held.id().unwrap().to_owned();
    let mut copy = store(&dir).open(&id).unwrap();
    let copy_id = copy.id().unwrap().to_owned();

    held.append_message(Message::user("said in the original"))
        .unwrap();
    copy.append_message(Message::user("said in the copy"))
        .unwrap();
    drop((held, copy));

    let original = store(&dir).open(&id).unwrap();
    let copy = store(&dir).open(&copy_id).unwrap();
    assert_eq!(
        user_texts(original.messages()),
        ["hi", "said in the original"]
    );
    assert_eq!(user_texts(copy.messages()), ["hi", "said in the copy"]);
}

#[test]
fn continuing_the_latest_session_continues_in_a_copy_when_another_process_has_it_open() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);

    let copy = store(&dir).open_latest(&cwd()).unwrap().unwrap();

    assert_ne!(copy.id(), held.id());
    assert_eq!(copy.messages(), held.messages());
}

#[test]
fn a_copy_keeps_the_model_and_the_plugin_entries_of_the_original() {
    let dir = TempDir::new().unwrap();
    let mut held = held_open(&dir);
    held.record_model(&at_level("big", ThinkingLevel::High))
        .unwrap();
    held.append_plugin_entry("todo", "item", json!({ "text": "ship" }))
        .unwrap();
    let id = held.id().unwrap().to_owned();

    let copy = store(&dir).open(&id).unwrap();

    assert_eq!(copy.model(), Some(&at_level("big", ThinkingLevel::High)));
    assert_eq!(
        copy.plugin_entries("todo"),
        [entry("item", json!({ "text": "ship" }))]
    );
}

#[test]
fn a_copy_leaves_out_the_entry_the_other_process_was_still_writing() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let id = held.id().unwrap().to_owned();
    let path = session_file(&dir);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend_from_slice(b"{\"type\":\"mess");
    std::fs::write(&path, &bytes).unwrap();

    let copy = store(&dir).open(&id).unwrap();

    assert_eq!(user_texts(copy.messages()), ["hi"]);
    assert_eq!(copy.warnings().len(), 1, "only the fork warning");
}

#[test]
fn a_session_is_opened_in_place_once_the_other_process_lets_go_of_it() {
    let dir = TempDir::new().unwrap();
    let held = held_open(&dir);
    let id = held.id().unwrap().to_owned();
    drop(held);

    let reopened = store(&dir).open(&id).unwrap();

    assert_eq!(reopened.id(), Some(id.as_str()));
    assert_eq!(reopened.warnings(), Vec::<String>::new());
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
fn histories_hold_what_each_readable_session_of_the_working_directory_recorded() {
    let dir = TempDir::new().unwrap();
    let mut held = held_open(&dir);
    held.record_model(&model("m")).unwrap();
    held.append_plugin_entry("files", "file_change", json!({ "path": "a" }))
        .unwrap();
    let cwd_dir = session_file(&dir).parent().unwrap().to_owned();
    std::fs::write(cwd_dir.join("junk.jsonl"), "garbage").unwrap();
    session_with(&store(&dir), Path::new("/elsewhere"), &["not mine"]);

    let histories: Vec<_> = store(&dir).histories(&cwd()).unwrap().collect();

    assert_eq!(histories.len(), 1, "{histories:?}");
    assert_eq!(histories[0].id, held.id().unwrap());
    let recorded: Vec<_> = histories[0]
        .entries
        .iter()
        .map(|entry| entry.recorded.clone())
        .collect();
    assert_eq!(
        recorded,
        [
            Recorded::Message(Message::user("hi")),
            Recorded::Selection(model("m")),
            Recorded::Plugin {
                plugin: "files".to_owned(),
                entry: PluginEntry {
                    kind: "file_change".to_owned(),
                    data: json!({ "path": "a" }),
                },
            },
        ]
    );
}

#[test]
fn an_entry_says_when_it_was_written_and_a_copy_keeps_that() {
    let dir = TempDir::new().unwrap();
    let before = jiff::Timestamp::now();
    let held = held_open(&dir);
    let written_at = |id: &str| {
        let mut histories = store(&dir).histories(&cwd()).unwrap();
        let history = histories.find(|history| history.id == id).unwrap();
        history.entries[0].written
    };
    let written = written_at(held.id().unwrap());
    assert!(
        written.is_some_and(|written| before <= written && written <= jiff::Timestamp::now()),
        "{written:?}"
    );

    let mut copy = store(&dir).open(held.id().unwrap()).unwrap();
    copy.append_message(Message::user("more")).unwrap();

    assert_eq!(written_at(copy.id().unwrap()), written);
}

#[test]
fn an_entry_of_a_file_that_did_not_date_its_entries_is_read_as_undated() {
    let dir = TempDir::new().unwrap();
    drop(held_open(&dir));
    let file = session_file(&dir);
    let undated: Vec<String> = std::fs::read_to_string(&file)
        .unwrap()
        .lines()
        .map(|line| {
            let mut line: serde_json::Value = serde_json::from_str(line).unwrap();
            if line["type"] == "message" {
                line.as_object_mut().unwrap().remove("timestamp").unwrap();
            }
            format!("{line}\n")
        })
        .collect();
    std::fs::write(&file, undated.concat()).unwrap();

    let history = store(&dir).histories(&cwd()).unwrap().next().unwrap();

    assert_eq!(history.entries.len(), 1);
    assert_eq!(history.entries[0].written, None);
    let reopened = store(&dir).open(&history.id).unwrap();
    assert_eq!(reopened.messages(), [Message::user("hi")]);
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
