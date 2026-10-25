//! The `files` tools through the wire `Plugin` trait, against a tempdir, in-process and as a
//! subprocess.

#![cfg(test)]

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use tempfile::TempDir;
use velox_plugin_files::{ID, plugin};
use velox_sdk::{
    Cancel, ContentBlock, DisplayRequest, ExecutionMode, Hook, InitializeParams, Manifest,
    PROTOCOL_VERSION, Plugin, Role, ToolCx, ToolOutput, ToolResult,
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

        assert_eq!(manifest.hooks, [Hook::SystemPrompt]);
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

        call(transport, "write", json!({ "path": path, "content": "new" })).await;

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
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
    }

    async fn edit_replaces_text_and_reports_the_count(transport) {
        let dir = TempDir::new().unwrap();
        let path = at(&dir, "code.rs");
        std::fs::write(&path, "fn a() {}\nfn b() {}\n").unwrap();

        let edited = call(transport,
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

        let edited = call(transport,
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

    async fn malformed_arguments_are_an_error_result_not_a_crash(transport) {
        let result = call(transport, "read", json!({ "path": 7 })).await;

        assert!(result.is_error);
        assert!(text(&result).starts_with("invalid arguments"));
    }
}
