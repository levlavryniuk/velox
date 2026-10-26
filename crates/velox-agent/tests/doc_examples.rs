#![cfg(test)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Value, json};
use velox_engine::{Launch, SubprocessPlugin};
use velox_plugin::{Cancel, EventSink, HookCx, Plugin, ProviderCx, ToolCx};
use velox_protocol::{
    InitializeParams, Message, PROTOCOL_VERSION, ProviderEvent, Request, StopReason, ThinkingLevel,
    ToolCall, ToolCallAction,
};

fn example(name: &str) -> PathBuf {
    static BINARIES: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    let binaries = BINARIES.get_or_init(|| {
        let output = std::process::Command::new("cargo")
            .args([
                "build",
                "--message-format=json",
                "-p",
                "velox-example-tool",
                "-p",
                "velox-example-hook",
                "-p",
                "velox-example-provider",
            ])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter_map(|artifact| {
                let path = artifact.get("executable")?.as_str()?;
                let name = artifact.get("target")?.get("name")?.as_str()?;
                Some((name.to_owned(), PathBuf::from(path)))
            })
            .collect()
    });
    binaries
        .get(name)
        .unwrap_or_else(|| panic!("cargo did not build {name}"))
        .clone()
}

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), work)
        .await
        .expect("example plugin timed out")
}

async fn initialize(id: &str, launch: Launch) -> SubprocessPlugin {
    let plugin = SubprocessPlugin::spawn(id, &launch).unwrap();
    let manifest = within(plugin.initialize(InitializeParams {
        protocol: PROTOCOL_VERSION.to_owned(),
        config: json!({}),
    }))
    .await
    .unwrap();
    assert_eq!(manifest.id, id);
    plugin
}

async fn greet(plugin: &SubprocessPlugin, tool: &str) {
    let result = within(plugin.call_tool(
        tool,
        json!({"name": "Levi"}),
        &ToolCx::new(Cancel::new(), |_| {}),
    ))
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(result.text(), "Hello, Levi!");
}

#[tokio::test]
async fn the_rust_tool_example_runs_over_the_documented_protocol() {
    let plugin = initialize("example-tool", Launch::new(example("velox-example-tool"))).await;
    greet(&plugin, "hello").await;
}

#[tokio::test]
async fn the_rust_hook_blocks_shell_calls_and_preserves_other_arguments() {
    let plugin = initialize("example-hook", Launch::new(example("velox-example-hook"))).await;
    let cx = HookCx::new(Cancel::new());
    let shell = within(plugin.tool_call(
        ToolCall {
            id: "1".to_owned(),
            name: "bash".to_owned(),
            args: json!({"command": "echo hi"}),
        },
        &cx,
    ))
    .await
    .unwrap();
    assert!(matches!(shell, ToolCallAction::Block { reason } if reason.contains("blocks bash")));
    let args = json!({"path": "README.md"});
    let file = within(plugin.tool_call(
        ToolCall {
            id: "2".to_owned(),
            name: "read".to_owned(),
            args: args.clone(),
        },
        &cx,
    ))
    .await
    .unwrap();
    assert_eq!(file, ToolCallAction::Continue { args });
}

#[tokio::test]
async fn the_rust_provider_lists_its_model_and_finishes_a_stream() {
    let plugin = initialize(
        "example-provider",
        Launch::new(example("velox-example-provider")),
    )
    .await;
    let cx = ProviderCx::default();
    let models = within(plugin.models("greeting", &cx)).await.unwrap();
    assert_eq!(
        models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["hello"]
    );
    let (sink, mut stream) = EventSink::channel();
    within(plugin.stream(
        "greeting",
        Request {
            model: "hello".to_owned(),
            system: String::new(),
            messages: vec![Message::user("hi")],
            tools: vec![],
            thinking: ThinkingLevel::Off,
            max_output: None,
        },
        &cx,
        sink,
    ))
    .await
    .unwrap();
    assert_eq!(
        stream.try_recv(),
        Some(ProviderEvent::TextDelta {
            text: "Hello from a provider plugin!".to_owned()
        })
    );
    assert_eq!(
        stream.try_recv(),
        Some(ProviderEvent::Done {
            stop_reason: StopReason::Stop
        })
    );
    assert_eq!(stream.try_recv(), None);
}

#[tokio::test]
async fn the_python_example_passes_the_handshake_and_runs_its_tool() {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user/examples/python/plugin.py");
    let plugin = initialize(
        "example-python",
        Launch::new("python3").with_args([script.display().to_string()]),
    )
    .await;
    greet(&plugin, "python_hello").await;
    let sections = within(plugin.system_prompt()).await.unwrap();
    assert_eq!(sections.len(), 1);
    assert_eq!(sections.first().unwrap().id, "example-python");
}
