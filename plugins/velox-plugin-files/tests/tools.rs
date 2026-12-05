//! The `files` tools through the wire `Plugin` trait, against a tempdir, in-process and as a
//! subprocess.

#![cfg(test)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use velox_plugin_files::{ID, plugin};
use velox_sdk::{
    Cancel, ContentBlock, DisplayRequest, EventKind, ExecutionMode, Hook, InitializeParams,
    Manifest, PROTOCOL_VERSION, Plugin, PluginEvent, Role, SessionStartReason, ToolCx, ToolOutput,
    ToolResult,
};
use velox_test_fakes::{Transport, plain};

async fn load(transport: Transport) -> (Arc<dyn Plugin>, Manifest) {
    let plugin = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-files"));
    let manifest = plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({}),
        })
        .await
        .unwrap();
    (plugin, manifest)
}

async fn call(transport: Transport, tool: &str, args: Value) -> ToolResult {
    let (plugin, _) = load(transport).await;
    let cx = ToolCx::new(Cancel::new(), |_| {});
    plugin.call_tool(tool, args, &cx).await
}

/// One loaded plugin that keeps what it has read between calls, as a Core session does.
struct Session {
    plugin: Arc<dyn Plugin>,
}

impl Session {
    async fn start(transport: Transport) -> Self {
        Self {
            plugin: load(transport).await.0,
        }
    }

    async fn call(&self, tool: &str, args: Value) -> ToolResult {
        let cx = ToolCx::new(Cancel::new(), |_| {});
        self.plugin.call_tool(tool, args, &cx).await
    }

    async fn read(&self, path: &str) -> ToolResult {
        self.call("read", json!({ "path": path })).await
    }

    async fn write(&self, path: &str, content: &str) -> ToolResult {
        self.call("write", json!({ "path": path, "content": content }))
            .await
    }

    async fn replace(&self, path: &str, old_text: &str, new_text: &str) -> ToolResult {
        let edit = json!({ "old_text": old_text, "new_text": new_text });
        self.call("edit", json!({ "path": path, "edits": [edit] }))
            .await
    }
}

/// A file made by someone else, as a Peer, an editor or a formatter would.
fn file_with(dir: &TempDir, name: &str, content: &str) -> String {
    let path = at(dir, name);
    std::fs::write(&path, content).unwrap();
    path
}

