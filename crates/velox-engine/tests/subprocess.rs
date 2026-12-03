//! The protocol suite: plugins run as real subprocesses, spoken to through the wire `Plugin`
//! trait, and a Core that loads a third-party plugin from the data directory.
//!
//! Real time, generous timeouts: a paused clock would treat waiting on a pipe as idle.

#![cfg(test)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use velox_engine::{
    Config, Core, Event, Launch, Registry, RunOutcome, Session, StartError, SubprocessPlugin,
};
use velox_plugin::{Cancel, CommandCx, EventSink, Plugin, ProviderCx, ToolCx};
use velox_protocol::{
    AuthMethod, Completion, Credential, DisplayRequest, Hook, InitializeParams, Manifest, Message,
    PROTOCOL_VERSION, PluginError, ProviderDeclaration, ProviderError, ProviderErrorKind,
    ProviderEvent, Request, StopReason, ThinkingLevel, ToolOutput, ToolResult,
};
use velox_test_fakes::{
    RENEWED_API_KEY, collect, environment, example_binary, no_credentials, plain,
};

const PATIENCE: Duration = Duration::from_secs(20);

async fn within<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(PATIENCE, what)
        .await
        .expect("timed out waiting for the plugin")
}

fn spawn(example: &str) -> SubprocessPlugin {
    SubprocessPlugin::spawn("under-test", &Launch::new(example_binary(example))).unwrap()
}

async fn initialize(plugin: &SubprocessPlugin, config: Value) -> Result<Manifest, PluginError> {
    within(plugin.initialize(InitializeParams {
        protocol: PROTOCOL_VERSION.to_owned(),
        config,
    }))
    .await
}

/// A fake plugin that has completed its handshake, playing `turns`.
async fn fake(turns: Value) -> SubprocessPlugin {
    let plugin = spawn("fake-plugin");
    initialize(&plugin, json!({ "turns": turns }))
        .await
        .unwrap();
    plugin
}

async fn call(plugin: &SubprocessPlugin, tool: &str) -> ToolResult {
    within(plugin.call_tool(tool, json!({}), &ToolCx::new(Cancel::new(), |_| {}))).await
}

