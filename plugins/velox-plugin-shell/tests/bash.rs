//! The `bash` tool through the wire `Plugin` trait.

#![cfg(test)]

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use velox_plugin_shell::{ID, plugin};
use velox_sdk::{
    Cancel, ExecutionMode, Hook, InitializeParams, Manifest, PROTOCOL_VERSION, Plugin, ToolCx,
    ToolResult,
};

async fn load() -> (Arc<dyn Plugin>, Manifest) {
    let plugin = plugin();
    let manifest = plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({}),
        })
        .await
        .unwrap();
    (plugin, manifest)
}

async fn bash_with(cancel: Cancel, command: String) -> ToolResult {
    let (plugin, _) = load().await;
    let cx = ToolCx::new(cancel, |_| {});
    plugin
        .call_tool("bash", json!({ "command": command }), &cx)
        .await
}

async fn bash(command: &str) -> ToolResult {
    bash_with(Cancel::new(), command.to_owned()).await
}

#[tokio::test]
async fn the_manifest_declares_bash_and_a_prompt_section() {
    let (plugin, manifest) = load().await;

    assert_eq!(manifest.id, ID);
    assert_eq!(manifest.hooks, [Hook::SystemPrompt]);
    let tools: Vec<_> = manifest
        .tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.mode))
        .collect();
    assert_eq!(tools, [("bash", ExecutionMode::Sequential)]);
    let sections = plugin.system_prompt().await.unwrap();
    assert_eq!(sections.len(), 1);
    assert!(sections[0].text.contains("`bash`"));
}

#[tokio::test]
async fn output_is_stdout_and_stderr_in_the_order_written() {
    let result = bash("echo out; echo err >&2; echo again").await;

    assert!(!result.is_error);
    assert_eq!(result.text(), "out\nerr\nagain");
    assert_eq!(result.details["exit_code"], 0);
}

#[tokio::test]
async fn a_command_without_output_says_so() {
    let result = bash("true").await;

    assert!(!result.is_error);
    assert_eq!(result.text(), "(no output)");
}

#[tokio::test]
async fn a_nonzero_exit_is_an_error_result_with_the_output_and_the_code() {
    let result = bash("echo partial; exit 3").await;

    assert!(result.is_error);
    assert_eq!(result.text(), "partial\n\nCommand exited with code 3");
}

#[tokio::test]
async fn a_command_killed_by_a_signal_says_which() {
    let result = bash("kill -9 $$").await;

    assert!(result.is_error);
    assert_eq!(result.text(), "Command terminated by signal 9");
}

#[tokio::test]
async fn the_command_runs_in_the_working_directory() {
    let result = bash("pwd").await;

    let cwd = std::env::current_dir().unwrap();
    assert_eq!(result.text(), cwd.to_str().unwrap());
}

#[tokio::test]
async fn stdin_is_closed() {
    let result = bash("[ /dev/stdin -ef /dev/null ] && echo null").await;

    assert_eq!(result.text(), "null");
}

#[tokio::test]
async fn long_output_keeps_the_tail_and_says_it_was_cut() {
    let result = bash("seq 1 5000").await;

    assert!(!result.is_error);
    let text = result.text();
    let (notice, body) = text.split_once('\n').unwrap();
    assert_eq!(notice, "[Showing the last 2000 lines of the output]");
    let lines: Vec<_> = body.lines().collect();
    assert_eq!(lines.len(), 2000);
    assert_eq!(lines.first(), Some(&"3001"));
    assert_eq!(lines.last(), Some(&"5000"));
    assert_eq!(result.details["truncated"], true);
}

#[tokio::test]
async fn very_long_lines_are_cut_by_bytes_without_splitting_a_character() {
    let result = bash("yes é | head -n 100000 | tr -d '\\n'; echo; echo end").await;

    let text = result.text();
    assert!(text.starts_with("[Showing the last 50 KB of the output]\n"));
    assert!(text.ends_with("end"));
    assert!(!text.contains('\u{fffd}'));
    assert!(text.len() <= 50 * 1024 + 100);
}

#[tokio::test]
async fn a_background_process_does_not_keep_the_call_waiting() {
    let started = std::time::Instant::now();
    let result = bash("sleep 30 >/dev/null 2>&1 & echo started").await;

    assert_eq!(result.text(), "started");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn cancelling_kills_the_command_and_everything_it_started() {
    let dir = TempDir::new().unwrap();
    let pid_file = dir.path().join("pid");
    let cancel = Cancel::new();
    let command = format!(
        "echo before; sleep 300 & echo $! > {}; wait",
        pid_file.display()
    );

    let call = tokio::spawn(bash_with(cancel.clone(), command));
    let pid = wait_for_pid(&pid_file).await;
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("a cancelled call returns promptly")
        .unwrap();

    assert!(result.is_error);
    assert_eq!(result.text(), "before\n\nCommand cancelled");
    assert!(
        process_is_gone(&pid).await,
        "process {pid} survived the cancel"
    );
}

async fn wait_for_pid(file: &Path) -> String {
    for _ in 0..200 {
        if let Ok(pid) = std::fs::read_to_string(file)
            && pid.ends_with('\n')
        {
            return pid.trim().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the command never wrote its child's pid");
}

async fn process_is_gone(pid: &str) -> bool {
    for _ in 0..200 {
        let alive = Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        if !alive {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}