fn content(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// What the plugin renders for one request, as text, and the role of its first span.
async fn rendered(transport: Transport, request: DisplayRequest) -> Option<(Vec<String>, Role)> {
    let (plugin, _) = load(transport).await;
    let answer = plugin.display(vec![request]).await.remove(0)?;
    let role = answer.first()?.spans.first()?.role;
    Some((plain(&answer), role))
}

fn call_of(tool: &str, args: Value) -> DisplayRequest {
    DisplayRequest::Call {
        tool: tool.to_owned(),
        args,
    }
}

fn at(dir: &TempDir, name: &str) -> String {
    dir.path().join(name).to_str().unwrap().to_owned()
}

fn text(result: &ToolResult) -> String {
    result.text()
}

velox_test_fakes::over_both_transports! {
    async fn a_read_call_shows_its_path_and_the_lines_asked_for(transport) {
        let whole = rendered(transport, call_of("read", json!({ "path": "src/main.rs" }))).await;
        let part = rendered(
            transport,
            call_of("read", json!({ "path": "src/main.rs", "offset": 10, "limit": 5 })),
        )
        .await;
        let from = rendered(transport, call_of("read", json!({ "path": "a", "offset": 3 }))).await;

        assert_eq!(whole, Some((vec!["read src/main.rs".to_owned()], Role::Accent)));
        assert_eq!(part.unwrap().0, ["read src/main.rs:10-14"]);
        assert_eq!(from.unwrap().0, ["read a:3-"]);
    }

    async fn reading_a_skill_shows_its_name_instead_of_its_path(transport) {
        let skill = rendered(
            transport,
            call_of("read", json!({ "path": "/home/me/.agents/skills/review/SKILL.md" })),
        )
        .await;
        let part = rendered(
            transport,
            call_of("read", json!({ "path": "skills/review/SKILL.md", "offset": 5 })),
        )
        .await;
        let reference = rendered(
            transport,
            call_of("read", json!({ "path": "skills/review/checklist.md" })),
        )
        .await;
        let bare = rendered(transport, call_of("read", json!({ "path": "SKILL.md" }))).await;

        assert_eq!(skill, Some((vec!["skill review".to_owned()], Role::Accent)));
        assert_eq!(part.unwrap().0, ["skill review:5-"]);
        assert_eq!(reference.unwrap().0, ["read skills/review/checklist.md"]);
        assert_eq!(bare.unwrap().0, ["read SKILL.md"]);
    }

    async fn a_write_call_shows_how_much_it_writes(transport) {
        let one = rendered(
            transport,
            call_of("write", json!({ "path": "a.txt", "content": "x" })),
        )
        .await;
        let two = rendered(
            transport,
            call_of("write", json!({ "path": "a.txt", "content": "x\ny\n" })),
        )
        .await;

        assert_eq!(one.unwrap().0, ["write a.txt (1 line)"]);
        assert_eq!(two.unwrap().0, ["write a.txt (2 lines)"]);
    }

    async fn an_edit_shows_what_it_removed_and_what_it_added(transport) {
        let args = json!({
            "path": "a.txt",
            "edits": [
                { "old_text": "one\ntwo", "new_text": "1" },
                { "old_text": "x", "new_text": "y" },
            ],
        });
        let header = rendered(transport, call_of("edit", args.clone())).await;
        let done = rendered(
            transport,
            DisplayRequest::Result {
                tool: "edit".to_owned(),
                args: args.clone(),
                result: ToolResult::success(ToolOutput::text("Edited")),
                partial: false,
            },
        )
        .await;
        let failed = rendered(
            transport,
            DisplayRequest::Result {
                tool: "edit".to_owned(),
                args,
                result: ToolResult::error("edit 1: no match"),
                partial: false,
            },
        )
        .await;

        assert_eq!(header.unwrap().0, ["edit a.txt (2 edits)"]);
        let (lines, role) = done.unwrap();
        assert_eq!(lines, ["- one", "- two", "+ 1", "- x", "+ y"]);
        assert_eq!(role, Role::Error);
        assert_eq!(failed, None, "a failed edit changed nothing to show");
    }

    async fn a_call_that_does_not_fit_the_schema_is_left_to_the_default(transport) {
        let shown = rendered(transport, call_of("read", json!({ "path": 3 }))).await;
        let unknown = rendered(transport, call_of("grep", json!({}))).await;

        assert_eq!(shown, None);
        assert_eq!(unknown, None);
    }

    async fn the_manifest_declares_read_write_and_edit(transport) {
        let (_, manifest) = load(transport).await;

        assert_eq!(manifest.id, ID);
        assert_eq!(manifest.config_schema, None);
        let tools: Vec<_> = manifest
            .tools
            .iter()
            .map(|tool| (tool.name.as_str(), tool.mode))
            .collect();
        assert_eq!(
            tools,
            [
                ("read", ExecutionMode::Parallel),
                ("write", ExecutionMode::Sequential),
                ("edit", ExecutionMode::Sequential),
            ]
        );
        for tool in &manifest.tools {
            assert_eq!(tool.parameters["type"], "object", "{}", tool.name);
        }
    }

    async fn it_contributes_one_prompt_section_naming_its_tools(transport) {
        let (plugin, manifest) = load(transport).await;

        assert_eq!(manifest.hooks, [Hook::SystemPrompt, Hook::Amend]);
        let sections = plugin.system_prompt().await.unwrap();
        assert_eq!(sections.len(), 1);
        for tool in ["`read`", "`edit`", "`write`"] {
            assert!(sections[0].text.contains(tool), "{tool}");
        }
    }

    async fn write_creates_missing_directories_and_read_returns_the_content(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "deep/nested/hello.txt");

        let written = call(transport,
            "write",
            json!({ "path": path, "content": "hello\nworld\n" }),
        )
        .await;
        assert!(!written.is_error, "{}", text(&written));
        assert_eq!(written.details["bytes"], 12);

        let read = call(transport, "read", json!({ "path": path })).await;
        assert!(!read.is_error, "{}", text(&read));
        assert_eq!(text(&read), "hello\nworld\n");
        assert_eq!(read.details["total_lines"], 2);
        assert_eq!(read.details["truncated"], false);
    }

    async fn write_replaces_an_existing_file(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "a.txt");
        std::fs::write(&path, "old old old").unwrap();
        let session = Session::start(transport).await;
        session.read(&path).await;

        let written = session.write(&path, "new").await;

        assert!(!written.is_error, "{}", text(&written));
        assert_eq!(content(&path), "new");
    }

    async fn read_returns_the_requested_lines_and_says_how_to_continue(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "lines.txt");
        std::fs::write(&path, "one\ntwo\nthree\nfour\n").unwrap();

        let read = call(transport, "read", json!({ "path": path, "offset": 2, "limit": 2 })).await;

        assert_eq!(
            text(&read),
            "two\nthree\n\n[Showing lines 2-3 of 4. Use offset=4 to continue.]"
        );
        assert_eq!(read.details["truncated"], true);
    }

    async fn lines_read_from_a_crlf_file_can_be_edited_as_they_were_shown(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "windows.txt");
        std::fs::write(&path, "one\r\ntwo\r\nthree\r\n").unwrap();
        let session = Session::start(transport).await;

        let shown = text(&session.read(&path).await);
        let old_text = shown.split_inclusive('\n').take(2).collect::<String>();
        let edited = session.replace(&path, &old_text, "1\r\n2\r\n").await;

        assert!(!edited.is_error, "{}", text(&edited));
        assert_eq!(content(&path), "1\r\n2\r\nthree\r\n");
    }

    async fn a_last_line_without_an_ending_reads_without_one(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "unended.txt", "one\ntwo");

        let read = call(transport, "read", json!({ "path": path })).await;

        assert_eq!(text(&read), "one\ntwo");
    }

    async fn reading_a_missing_file_is_an_error_result_naming_the_path(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "missing.txt");

        let read = call(transport, "read", json!({ "path": path })).await;

        assert!(read.is_error);
        assert!(text(&read).contains(&path), "{}", text(&read));
    }

    async fn reading_a_binary_file_is_an_error_result(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "blob.bin");
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();

        let read = call(transport, "read", json!({ "path": path })).await;

        assert!(read.is_error);
        assert!(text(&read).contains("not a UTF-8 text file"));
    }

    async fn reading_a_jpeg_returns_a_png_the_model_can_see(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "photo.jpg");
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::new(40, 30))
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(&path, jpeg.into_inner()).unwrap();

        let read = call(transport, "read", json!({ "path": path })).await;

        assert!(!read.is_error, "{}", text(&read));
        let [ContentBlock::Text { text: caption }, ContentBlock::Image(picture)] =
            read.content.as_slice()
        else {
            panic!("expected a caption and an image: {:?}", read.content);
        };
        assert!(caption.ends_with("image, 40×30"), "{caption}");
        assert_eq!(
            image::guess_format(&picture.data).unwrap(),
            image::ImageFormat::Png
        );
        assert_eq!((read.details["width"].as_u64(), read.details["height"].as_u64()), (Some(40), Some(30)));
        assert_eq!(read.details["path"], std::fs::canonicalize(&path).unwrap().to_str().unwrap());
        assert_eq!(read.details["fingerprint"]["size"], std::fs::metadata(&path).unwrap().len());
    }

    async fn edit_replaces_text_and_reports_the_count(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "code.rs");
        std::fs::write(&path, "fn a() {}\nfn b() {}\n").unwrap();
        let session = Session::start(transport).await;
        session.read(&path).await;

        let edited = session
            .call(
                "edit",
                json!({ "path": path, "edits": [
                    { "old_text": "fn a()", "new_text": "fn alpha()" },
                    { "old_text": "fn b()", "new_text": "fn beta()" },
                ]}),
            )
            .await;

        assert!(!edited.is_error, "{}", text(&edited));
        assert_eq!(edited.details["edits"], 2);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "fn alpha() {}\nfn beta() {}\n"
        );
    }

    async fn a_failing_edit_leaves_the_file_untouched(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "code.rs");
        std::fs::write(&path, "one two").unwrap();
        let session = Session::start(transport).await;
        session.read(&path).await;

        let edited = session
            .call(
                "edit",
                json!({ "path": path, "edits": [
                    { "old_text": "one", "new_text": "1" },
                    { "old_text": "three", "new_text": "3" },
                ]}),
            )
            .await;

        assert!(edited.is_error);
        assert!(text(&edited).starts_with("edit 2:"), "{}", text(&edited));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one two");
    }

    async fn editing_a_missing_file_is_an_error_result(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "missing.rs");

        let edited = call(transport,
            "edit",
            json!({ "path": path, "edits": [{ "old_text": "a", "new_text": "b" }] }),
        )
        .await;

        assert!(edited.is_error);
        assert!(!Path::new(&path).exists());
    }

    async fn an_edit_or_write_to_a_file_changed_since_the_read_is_rejected(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "mine");
        let session = Session::start(transport).await;
        session.read(&path).await;
        std::fs::write(&path, "theirs").unwrap();

        let edited = session.replace(&path, "theirs", "ours").await;
        let written = session.write(&path, "ours").await;

        for refused in [&edited, &written] {
            assert!(refused.is_error);
            assert!(text(refused).contains("changed since you last read"), "{}", text(refused));
            assert!(text(refused).contains("`read`"), "{}", text(refused));
        }
        assert_eq!(content(&path), "theirs");
    }

    async fn rereading_a_changed_file_allows_changing_it(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "mine");
        let session = Session::start(transport).await;
        session.read(&path).await;
        std::fs::write(&path, "theirs").unwrap();
        session.read(&path).await;

        let edited = session.replace(&path, "theirs", "ours").await;

        assert!(!edited.is_error, "{}", text(&edited));
        assert_eq!(content(&path), "ours");
    }

    async fn rewriting_a_file_with_the_same_content_is_not_a_change(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "same");
        let session = Session::start(transport).await;
        session.read(&path).await;
        std::fs::write(&path, "same").unwrap();

        let edited = session.replace(&path, "same", "other").await;

        assert!(!edited.is_error, "{}", text(&edited));
    }

    async fn an_edit_or_write_to_an_existing_file_never_read_is_rejected(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "untouched");
        let session = Session::start(transport).await;

        let edited = session.replace(&path, "untouched", "changed").await;
        let written = session.write(&path, "changed").await;

        for refused in [&edited, &written] {
            assert!(refused.is_error);
            assert!(text(refused).contains("has not been read"), "{}", text(refused));
            assert!(text(refused).contains("`read`"), "{}", text(refused));
        }
        assert_eq!(content(&path), "untouched");
    }

    async fn a_file_may_be_created_and_then_changed_without_a_read(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "new/a.txt");
        let session = Session::start(transport).await;

        let created = session.write(&path, "one").await;
        let edited = session.replace(&path, "one", "two").await;
        let rewritten = session.write(&path, "three").await;
        let edited_again = session.replace(&path, "three", "four").await;

        for result in [&created, &edited, &rewritten, &edited_again] {
            assert!(!result.is_error, "{}", text(result));
        }
        assert_eq!(content(&path), "four");
    }

    async fn a_partial_read_counts_as_having_read_the_file(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "one\ntwo\nthree\n");
        let session = Session::start(transport).await;
        session
            .call("read", json!({ "path": path, "offset": 2, "limit": 1 }))
            .await;

        let edited = session.replace(&path, "three", "3").await;

        assert!(!edited.is_error, "{}", text(&edited));
    }

    async fn a_file_is_the_same_file_through_a_symlink(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "real.txt", "one");
        let link = at(&dir, "link.txt");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let session = Session::start(transport).await;
        session.read(&link).await;

        let edited = session.replace(&path, "one", "two").await;

        assert!(!edited.is_error, "{}", text(&edited));
    }

    async fn a_rejected_attempt_does_not_refresh_what_the_session_knows(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "mine");
        let session = Session::start(transport).await;
        session.read(&path).await;
        std::fs::write(&path, "theirs").unwrap();
        session.write(&path, "ours").await;

        let again = session.write(&path, "ours").await;

        assert!(again.is_error);
        assert_eq!(content(&path), "theirs");
    }

    async fn every_successful_tool_result_carries_the_path_and_fingerprint_it_remembers(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "one\n");
        let canonical = std::fs::canonicalize(&path).unwrap();
        let session = Session::start(transport).await;

        let read = session.read(&path).await;
        let edited = session.replace(&path, "one", "two").await;
        let reread = session.read(&path).await;
        let rewritten = session.write(&path, "three\n").await;
        let reread_after_write = session.read(&path).await;

        for result in [&read, &edited, &reread, &rewritten, &reread_after_write] {
            assert_eq!(result.details["path"], canonical.to_str().unwrap());
        }
        assert_eq!(read.details["fingerprint"]["size"], 4);
        assert_eq!(read.details["fingerprint"]["sha256"].as_str().unwrap().len(), 64);
        assert_eq!(edited.details["fingerprint"], reread.details["fingerprint"]);
        assert_eq!(rewritten.details["fingerprint"], reread_after_write.details["fingerprint"]);
        assert_ne!(read.details["fingerprint"], edited.details["fingerprint"]);
    }

    async fn a_failed_call_does_not_publish_a_fingerprint(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "one");
        let session = Session::start(transport).await;

        let refused = session.replace(&path, "one", "two").await;

        assert!(refused.is_error);
        assert_eq!(refused.details, Value::Null);
    }

    async fn a_new_session_must_read_a_file_again_before_changing_it(transport) {
        for reason in [
            SessionStartReason::Startup,
            SessionStartReason::Resume,
            SessionStartReason::New,
            SessionStartReason::Amend,
            SessionStartReason::Reload,
        ] {
            let dir = TempDir::new().unwrap();
            let path = file_with(&dir, "a.txt", "one");
            let session = Session::start(transport).await;
            session.read(&path).await;

            start_session(&session, reason, &path).await;
            let stale = session.replace(&path, "one", "two").await;
            session.read(&path).await;
            let fresh = session.replace(&path, "one", "two").await;

            assert!(stale.is_error, "{reason:?}");
            assert!(text(&stale).contains("has not been read"), "{reason:?}");
            assert!(!fresh.is_error, "{reason:?}: {}", text(&fresh));
        }
    }

    async fn a_file_changed_after_the_sessions_own_write_is_rejected(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "a.txt");
        let session = Session::start(transport).await;
        session.write(&path, "ours").await;
        std::fs::write(&path, "theirs").unwrap();

        let edited = session.replace(&path, "theirs", "ours again").await;

        assert!(edited.is_error);
        assert!(text(&edited).contains("changed since you last read"), "{}", text(&edited));
        assert_eq!(content(&path), "theirs");
    }

    async fn an_image_that_cannot_be_decoded_does_not_count_as_read(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "broken.jpg");
        std::fs::write(&path, [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01]).unwrap();
        let session = Session::start(transport).await;

        let read = session.read(&path).await;
        let written = session.write(&path, "replaced").await;

        assert!(read.is_error);
        assert!(written.is_error);
        assert_eq!(std::fs::read(&path).unwrap(), [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01]);
    }

    async fn read_refuses_what_is_not_a_regular_file_without_waiting_on_it(transport) {
        let dir = TempDir::new().unwrap();
        let fifo = at(&dir, "pipe");
        nix::unistd::mkfifo(fifo.as_str(), nix::sys::stat::Mode::S_IRWXU).unwrap();
        let directory = dir.path().to_str().unwrap();

        for (path, kind) in [(fifo.as_str(), "a FIFO"), ("/dev/null", "a device"), (directory, "a directory")] {
            let read = tokio::time::timeout(
                Duration::from_secs(10),
                call(transport, "read", json!({ "path": path })),
            )
            .await
            .unwrap_or_else(|_| panic!("read waited on {path}"));

            assert!(read.is_error, "{path}: {}", text(&read));
            assert!(text(&read).contains(kind), "{path}: {}", text(&read));
        }
    }

    async fn a_file_over_the_cap_is_refused_with_what_to_do_instead(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "huge.log");
        let huge = 1 << 30;
        std::fs::File::create(&path).unwrap().set_len(huge).unwrap();
        let session = Session::start(transport).await;

        let read = session.read(&path).await;
        let edited = session.replace(&path, "a", "b").await;
        let written = session.write(&path, "small").await;

        for result in [read, edited, written] {
            assert!(result.is_error);
            assert!(text(&result).contains("shell commands"), "{}", text(&result));
        }
        assert_eq!(std::fs::metadata(&path).unwrap().len(), huge);
    }

    async fn a_read_asking_for_lines_near_the_integer_maximum_answers_sanely(transport) {
        let dir = TempDir::new().unwrap();
        let path = file_with(&dir, "a.txt", "one\ntwo\nthree\n");
        let huge = json!({ "path": path, "offset": usize::MAX, "limit": usize::MAX });
        let from_two = json!({ "path": path, "offset": 2, "limit": usize::MAX });

        let past_the_end = rendered(transport, call_of("read", huge.clone())).await;
        let rest = rendered(transport, call_of("read", from_two.clone())).await;
        let read_past_the_end = call(transport, "read", huge).await;
        let read_rest = call(transport, "read", from_two).await;

        assert_eq!(past_the_end.unwrap().0, [format!("read {path}:{}-{}", usize::MAX, usize::MAX)]);
        assert_eq!(rest.unwrap().0, [format!("read {path}:2-2001")]);
        assert!(read_past_the_end.is_error);
        assert_eq!(text(&read_rest), "two\nthree\n");
    }

    async fn malformed_arguments_are_an_error_result_not_a_crash(transport) {
        let result = call(transport, "read", json!({ "path": 7 })).await;

        assert!(result.is_error);
        assert!(text(&result).starts_with("invalid arguments"));
    }
}