fn request() -> Request {
    Request {
        model: "fake-1".to_owned(),
        system: String::new(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        thinking: ThinkingLevel::Off,
        max_output: None,
    }
}

async fn stream(
    plugin: &SubprocessPlugin,
    cancel: Cancel,
) -> (Vec<ProviderEvent>, Result<(), ProviderError>) {
    let (sink, mut events) = EventSink::channel();
    let cx = ProviderCx::new(cancel);
    let result = within(plugin.stream("fake", request(), &cx, sink)).await;
    let mut received = Vec::new();
    while let Some(event) = events.try_recv() {
        received.push(event);
    }
    (received, result)
}

fn text(text: &str) -> Value {
    json!({ "type": "text_delta", "text": text })
}

fn done() -> Value {
    json!({ "type": "done", "stop_reason": "stop" })
}

#[tokio::test]
async fn the_handshake_reports_what_the_plugin_contributes() {
    let plugin = spawn("fake-plugin");

    let manifest = initialize(&plugin, json!({})).await.unwrap();

    assert_eq!(manifest.id, "fake");
    assert_eq!(manifest.providers, [ProviderDeclaration::keyless("fake")]);
    let tools: Vec<_> = manifest
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    assert_eq!(
        tools,
        ["echo", "call_id", "chatty", "wait", "crash", "panic"]
    );
    let commands: Vec<_> = manifest
        .commands
        .iter()
        .map(|command| (command.name.as_str(), command.completes))
        .collect();
    assert_eq!(commands, [("echo", true), ("fail", false), ("hang", false)]);
    assert_eq!(manifest.hooks, [Hook::SystemPrompt]);
    let schema = manifest.config_schema.unwrap();
    assert!(schema["properties"]["turns"].is_object(), "{schema}");
    let models = within(plugin.models("fake", &ProviderCx::default()))
        .await
        .unwrap();
    assert_eq!(
        models.first().map(|model| model.id.as_str()),
        Some("fake-1")
    );
    let sections = within(plugin.system_prompt()).await.unwrap();
    assert_eq!(sections.len(), 1);
}

/// A fake plugin whose provider needs an API key, with its handshake done.
async fn keyed_fake(turns: Value) -> SubprocessPlugin {
    let plugin = spawn("fake-plugin");
    let config = json!({ "turns": turns, "needs_key": true });
    initialize(&plugin, config).await.unwrap();
    plugin
}

#[tokio::test]
async fn the_handshake_declares_how_a_provider_logs_in() {
    let plugin = spawn("fake-plugin");

    let manifest = initialize(&plugin, json!({ "needs_key": true }))
        .await
        .unwrap();

    let [provider] = manifest.providers.as_slice() else {
        panic!("one provider expected, got {:?}", manifest.providers);
    };
    assert_eq!(
        provider.auth,
        [AuthMethod::ApiKey {
            env_vars: Vec::new()
        }]
    );
    assert!(provider.needs_credential());
}

#[tokio::test]
async fn the_credential_travels_with_stream_and_models_and_a_renewal_comes_back() {
    let plugin = keyed_fake(json!([{ "echo_key": null }])).await;
    let cx = ProviderCx::new(Cancel::new()).with_credential(Some(Credential::api_key("sk-1")));

    let models = within(plugin.models("fake", &cx)).await.unwrap();
    let (sink, mut events) = EventSink::channel();
    within(plugin.stream("fake", request(), &cx, sink))
        .await
        .unwrap();
    let renewed = within(plugin.refresh("fake", Credential::api_key("sk-1")))
        .await
        .unwrap();

    assert_eq!(
        models.first().map(|model| model.name.as_str()),
        Some("sk-1")
    );
    assert_eq!(
        events.try_recv(),
        Some(ProviderEvent::TextDelta {
            text: "sk-1".to_owned()
        })
    );
    assert_eq!(renewed, Credential::api_key(RENEWED_API_KEY));
}

#[tokio::test]
async fn a_config_the_plugin_rejects_fails_the_handshake_with_its_message() {
    let plugin = spawn("fake-plugin");

    let error = initialize(&plugin, json!({ "bogus": 1 }))
        .await
        .unwrap_err();

    assert!(error.message.contains("invalid config"), "{error}");
}

#[tokio::test]
async fn a_plugin_on_another_major_protocol_version_is_refused_with_a_clear_error() {
    let plugin = spawn("rogue-plugin");

    let error = initialize(&plugin, json!({ "mode": "old_protocol" }))
        .await
        .unwrap_err();

    assert!(error.message.contains("protocol 5.0"), "{error}");
    assert!(
        error.message.contains("major versions must match"),
        "{error}"
    );
}

#[tokio::test]
async fn a_plugin_is_refused_by_the_core_that_speaks_another_major_version() {
    let plugin = spawn("fake-plugin");

    let error = within(plugin.initialize(InitializeParams {
        protocol: "5.0".to_owned(),
        config: json!({}),
    }))
    .await
    .unwrap_err();

    assert!(
        error.message.contains("major versions must match"),
        "{error}"
    );
}

#[tokio::test]
async fn a_tool_that_asks_a_kind_of_dialog_the_core_does_not_know_fails_to_load() {
    let plugin = spawn("rogue-plugin");

    let error = initialize(&plugin, json!({ "mode": "unknown_kind" }))
        .await
        .unwrap_err();

    assert!(
        error.message.contains("unknown variant `hologram`"),
        "{error}"
    );
}

#[tokio::test]
async fn a_plugin_that_asks_the_core_for_a_method_it_lacks_is_told_so_and_carries_on() {
    let plugin = spawn("rogue-plugin");

    let manifest = initialize(&plugin, json!({ "mode": "asks_core" })).await;

    assert_eq!(manifest.unwrap().id, "rogue");
}

#[tokio::test]
async fn a_plugin_that_prints_what_is_not_a_message_is_disabled() {
    let plugin = spawn("rogue-plugin");

    let error = initialize(&plugin, json!({ "mode": "garbage" }))
        .await
        .unwrap_err();

    assert!(
        error.message.contains("disabled for this session"),
        "{error}"
    );
    assert!(error.message.contains("not a message"), "{error}");
    let later = call(&plugin, "echo").await;
    assert!(later.is_error);
    assert!(later.text().contains("disabled for this session"));
}

/// The terminal's Ctrl+C goes to its whole foreground process group. A plugin in that group would
/// die of it before it could stop what it started, such as a command in a group of its own.
#[tokio::test]
async fn a_plugin_leads_a_process_group_of_its_own_so_ctrl_c_does_not_reach_it() {
    let dir = TempDir::new().unwrap();
    let report = dir.path().join("group");
    let script = format!(
        "echo $$ $(ps -o pgid= -p $$) > {0}.part && mv {0}.part {0}; cat > /dev/null",
        report.display()
    );
    let _plugin = SubprocessPlugin::spawn(
        "under-test",
        &Launch::new("sh").with_args(["-c".to_owned(), script]),
    )
    .unwrap();

    let reported = within(async {
        loop {
            if let Ok(reported) = std::fs::read_to_string(&report) {
                return reported;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;

    let [pid, group] = reported.split_whitespace().collect::<Vec<_>>()[..] else {
        panic!("not a pid and a group: {reported:?}");
    };
    assert_eq!(pid, group, "the plugin does not lead its own group");
}

#[tokio::test]
async fn a_crash_fails_the_call_it_interrupts_and_disables_the_plugin() {
    let plugin = spawn("rogue-plugin");
    initialize(&plugin, json!({ "mode": "crash_on_call" }))
        .await
        .unwrap();

    let interrupted = call(&plugin, "boom").await;

    assert!(interrupted.is_error);
    let message = interrupted.text();
    assert!(
        message.contains("plugin `under-test` is disabled for this session"),
        "{message}"
    );
    assert!(message.contains("exit status: 3"), "{message}");
    assert!(message.contains("rogue: giving up"), "{message}");
    let later = call(&plugin, "boom").await;
    assert!(
        later.is_error && later.text().contains("disabled"),
        "{}",
        later.text()
    );
}

#[tokio::test]
async fn a_tool_learns_the_id_of_its_call() {
    let plugin = fake(json!([])).await;
    let cx = ToolCx::new(Cancel::new(), |_| {}).with_call_id("call_7");

    let result = within(plugin.call_tool("call_id", json!({}), &cx)).await;

    assert_eq!(result.text(), "call_7");
}

#[tokio::test]
async fn a_panic_fails_its_call_and_leaves_the_plugin_serving() {
    let plugin = fake(json!([])).await;

    let panicked = call(&plugin, "panic").await;

    assert!(panicked.is_error);
    assert!(panicked.text().contains("panicked"), "{}", panicked.text());
    let after = within(plugin.call_tool(
        "echo",
        json!({ "text": "still here" }),
        &ToolCx::new(Cancel::new(), |_| {}),
    ))
    .await;
    assert_eq!(after.text(), "still here");
}

#[tokio::test]
async fn a_crash_fails_every_call_in_flight_and_every_kind_of_call_after_it() {
    let plugin = fake(json!([])).await;

    let (waiting, crashing) = tokio::join!(call(&plugin, "wait"), call(&plugin, "crash"));

    for result in [&waiting, &crashing] {
        assert!(result.is_error);
        assert!(
            result.text().contains("disabled for this session"),
            "{}",
            result.text()
        );
    }
    let models = plugin.models("fake", &ProviderCx::default()).await;
    assert!(models.unwrap_err().message.contains("disabled"));
    let (events, result) = stream(&plugin, Cancel::new()).await;
    assert_eq!(events, Vec::<ProviderEvent>::new());
    let error = result.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::Other);
    assert!(!error.retryable);
    assert!(
        plugin
            .system_prompt()
            .await
            .unwrap_err()
            .message
            .contains("disabled")
    );
}

#[tokio::test]
async fn streamed_events_arrive_in_order_before_the_result() {
    let plugin = fake(json!([{ "events": [text("Hel"), text("lo"), done()] }])).await;

    let (events, result) = stream(&plugin, Cancel::new()).await;

    result.unwrap();
    assert_eq!(
        events,
        [
            ProviderEvent::TextDelta {
                text: "Hel".to_owned()
            },
            ProviderEvent::TextDelta {
                text: "lo".to_owned()
            },
            ProviderEvent::Done {
                stop_reason: StopReason::Stop
            },
        ]
    );
}

#[tokio::test]
async fn a_provider_error_arrives_as_itself() {
    let error = ProviderError::new(ProviderErrorKind::RateLimit, "slow down")
        .with_retry_after(Duration::from_secs(2));
    let plugin = fake(json!([{ "error": error }])).await;

    let (_, result) = stream(&plugin, Cancel::new()).await;

    assert_eq!(result.unwrap_err(), error);
}

#[tokio::test]
async fn tool_progress_is_streamed_before_the_result() {
    let plugin = fake(json!([])).await;
    let progress = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&progress);
    let cx = ToolCx::new(Cancel::new(), move |output: ToolOutput| {
        sink.lock().unwrap().push(output);
    });

    let result = within(plugin.call_tool("chatty", json!({}), &cx)).await;

    assert_eq!(result.text(), "done");
    let steps: Vec<_> = progress
        .lock()
        .unwrap()
        .iter()
        .map(|output| output.content.clone())
        .collect();
    assert_eq!(
        steps,
        [
            ToolOutput::text("step 1").content,
            ToolOutput::text("step 2").content
        ]
    );
}

#[tokio::test]
async fn display_requests_are_answered_in_order_in_one_batch() {
    let plugin = fake(json!([])).await;
    let finished = ToolResult::success(ToolOutput::text("done"));
    let requests = vec![
        DisplayRequest::Call {
            tool: "chatty".to_owned(),
            args: json!({}),
        },
        DisplayRequest::Call {
            tool: "echo".to_owned(),
            args: json!({ "text": "hi" }),
        },
        DisplayRequest::Result {
            tool: "chatty".to_owned(),
            args: json!({}),
            result: finished,
            partial: false,
        },
        DisplayRequest::Call {
            tool: "no-such-tool".to_owned(),
            args: json!({}),
        },
    ];

    let answers = within(plugin.display(requests)).await;

    let shown: Vec<_> = answers
        .iter()
        .map(|answer| answer.as_deref().map(plain))
        .collect();
    assert_eq!(
        shown,
        [
            Some(vec!["chatty (rendered by the tool)".to_owned()]),
            None,
            Some(vec!["final: done".to_owned()]),
            None
        ]
    );
}

#[tokio::test]
async fn a_plugin_that_has_died_renders_nothing_and_that_is_not_an_error() {
    let plugin = fake(json!([])).await;
    within(plugin.call_tool("crash", json!({}), &ToolCx::new(Cancel::new(), |_| {}))).await;
    let request = DisplayRequest::Call {
        tool: "chatty".to_owned(),
        args: json!({}),
    };

    let answers = within(plugin.display(vec![request])).await;

    assert_eq!(answers, [None]);
}

#[tokio::test]
async fn cancelling_a_tool_call_stops_it_in_the_plugin() {
    let plugin = fake(json!([])).await;
    let cancel = Cancel::new();
    let cx = ToolCx::new(cancel.clone(), |_| {});

    let running = plugin.call_tool("wait", json!({}), &cx);
    cancel.cancel();
    let result = within(running).await;

    assert!(result.is_error);
    assert_eq!(result.text(), "cancelled");
}

#[tokio::test]
async fn a_command_runs_and_its_failure_arrives_as_the_message() {
    let plugin = fake(json!([])).await;
    let cx = CommandCx::default();

    let ran = within(plugin.run_command("echo", "hi", &cx)).await;
    let failed = within(plugin.run_command("fail", "", &cx)).await;
    let unknown = within(plugin.run_command("nope", "", &cx)).await;

    assert_eq!(ran, Ok(()));
    assert_eq!(failed, Err(PluginError::new("it broke")));
    assert_eq!(
        unknown,
        Err(PluginError::new("plugin `fake` has no command `nope`"))
    );
}

#[tokio::test]
async fn arguments_are_completed_over_the_pipe() {
    let plugin = fake(json!([])).await;

    let completions = within(plugin.complete("echo", "ab", &CommandCx::default())).await;

    assert_eq!(
        completions,
        [
            Completion::new("ab-a").described("the first"),
            Completion::new("ab-b")
        ]
    );
}

#[tokio::test]
async fn cancelling_a_command_stops_it_in_the_plugin() {
    let plugin = fake(json!([])).await;
    let cancel = Cancel::new();
    let cx = CommandCx::new(cancel.clone());

    let running = plugin.run_command("hang", "", &cx);
    cancel.cancel();
    let result = within(running).await;

    assert_eq!(result, Err(PluginError::new("cancelled")));
}

#[tokio::test]
async fn a_plugin_that_has_died_completes_nothing_and_fails_its_commands() {
    let plugin = fake(json!([])).await;
    call(&plugin, "crash").await;

    let completions = within(plugin.complete("echo", "a", &CommandCx::default())).await;
    let ran = within(plugin.run_command("echo", "", &CommandCx::default())).await;

    assert_eq!(completions, []);
    assert!(ran.unwrap_err().message.contains("disabled"));
}

#[tokio::test]
async fn cancelling_a_stream_ends_it_as_cancelled() {
    let plugin = fake(json!([{ "hang": null }])).await;
    let cancel = Cancel::new();
    cancel.cancel();

    let (_, result) = stream(&plugin, cancel).await;

    assert_eq!(result.unwrap_err().kind, ProviderErrorKind::Cancelled);
}

/// `<data dir>/plugins/<id>/bin/<executable>`, with the example binary copied in.
fn install(dir: &Path, id: &str, executable: &str, example: &str) {
    let bin = dir.join("plugins").join(id).join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(example_binary(example), bin.join(executable)).unwrap();
}

fn config(dir: &Path, entry: &str) -> Config {
    let path = dir.join("config.toml");
    std::fs::write(&path, format!("model = \"fake/fake-1\"\n{entry}")).unwrap();
    Config::load(&path).unwrap()
}

const THIRD_PARTY: &str = r#"
[[plugin]]
id = "fake"
source = { crate = "velox-fake-plugin" }
[plugin.config]
turns = [{ events = [{ type = "text_delta", text = "Hello" }, { type = "done", stop_reason = "stop" }] }]
"#;

#[tokio::test]
async fn the_core_runs_a_third_party_plugin_installed_in_the_data_directory() {
    let dir = TempDir::new().unwrap();
    install(dir.path(), "fake", "velox-fake-plugin", "fake-plugin");
    let registry = Registry::new().installed_in(dir.path().join("plugins"));
    let core = Core::start(
        config(dir.path(), THIRD_PARTY),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .unwrap();

    let events = collect(core.submit("hi").unwrap()).await;

    let answer = events.iter().find_map(|event| {
        if let Event::MessageEnd(Message::Assistant(message)) = event {
            Some(message.text())
        } else {
            None
        }
    });
    assert_eq!(answer.as_deref(), Some("Hello"));
    assert!(matches!(
        events.last(),
        Some(Event::RunEnd(RunOutcome::Completed))
    ));
}

#[tokio::test]
async fn a_third_party_plugin_that_is_not_installed_names_where_it_looked() {
    let dir = TempDir::new().unwrap();
    let registry = Registry::new().installed_in(dir.path().join("plugins"));

    let error = Core::start(
        config(dir.path(), THIRD_PARTY),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .err()
    .unwrap();

    assert!(matches!(error, StartError::PluginSpawn { .. }), "{error}");
    let message = error.to_string();
    assert!(
        message.contains("plugins/fake/bin/velox-fake-plugin"),
        "{message}"
    );
}

#[tokio::test]
async fn a_plugin_that_reports_another_id_than_its_entry_is_refused() {
    let dir = TempDir::new().unwrap();
    install(dir.path(), "fake", "velox-fake-plugin", "rogue-plugin");
    let registry = Registry::new().installed_in(dir.path().join("plugins"));
    let entry = "[[plugin]]\nid = \"fake\"\nsource = { bin = \"velox-fake-plugin\" }\n";

    let error = Core::start(
        config(dir.path(), entry),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .err()
    .unwrap();

    assert!(
        matches!(&error, StartError::PluginIdMismatch { entry, reported } if entry == "fake" && reported == "rogue"),
        "{error}"
    );
}

#[tokio::test]
async fn a_third_party_entry_without_a_data_directory_is_a_usage_error() {
    let dir = TempDir::new().unwrap();

    let error = Core::start(
        config(dir.path(), THIRD_PARTY),
        Registry::new(),
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .err()
    .unwrap();

    assert!(matches!(error, StartError::NoPluginsDir { .. }), "{error}");
}

/// The hooks and plugin events across the pipe, and over the in-process adapter for comparison.
mod hooks {

    use std::sync::Arc;

    use velox_engine::Event;
    use velox_protocol::EventKind;
    use velox_test_fakes::{
        CHECKED, CONTEXT_NOTE, FORBIDDEN, HANG, HOOKS_ID, SWALLOW, Transport, describe_all,
        hooks_plugin, start_core,
    };

    use super::*;

    const ENTRY: &str = "[[plugin]]\nid = \"hooks\"\nhook_timeout = \"300ms\"\n";

    async fn initialize_with(plugin: &Arc<dyn Plugin>) -> Manifest {
        within(plugin.initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({}),
        }))
        .await
        .unwrap()
    }

    /// A Core with the fake provider and the hooks plugin as the transport delivers it.
    async fn start(transport: Transport) -> (Core, velox_test_fakes::FakeProviderHandle) {
        let plugin = transport.load(hooks_plugin(), example_binary("hooks-plugin"));
        start_core("", ENTRY, vec![(HOOKS_ID, plugin)]).await
    }

    /// The model calls `echo` with `text` and then answers; returns the second request's tool
    /// result.
    async fn echoes(provider: &mut velox_test_fakes::FakeProviderHandle, text: &str) -> ToolResult {
        let first = provider.next_request().await.unwrap();
        first.tool_call("c1", "echo", json!({ "text": text }));
        first.finish_tool_use();
        let second = provider.next_request().await.unwrap();
        let result = second
            .request()
            .messages
            .iter()
            .find_map(|message| match message {
                Message::ToolResult { result, .. } => Some(result.clone()),
                Message::User { .. } | Message::AgentNotice { .. } | Message::Assistant(_) => None,
            })
            .unwrap();
        second.finish();
        result
    }

    velox_test_fakes::over_both_transports! {
        async fn the_handshake_lists_the_hooks_and_the_events_subscribed_to(transport) {
            let plugin = transport.load(hooks_plugin(), example_binary("hooks-plugin"));

            let manifest = initialize_with(&plugin).await;

            assert_eq!(
                manifest.hooks,
                [Hook::Input, Hook::Context, Hook::ToolCall, Hook::ToolResult]
            );
            assert_eq!(manifest.events, EventKind::ALL);
        }

        async fn every_hook_runs_and_changes_what_it_hooks(transport) {
            let (core, mut provider) = start(transport).await;

            let events = core.submit("hi").unwrap();
            let result = echoes(&mut provider, "hi").await;
            collect(events).await;

            let sent = &provider.recorded().await[0].messages;
            assert_eq!(sent, &[Message::user("hi!"), Message::user(CONTEXT_NOTE)]);
            assert_eq!(result.text(), format!("HI\n{CHECKED}"));
        }

        async fn a_tool_call_can_be_blocked(transport) {
            let (core, mut provider) = start(transport).await;

            let events = core.submit("hi").unwrap();
            let result = echoes(&mut provider, FORBIDDEN).await;
            collect(events).await;

            assert!(result.is_error);
            assert_eq!(result.text(), "that word is forbidden");
        }

        async fn consumed_input_starts_no_run(transport) {
            let (core, provider) = start(transport).await;

            let events = collect(core.submit(SWALLOW).unwrap()).await;

            assert_eq!(describe_all(&events), ["run_end completed"]);
            assert_eq!(provider.recorded().await, []);
        }

        async fn plugin_events_arrive_in_order(transport) {
            let (core, mut provider) = start(transport).await;

            let events = core.submit("hi").unwrap();
            let first = provider.next_request().await.unwrap();
            first.tool_call("c1", "seen_events", json!({ "at_least": 6 }));
            first.finish_tool_use();
            let second = provider.next_request().await.unwrap();
            let seen = second
                .request()
                .messages
                .iter()
                .find_map(|message| match message {
                    Message::ToolResult { result, .. } => Some(result.text()),
                    Message::User { .. } | Message::AgentNotice { .. } | Message::Assistant(_) => None,
                })
                .unwrap();
            second.finish();
            collect(events).await;

            assert_eq!(
                seen,
                format!(
                    "session_start,run_start,message_end,turn_start,message_end,tool_start\n{CHECKED}"
                )
            );
        }
    }

    #[tokio::test]
    async fn an_input_hook_that_hangs_is_skipped_at_its_timeout_and_the_plugin_stays_usable() {
        let (core, mut provider) = start(Transport::Subprocess).await;

        let events = core.submit(HANG).unwrap();
        provider.next_request().await.unwrap().finish();
        let events = collect(events).await;

        assert_eq!(
            describe_all(&events)[0],
            "warning plugin `hooks`: input hook failed, it is skipped for this input: no answer within 300ms"
        );
        assert_eq!(core.history().await[0], Message::user(HANG));
        // The Core told the plugin to stop, and the plugin is still there for the next input.
        let events = core.submit("again").unwrap();
        provider.next_request().await.unwrap().finish();
        collect(events).await;
        assert_eq!(core.history().await[2], Message::user("again!"));
    }

    #[tokio::test]
    async fn a_tool_call_hook_that_hangs_blocks_the_call_at_its_timeout() {
        let (core, mut provider) = start(Transport::Subprocess).await;

        let events = core.submit("hi").unwrap();
        let result = echoes(&mut provider, HANG).await;
        let events = collect(events).await;

        assert!(result.is_error);
        assert_eq!(
            result.text(),
            "blocked: the `hooks` plugin guards tool calls and could not answer (no answer within 300ms)"
        );
        assert!(
            events.iter().any(|event| matches!(event, Event::Warning { text } if text.contains("tool_call hook failed, the call is blocked"))),
            "{events:?}"
        );
    }
}
