//! The `bash` tool through the wire `Plugin` trait, in-process and as a subprocess.

#![cfg(test)]

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use velox_plugin_shell::{ID, plugin};
use velox_sdk::{
    Cancel, DisplayRequest, ExecutionMode, Hook, InitializeParams, Manifest, PROTOCOL_VERSION,
    Plugin, Role, StyledLine, ToolCx, ToolOutput, ToolResult,
};
use velox_test_fakes::{Transport, plain};

async fn load(transport: Transport) -> (Arc<dyn Plugin>, Manifest) {
    let plugin = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-shell"));
    let manifest = plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({}),
        })
        .await
        .unwrap();
    (plugin, manifest)
}

async fn bash_with(transport: Transport, cancel: Cancel, command: String) -> ToolResult {
    let (plugin, _) = load(transport).await;
    let cx = ToolCx::new(cancel, |_| {});
    plugin
        .call_tool("bash", json!({ "command": command }), &cx)
        .await
}

/// What the plugin renders for `request`.
async fn rendered(transport: Transport, request: DisplayRequest) -> Vec<StyledLine> {
    let (plugin, _) = load(transport).await;
    plugin.display(vec![request]).await.remove(0).unwrap()
}

fn result_of(args: serde_json::Value, result: ToolResult) -> DisplayRequest {
    DisplayRequest::Result {
        tool: "bash".to_owned(),
        args,
        result,
        partial: false,
    }
}

async fn bash(transport: Transport, command: &str) -> ToolResult {
    bash_with(transport, Cancel::new(), command.to_owned()).await
}

velox_test_fakes::over_both_transports! {
    async fn a_call_shows_the_command_behind_a_prompt(transport) {
        let one = rendered(
            transport,
            DisplayRequest::Call {
                tool: "bash".to_owned(),
                args: json!({ "command": "ls -la" }),
            },
        )
        .await;
        let several = rendered(
            transport,
            DisplayRequest::Call {
                tool: "bash".to_owned(),
                args: json!({ "command": "cd src\nmake" }),
            },
        )
        .await;

        assert_eq!(plain(&one), ["$ ls -la"]);
        assert_eq!(plain(&several), ["$ cd src", "make"]);
        assert_eq!(one[0].spans[0].role, Role::Accent);
    }

    async fn a_result_shows_the_output_and_marks_why_a_command_failed(transport) {
        let args = json!({ "command": "make" });
        let ok = rendered(
            transport,
            result_of(args.clone(), ToolResult::success(ToolOutput::text("a\nb"))),
        )
        .await;
        let failed = rendered(
            transport,
            result_of(args, ToolResult::error("a\n\nCommand exited with code 2")),
        )
        .await;

        assert_eq!(plain(&ok), ["a", "b"]);
        let roles: Vec<_> = failed.iter().map(|line| line.spans[0].role).collect();
        assert_eq!(roles, [Role::Muted, Role::Muted, Role::Error]);
        assert_eq!(plain(&failed)[2], "Command exited with code 2");
    }

    async fn what_the_command_has_printed_is_reported_while_it_runs(transport) {
        let (plugin, _) = load(transport).await;
        let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&reports);
        let cx = ToolCx::new(Cancel::new(), move |output: ToolOutput| {
            sink.lock().unwrap().push(output);
        });

        let result = plugin
            .call_tool("bash", json!({ "command": "echo first; sleep 0.4; echo second" }), &cx)
            .await;

        assert_eq!(result.text(), "first\nsecond");
        let reports = reports.lock().unwrap();
        let first = reports.first().expect("a report before the command ended");
        assert_eq!(first, &ToolOutput::text("first"));
        // The last of the output may only come after the command's exit, which is read without a
        // report: the result carries it. Every report is the output so far.
        assert!(reports.iter().all(|report| {
            report == &ToolOutput::text("first") || report == &ToolOutput::text("first\nsecond")
        }));
    }

    async fn the_manifest_declares_bash_and_a_prompt_section(transport) {
        let (plugin, manifest) = load(transport).await;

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

    async fn output_is_stdout_and_stderr_in_the_order_written(transport) {
        let result = bash(transport, "echo out; echo err >&2; echo again").await;

        assert!(!result.is_error);
        assert_eq!(result.text(), "out\nerr\nagain");
        assert_eq!(result.details["exit_code"], 0);
    }

    async fn a_command_without_output_says_so(transport) {
        let result = bash(transport, "true").await;

        assert!(!result.is_error);
        assert_eq!(result.text(), "(no output)");
    }

    async fn a_nonzero_exit_is_an_error_result_with_the_output_and_the_code(transport) {
        let result = bash(transport, "echo partial; exit 3").await;

        assert!(result.is_error);
        assert_eq!(result.text(), "partial\n\nCommand exited with code 3");
    }

    async fn a_command_killed_by_a_signal_says_which(transport) {
        let result = bash(transport, "kill -9 $$").await;

        assert!(result.is_error);
        assert_eq!(result.text(), "Command terminated by signal 9");
    }

    async fn the_command_runs_in_the_working_directory(transport) {
        let result = bash(transport, "pwd").await;

        let cwd = std::env::current_dir().unwrap();
        assert_eq!(result.text(), cwd.to_str().unwrap());
    }

    async fn stdin_is_closed(transport) {
        let result = bash(transport, "[ /dev/stdin -ef /dev/null ] && echo null").await;

        assert_eq!(result.text(), "null");
    }

    async fn long_output_keeps_the_tail_and_says_it_was_cut(transport) {
        let result = bash(transport, "seq 1 5000").await;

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

    async fn very_long_lines_are_cut_by_bytes_without_splitting_a_character(transport) {
        let result = bash(transport, "yes é | head -n 100000 | tr -d '\\n'; echo; echo end").await;

        let text = result.text();
        assert!(text.starts_with("[Showing the last 50 KB of the output]\n"));
        assert!(text.ends_with("end"));
        assert!(!text.contains('\u{fffd}'));
        assert!(text.len() <= 50 * 1024 + 100);
    }

    async fn a_background_process_does_not_keep_the_call_waiting(transport) {
        let started = std::time::Instant::now();
        let result = bash(transport, "sleep 30 >/dev/null 2>&1 & echo started").await;

        assert_eq!(result.text(), "started");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    async fn cancelling_kills_the_command_and_everything_it_started(transport) {
        let dir = TempDir::new().unwrap();
        let pid_file = dir.path().join("pid");
        let cancel = Cancel::new();
        let command = format!(
            "echo before; sleep 300 & echo $! > {}; wait",
            pid_file.display()
        );

        let call = tokio::spawn(bash_with(transport, cancel.clone(), command));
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