/// Starts a session as the Core does, then waits until the plugin has handled it. A subprocess
/// handles events apart from calls, so the event is only known to have landed once an edit that
/// can change nothing (its `old_text` is nowhere in the file) is turned away for want of a read.
async fn start_session(session: &Session, reason: SessionStartReason, path: &str) {
    session
        .plugin
        .event(PluginEvent::SessionStart { reason })
        .await;
    for _ in 0..200 {
        let probe = session.replace(path, "\0 never in the file", "").await;
        if text(&probe).contains("has not been read") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the plugin kept what it had read across {reason:?}");
}

#[tokio::test]
async fn the_manifest_subscribes_to_session_start() {
    let (_, manifest) = load(Transport::InProcess).await;

    assert_eq!(manifest.events, [EventKind::SessionStart]);
}

/// From now on, a write past `limit` bytes fails as one on a full disk does, for the rest of
/// this test's process (nextest runs each test in a process of its own). The signal a write over
/// the limit raises is caught, so the write fails instead of killing the process.
fn fail_writes_past(limit: u64) -> tokio::signal::unix::Signal {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    use tokio::signal::unix::{SignalKind, signal};

    let caught = signal(SignalKind::from_raw(nix::libc::SIGXFSZ)).unwrap();
    let (_, hard) = getrlimit(Resource::RLIMIT_FSIZE).unwrap();
    setrlimit(Resource::RLIMIT_FSIZE, limit, hard).unwrap();
    caught
}

mod a_write_that_fails_partway {
    use std::os::unix::fs::MetadataExt as _;

    use super::*;

    const OLD: &str = "old content\n";
    /// More than the disk takes.
    const TOO_MUCH: usize = 4096;

    /// A session that has read a file holding [`OLD`], on a disk that takes no more than 1 KiB
    /// per file.
    struct FullDisk {
        dir: TempDir,
        path: String,
        session: Session,
        _caught: tokio::signal::unix::Signal,
    }

    impl FullDisk {
        async fn after_a_read() -> Self {
            let dir = TempDir::new().unwrap();
            let path = file_with(&dir, "kept.txt", OLD);
            let session = Session::start(Transport::InProcess).await;
            session.read(&path).await;
            let caught = fail_writes_past(1024);
            Self {
                dir,
                path,
                session,
                _caught: caught,
            }
        }
    }

    fn inode(path: &str) -> u64 {
        std::fs::metadata(path).unwrap().ino()
    }

    #[tokio::test]
    async fn of_write_leaves_the_same_file_with_the_old_content_and_says_it_failed() {
        let disk = FullDisk::after_a_read().await;
        let before = inode(&disk.path);

        let written = disk.session.write(&disk.path, &"x".repeat(TOO_MUCH)).await;

        assert!(written.is_error, "{}", text(&written));
        assert!(
            text(&written).contains("cannot write"),
            "{}",
            text(&written)
        );
        assert_eq!(content(&disk.path), OLD);
        assert_eq!(
            inode(&disk.path),
            before,
            "the file was replaced, not written back"
        );
    }

    #[tokio::test]
    async fn of_edit_leaves_the_old_content_and_says_it_failed() {
        let disk = FullDisk::after_a_read().await;

        let edited = disk
            .session
            .replace(&disk.path, "old", &"x".repeat(TOO_MUCH))
            .await;

        assert!(edited.is_error, "{}", text(&edited));
        assert_eq!(content(&disk.path), OLD);
    }

    #[tokio::test]
    async fn that_creates_a_file_leaves_no_file() {
        let disk = FullDisk::after_a_read().await;
        let path = at(&disk.dir, "new.txt");

        let written = disk.session.write(&path, &"x".repeat(TOO_MUCH)).await;

        assert!(written.is_error, "{}", text(&written));
        assert!(!Path::new(&path).exists());
    }
}
