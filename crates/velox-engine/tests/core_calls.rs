//! What a plugin may ask of the Core, in process and over the pipe: reading the session, driving
//! it with queued calls, and storing entries in it.

#![cfg(test)]

use std::time::Duration;

use serde_json::{Value, json};
use velox_engine::{Cancel, Event, Events, RunOutcome};
use velox_protocol::Message;
use velox_test_fakes::{
    AMEND_ENTRY, CALLS_ID, Harness, INPUT_ENTRY, Transport, calls_plugin, collect, describe_all,
    example_binary, until,
};

async fn harness(transport: Transport) -> Harness {
    let plugin = transport.load(calls_plugin(), example_binary("calls-plugin"));
    Harness::with_plugins(vec![(CALLS_ID, plugin)]).await
}

/// What the `core_call` tool answered: whether it failed, and its text.
type Answer = (bool, String);

/// Runs `input` while the model makes `requests` through the `core_call` tool, one after the
/// other, then answers `ok`. Returns what the tool answered to each.
async fn calling(harness: &mut Harness, input: &str, requests: &[Value]) -> Vec<Answer> {
    let events = harness.submit(input).unwrap();
    let mut pending = harness.provider.next_request().await.unwrap();
    for (index, request) in requests.iter().enumerate() {
        pending.tool_call(
            &format!("c{index}"),
            "core_call",
            json!({ "request": request }),
        );
        pending.finish_tool_use();
        pending = harness.provider.next_request().await.unwrap();
    }
    let answers = velox_test_fakes::tool_results(&pending.request().messages);
    pending.text("ok");
    pending.finish();
    collect(events).await;
    answers
        .into_iter()
        .map(|(_, is_error, text)| (is_error, text))
        .collect()
}

/// Runs a prompt during which the plugin command `command` is run with `args`, and returns the
/// model of the request made before it and of the one made after the answer ended.
async fn models_around(harness: &mut Harness, command: &str, args: &str) -> (String, String) {
    let events = harness.submit("go").unwrap();
    let first = harness.provider.next_request().await.unwrap();
    let before = first.request().model.clone();
    harness
        .core()
        .run_command(command, args, &Cancel::new())
        .await
        .unwrap();
    // The message is taken when the answer ends, which it does not do before it is queued.
    tokio::time::sleep(Duration::from_millis(200)).await;
    first.finish();
    let second = harness.provider.next_request().await.unwrap();
    let after = second.request().model.clone();
    second.finish();
    collect(events).await;
    (before, after)
}

async fn call(harness: &mut Harness, request: Value) -> Answer {
    calling(harness, "go", &[request]).await.remove(0)
}

fn json_of(answer: &Answer) -> Value {
    assert!(!answer.0, "the call failed: {}", answer.1);
    serde_json::from_str(&answer.1).unwrap()
}

/// The entries of the calls plugin that are in the session's file, as `(kind, data)`, apart from
/// the one it writes when it is told of an amend, which has no fixed place among the others.
fn written_entries(harness: &Harness) -> Vec<(String, Value)> {
    harness
        .session_lines()
        .into_iter()
        .filter(|line| line["type"] == "plugin" && line["kind"] != AMEND_ENTRY)
        .map(|line| {
            (
                line["kind"].as_str().unwrap().to_owned(),
                line["data"].clone(),
            )
        })
        .collect()
}

fn input(text: &str, source: &str) -> (String, Value) {
    (
        INPUT_ENTRY.to_owned(),
        json!({ "text": text, "source": source }),
    )
}

/// Waits for `events` to carry the run of an input the Core started on its own, and collects it.
async fn started_run(harness: &Harness) -> Events {
    tokio::time::timeout(Duration::from_secs(10), harness.core().next_started_run())
        .await
        .expect("the Core started a run")
}

/// Answers the one request the run makes with `ok`, and returns its messages.
async fn answer_ok(harness: &mut Harness) -> Vec<Message> {
    let pending = harness.provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.text("ok");
    pending.finish();
    sent
}

velox_test_fakes::over_both_transports! {
    async fn session_generation_changes_when_amend_starts_the_session_again(transport) {
        let mut harness = harness(transport).await;
        let before = json_of(&call(&mut harness, json!({"call": "info"})).await);
        let amended = harness.core().amend(0, "amended").await.unwrap();
        answer_ok(&mut harness).await;
        collect(amended.events).await;
        let after = json_of(&call(&mut harness, json!({"call": "info"})).await);
        assert_eq!(before["session_generation"], 0);
        assert_eq!(after["session_generation"], 1);
    }

    async fn a_plugin_reads_the_session_the_model_and_where_it_runs(transport) {
        let mut harness = harness(transport).await;

        let answers = calling(
            &mut harness,
            "go",
            &[json!({ "call": "messages" }), json!({ "call": "model" }), json!({ "call": "info" })],
        )
        .await;

        let messages = json_of(&answers[0]);
        assert_eq!(messages[0], json!({ "role": "user", "content": [{ "type": "text", "text": "go" }] }));
        assert_eq!(messages[1]["role"], "assistant");
        let model = json_of(&answers[1]);
        assert_eq!((&model["provider"], &model["model"]["id"], &model["thinking"]), (&json!("fake"), &json!("fake-1"), &json!("off")));
        let info = json_of(&answers[2]);
        assert_eq!(info["cwd"], "/work/project");
        assert_eq!(info["velox_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(info["plugins"], json!(["fake", "tools", "calls"]));
        assert_eq!(info["session_generation"], 0);
        let data_dir = std::path::PathBuf::from(info["data_dir"].as_str().unwrap());
        assert!(data_dir.ends_with("plugin-data/calls"), "{data_dir:?}");
        assert!(data_dir.is_dir(), "the Core created it");
        let session_file = std::path::PathBuf::from(info["session_file"].as_str().unwrap());
        assert_eq!(session_file.extension().unwrap(), "jsonl");
        assert!(session_file.is_file(), "the first message was written to it");
        assert_eq!(info["config_path"], json!(harness.config_path()));
    }

    async fn entries_are_stored_in_the_session_and_read_back_by_their_plugin(transport) {
        let mut harness = harness(transport).await;

        let answers = calling(
            &mut harness,
            "go",
            &[
                json!({ "call": "append_entry", "kind": "note", "data": { "n": 1 } }),
                json!({ "call": "entries" }),
            ],
        )
        .await;

        assert_eq!(
            json_of(&answers[1]),
            json!([
                { "kind": INPUT_ENTRY, "data": { "text": "go", "source": "user" } },
                { "kind": "note", "data": { "n": 1 } },
            ])
        );
        assert_eq!(written_entries(&harness)[1], ("note".to_owned(), json!({ "n": 1 })));
    }

    async fn amending_discards_the_entries_written_after_the_edited_message(transport) {
        let mut harness = harness(transport).await;
        let note = |n: u32| json!({ "call": "append_entry", "kind": "note", "data": n });
        calling(&mut harness, "one", &[note(1)]).await;
        calling(&mut harness, "two", &[note(2)]).await;

        let amended = harness.core().amend(1, "two again").await.unwrap();
        answer_ok(&mut harness).await;
        collect(amended.events).await;

        let notes: Vec<Value> = written_entries(&harness)
            .into_iter()
            .filter_map(|(kind, data)| (kind == "note").then_some(data))
            .collect();
        assert_eq!(notes, [json!(1)], "what was written after `two` is gone");
        // The input hook wrote its entry before the message it let through, so it is kept.
        assert_eq!(written_entries(&harness).last(), Some(&input("two again", "user")));
    }

    async fn a_notice_for_the_agent_is_stored_as_coming_from_the_plugin_that_left_it(transport) {
        let mut harness = harness(transport).await;

        let answers = calling(
            &mut harness,
            "go",
            &[json!({ "call": "notify_agent", "text": "psst" })],
        )
        .await;

        assert_eq!(answers, [(false, "null".to_owned())]);
        assert!(harness.session_messages().contains(&Message::AgentNotice {
            plugin: CALLS_ID.to_owned(),
            text: "psst".to_owned(),
        }));
    }

    async fn a_message_for_the_next_run_starts_one_when_this_run_ends(transport) {
        let mut harness = harness(transport).await;

        let answers = calling(
            &mut harness,
            "go",
            &[json!({ "call": "send_message", "text": "and then", "delivery": "next_run" })],
        )
        .await;
        let chained = started_run(&harness).await;
        let sent = answer_ok(&mut harness).await;
        let events = collect(chained).await;

        assert_eq!(answers, [(false, "null".to_owned())]);
        assert_eq!(sent.last(), Some(&Message::user("and then")));
        assert_eq!(describe_all(&events)[..2], ["run_start", "user"]);
        assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Completed)));
        assert_eq!(written_entries(&harness).last(), Some(&input("and then", "plugin")));
    }

    async fn a_steer_sent_while_idle_starts_a_run_and_a_command_is_its_source(transport) {
        let mut harness = harness(transport).await;

        harness.core().run_command("say", "hello", &Cancel::new()).await.unwrap();
        let started = started_run(&harness).await;
        let sent = answer_ok(&mut harness).await;
        let events = collect(started).await;

        assert_eq!(sent, [Message::user("hello")]);
        assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Completed)));
        assert_eq!(written_entries(&harness).last(), Some(&input("hello", "command")));
    }

    async fn a_steer_sent_during_a_run_is_taken_by_that_run(transport) {
        let mut harness = harness(transport).await;
        let mut events = harness.submit("go").unwrap();
        let first = harness.provider.next_request().await.unwrap();
        first.text("thinking");
        until(&mut events, "text_delta thinking").await;

        harness.core().run_command("say", "psst", &Cancel::new()).await.unwrap();
        // The steer is taken when the message ends, which the run does not do before it is queued.
        tokio::time::sleep(Duration::from_millis(200)).await;
        first.finish();
        let second = harness.provider.next_request().await.unwrap();
        let sent = second.request().messages.clone();
        second.text("heard");
        second.finish();
        collect(events).await;

        assert_eq!(sent.last(), Some(&Message::user("psst")));
    }

    async fn a_steer_sent_to_a_run_that_was_aborted_starts_one_and_passes_the_hooks_once(transport) {
        let mut harness = harness(transport).await;
        let mut events = harness.submit("go").unwrap();
        let pending = harness.provider.next_request().await.unwrap();
        pending.text("par");
        until(&mut events, "text_delta par").await;

        harness.core().run_command("stop", "", &Cancel::new()).await.unwrap();
        harness.core().run_command("say", "after the stop", &Cancel::new()).await.unwrap();
        collect(events).await;
        let started = started_run(&harness).await;
        let sent = answer_ok(&mut harness).await;
        collect(started).await;

        assert_eq!(sent.last(), Some(&Message::user("after the stop")));
        let seen = written_entries(&harness)
            .into_iter()
            .filter(|entry| *entry == input("after the stop", "command"))
            .count();
        assert_eq!(seen, 1, "the input hook saw the message once");
    }

    async fn a_plugin_aborts_the_run_while_the_model_is_streaming(transport) {
        let mut harness = harness(transport).await;
        let mut events = harness.submit("go").unwrap();
        let pending = harness.provider.next_request().await.unwrap();
        pending.text("par");
        until(&mut events, "text_delta par").await;

        harness.core().run_command("stop", "", &Cancel::new()).await.unwrap();
        let events = collect(events).await;

        assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Aborted)));
    }

    async fn a_message_a_plugin_steers_with_carries_its_model_to_the_turn_that_takes_it(transport) {
        let mut harness = harness(transport).await;

        let (before, after) = models_around(&mut harness, "say_on", "fake/fake-2@high go on").await;

        assert_eq!((before.as_str(), after.as_str()), ("fake-1", "fake-2"));
        assert_eq!(harness.core().selection().level, velox_protocol::ThinkingLevel::High);
    }

    async fn a_message_a_plugin_sends_without_a_model_never_changes_it(transport) {
        let mut harness = harness(transport).await;

        let (before, after) = models_around(&mut harness, "say", "go on").await;

        assert_eq!((before.as_str(), after.as_str()), ("fake-1", "fake-1"));
    }

    async fn a_plugin_message_for_a_run_of_its_own_brings_its_model_to_that_run(transport) {
        let mut harness = harness(transport).await;
        let events = harness.submit("go").unwrap();
        let first = harness.provider.next_request().await.unwrap();
        harness.core().run_command("next_on", "fake/fake-2 chained", &Cancel::new()).await.unwrap();
        let in_first_run = first.request().model.clone();
        first.finish();
        collect(events).await;
        let chained = started_run(&harness).await;
        let second = harness.provider.next_request().await.unwrap();
        let in_chained_run = second.request().model.clone();
        second.finish();
        collect(chained).await;

        assert_eq!((in_first_run.as_str(), in_chained_run.as_str()), ("fake-1", "fake-2"));
    }

    async fn a_model_the_core_does_not_offer_fails_the_run_that_takes_the_message(transport) {
        let mut harness = harness(transport).await;
        let events = harness.submit("go").unwrap();
        let first = harness.provider.next_request().await.unwrap();
        harness.core().run_command("say_on", "fake/nope go on", &Cancel::new()).await.unwrap();
        // The message is taken when the answer ends, which it does not do before it is queued.
        tokio::time::sleep(Duration::from_millis(200)).await;
        first.finish();

        let events = collect(events).await;

        let Some(Event::RunEnd(RunOutcome::Failed(error))) = events.last() else {
            panic!("the run fails on the model: {:?}", describe_all(&events));
        };
        assert!(error.to_string().contains("fake/nope"), "{error}");
        assert_eq!(harness.core().model().unwrap().id, "fake-1");
    }

    async fn the_call_that_switched_the_model_at_once_is_gone(transport) {
        let mut harness = harness(transport).await;

        let (failed, _) = call(
            &mut harness,
            json!({ "call": "set_model", "provider": "fake", "model": "fake-2" }),
        )
        .await;

        assert!(failed);
        assert_eq!(harness.core().model().unwrap().id, "fake-1");
    }

    async fn a_plugin_lists_the_models_the_providers_offer(transport) {
        let mut harness = harness(transport).await;

        let models = json_of(&call(&mut harness, json!({ "call": "models" })).await);

        let names: Vec<String> = models
            .as_array()
            .unwrap()
            .iter()
            .map(|offered| format!("{}/{}", offered["provider"].as_str().unwrap(), offered["model"]["id"].as_str().unwrap()))
            .collect();
        assert_eq!(names, ["fake/fake-1", "fake/fake-2"]);
    }

    async fn a_plugin_replaces_its_own_config_and_nothing_else_in_the_file(transport) {
        let mut harness = harness(transport).await;
        // Written after the Core started: the change is made to the file as it is now.
        std::fs::write(
            harness.config_path(),
            r#"model = "fake/fake-1"   # the default

[[plugin]]
id = "fake"

[[plugin]]
id = "tools"
[plugin.config]
keep   = true   # the tools' own

# Configured by the plugin itself.
[[plugin]]
id = "calls"
[plugin.config.old]
model = "fake/fake-2"
"#,
        )
        .unwrap();
        let first = json!({ "scout": { "model": "fake/fake-2", "thinking": "high" }, "reviewer": { "model": "fake/fake-1" } });
        let second = json!({ "reviewer": { "model": "fake/fake-1" } });

        let answers = calling(
            &mut harness,
            "go",
            &[
                json!({ "call": "set_config", "config": first }),
                // Naming another plugin changes nothing: a plugin only ever writes its own entry.
                json!({ "call": "set_config", "id": "tools", "plugin": "tools", "config": second }),
            ],
        )
        .await;

        assert_eq!(answers, [(false, "null".to_owned()), (false, "null".to_owned())]);
        insta::assert_snapshot!(std::fs::read_to_string(harness.config_path()).unwrap(), @r#"
        model = "fake/fake-1"   # the default

        [[plugin]]
        id = "fake"

        [[plugin]]
        id = "tools"
        [plugin.config]
        keep   = true   # the tools' own

        # Configured by the plugin itself.
        [[plugin]]
        id = "calls"

        [plugin.config.reviewer]
        model = "fake/fake-1"
        "#);
    }

    async fn a_config_that_is_not_an_object_is_refused(transport) {
        let mut harness = harness(transport).await;
        let before = std::fs::read_to_string(harness.config_path()).unwrap();

        let (failed, _) = call(&mut harness, json!({ "call": "set_config", "config": 3 })).await;

        assert!(failed);
        assert_eq!(std::fs::read_to_string(harness.config_path()).unwrap(), before);
    }

    async fn an_event_handler_can_call_the_core_too(transport) {
        let mut harness = harness(transport).await;
        calling(&mut harness, "one", &[]).await;

        let amended = harness.core().amend(0, "one, edited").await.unwrap();
        answer_ok(&mut harness).await;
        collect(amended.events).await;

        let wrote = async {
            while !harness.session_lines().iter().any(|line| line["kind"] == AMEND_ENTRY) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wrote)
            .await
            .expect("the session_start handler wrote its entry");
    }
}
