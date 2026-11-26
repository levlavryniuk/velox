//! What a plugin shows the user and asks of them, in process and over the pipe: dialogs answered,
//! cancelled and timed out, notifications, statuses and widgets.

#![cfg(test)]

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;
use velox_engine::{Cancel, Core, UiEvent};
use velox_protocol::{Dialog, DialogKind, Message, NotifyLevel, StyledLine};
use velox_test_fakes::{
    Asked, FakeProviderHandle, GUARDED, Harness, Respond, ScriptedUi, Shown, Transport, UI_ID,
    collect, describe_all, example_binary, start_core, tool_results, ui_plugin,
};

async fn harness(transport: Transport) -> Harness {
    let plugin = transport.load(ui_plugin(), example_binary("ui-plugin"));
    Harness::with_plugins(vec![(UI_ID, plugin)]).await
}

/// Runs `input` while the model calls the tools described by `(name, args)`, one after the
/// other, with the user responding as `script` says. Returns what each tool answered, and the
/// user, to ask what they were shown.
async fn calling(
    harness: &mut Harness,
    script: impl IntoIterator<Item = Respond>,
    calls: &[(&str, Value)],
) -> (Vec<String>, ScriptedUi) {
    let mut ui = harness.script_ui(script);
    let events = harness.submit("go").unwrap();
    let provider = &mut harness.provider;
    let run = async {
        let mut pending = provider.next_request().await.unwrap();
        for (index, (name, args)) in calls.iter().enumerate() {
            pending.tool_call(&format!("c{index}"), name, args.clone());
            pending.finish_tool_use();
            pending = provider.next_request().await.unwrap();
        }
        let results = tool_results(&pending.request().messages);
        pending.text("ok");
        pending.finish();
        collect(events).await;
        results
    };
    let results = ui.serve(run).await;
    let texts = results.into_iter().map(|(_, _, text)| text).collect();
    (texts, ui)
}

fn select_args() -> Value {
    json!({ "title": "Pick a branch", "options": ["main", "dev", "next"] })
}

velox_test_fakes::over_both_transports! {
    async fn a_select_is_answered_with_the_index_the_user_chose(transport) {
        let mut harness = harness(transport).await;

        let (answers, ui) =
            calling(&mut harness, [Respond::Select(1)], &[("select", select_args())]).await;

        assert_eq!(answers, ["answered 1"]);
        assert_eq!(
            ui.asked(),
            [Asked {
                plugin: UI_ID.to_owned(),
                dialog: Dialog::Select {
                    title: "Pick a branch".to_owned(),
                    options: vec!["main".to_owned(), "dev".to_owned(), "next".to_owned()],
                },
                timeout: None,
            }]
        );
    }

    async fn a_confirm_and_an_input_are_answered_with_a_boolean_and_the_text(transport) {
        let mut harness = harness(transport).await;

        let (answers, ui) = calling(
            &mut harness,
            [Respond::Confirm(false), Respond::Input("feature/x".to_owned())],
            &[
                ("confirm", json!({ "title": "Push?" })),
                ("input", json!({ "title": "Branch name" })),
            ],
        )
        .await;

        assert_eq!(answers, ["answered false", "answered \"feature/x\""]);
        assert_eq!(ui.asked().len(), 2);
    }

    async fn a_dialog_the_user_dismisses_is_cancelled_and_the_run_goes_on(transport) {
        let mut harness = harness(transport).await;

        let (answers, _) =
            calling(&mut harness, [Respond::Cancel], &[("select", select_args())]).await;

        assert_eq!(answers, ["cancelled"]);
    }

    async fn a_dialog_the_user_never_sees_says_so_apart_from_a_cancel(transport) {
        let mut harness = harness(transport).await;

        let (answers, _) =
            calling(&mut harness, [Respond::NotShown], &[("select", select_args())]).await;

        assert_eq!(answers, ["not_shown"]);
    }

    async fn a_dialog_that_runs_out_of_time_says_so_and_carries_its_limit(transport) {
        let mut harness = harness(transport).await;
        let args = json!({ "title": "Quick", "timeout_ms": 2500 });

        let (answers, ui) =
            calling(&mut harness, [Respond::TimeOut], &[("confirm", args)]).await;

        assert_eq!(answers, ["timed_out"]);
        assert_eq!(ui.asked()[0].timeout, Some(Duration::from_millis(2500)));
    }

    async fn a_confirm_keeps_its_message_and_an_input_its_placeholder(transport) {
        let mut harness = harness(transport).await;
        let dialogs = [
            json!({ "kind": "confirm", "title": "Run it?", "message": "rm -rf target" }),
            json!({ "kind": "input", "title": "Name", "placeholder": "a-b-c" }),
        ];

        let (answers, ui) = calling(
            &mut harness,
            [Respond::Confirm(true), Respond::Input(String::new())],
            &[
                ("ask", json!({ "dialog": dialogs[0] })),
                ("ask", json!({ "dialog": dialogs[1] })),
            ],
        )
        .await;

        assert_eq!(answers, ["answered Confirm { confirmed: true }", "answered Input { text: \"\" }"]);
        let asked: Vec<_> = ui.asked().iter().map(|asked| &asked.dialog).collect();
        assert_eq!(
            asked,
            [
                &Dialog::Confirm {
                    title: "Run it?".to_owned(),
                    message: Some("rm -rf target".to_owned()),
                },
                &Dialog::Input {
                    title: "Name".to_owned(),
                    placeholder: Some("a-b-c".to_owned()),
                },
            ]
        );
    }

    async fn a_notification_a_status_and_a_widget_reach_the_front_end_in_order(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([]);
        let core = harness.core();

        ui.serve(async {
            for (command, args) in [
                ("notify", "warning check the config"),
                ("status", "git main"),
                ("widget", "todo write tests | ship it"),
                ("status", "git"),
                ("widget", "todo"),
            ] {
                core.run_command(command, args, &Cancel::new()).await.unwrap();
            }
        })
        .await;

        let widget = |key: &str, lines: &[&str]| Shown::Widget {
            plugin: UI_ID.to_owned(),
            key: key.to_owned(),
            lines: lines.iter().map(|line| StyledLine::plain(*line)).collect(),
        };
        let status = |text: Option<&str>| Shown::Status {
            plugin: UI_ID.to_owned(),
            key: "git".to_owned(),
            text: text.map(str::to_owned),
        };
        assert_eq!(
            ui.shown(),
            [
                Shown::Notify {
                    plugin: UI_ID.to_owned(),
                    level: NotifyLevel::Warning,
                    text: "check the config".to_owned(),
                },
                status(Some("main")),
                widget("todo", &["write tests", "ship it"]),
                status(None),
                widget("todo", &[]),
            ]
        );
    }

    async fn a_command_asks_the_user_and_reports_what_they_answered(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([Respond::Select(2), Respond::Cancel]);
        let core = harness.core();

        ui.serve(async {
            core.run_command("pick", "red green blue", &Cancel::new()).await.unwrap();
            core.run_command("confirm", "Sure?", &Cancel::new()).await.unwrap();
        })
        .await;

        assert_eq!(ui.notices(), ["answered 2", "cancelled"]);
    }

    async fn an_input_hook_asks_before_letting_the_text_through(transport) {
        let mut harness = harness(transport).await;
        let mut ui = harness.script_ui([Respond::Confirm(true), Respond::Confirm(false)]);

        let (allowed, refused) = {
            let (core, provider) = harness.parts();
            ui.serve(async {
                let events = core.submit(GUARDED).unwrap();
                let request = provider.next_request().await.unwrap();
                let sent = request.request().messages.clone();
                request.text("ok");
                request.finish();
                collect(events).await;
                let refused = collect(core.submit(GUARDED).unwrap()).await;
                (sent, describe_all(&refused))
            })
            .await
        };

        assert_eq!(allowed, [Message::user(GUARDED)]);
        assert_eq!(refused, ["run_end completed"], "consumed: no run, no request");
        assert_eq!(ui.asked().len(), 2);
    }
}

#[tokio::test]
#[should_panic(expected = "a dialog nobody scripted a response to")]
async fn a_dialog_nobody_scripted_fails_the_test() {
    let mut harness = harness(Transport::InProcess).await;

    calling(&mut harness, [], &[("select", select_args())]).await;
}

/// The core with the UI plugin loaded with a hook timeout of `timeout`, and its model.
async fn core_with_hook_timeout(timeout: &str) -> (Core, FakeProviderHandle) {
    start_core(
        &format!("[hooks]\ntimeout = \"{timeout}\""),
        &format!("[[plugin]]\nid = \"{UI_ID}\"\n"),
        vec![(UI_ID, ui_plugin())],
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn the_time_the_user_takes_to_answer_does_not_count_against_a_hook() {
    let (core, mut provider) = core_with_hook_timeout("2s").await;
    let mut ui = ScriptedUi::new(
        core.take_ui(&DialogKind::ALL).unwrap(),
        [Respond::Confirm(true)],
    )
    .after(Duration::from_mins(1));
    let started = Instant::now();

    let events = ui
        .serve(async {
            let events = core.submit(GUARDED).unwrap();
            let request = provider.next_request().await.unwrap();
            request.text("ok");
            request.finish();
            collect(events).await
        })
        .await;

    assert!(started.elapsed() >= Duration::from_mins(1));
    assert_eq!(
        describe_all(&events).last().map(String::as_str),
        Some("run_end completed")
    );
    assert!(
        !describe_all(&events)
            .iter()
            .any(|event| event.starts_with("warning")),
        "the hook did not time out: {events:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_dialog_the_plugin_gave_up_on_is_abandoned() {
    let (core, mut provider) = core_with_hook_timeout("2s").await;
    let mut ui = core.take_ui(&DialogKind::ALL).unwrap();
    let events = core.submit("go").unwrap();
    let pending = provider.next_request().await.unwrap();
    pending.tool_call("c0", "confirm", json!({ "title": "Sure?" }));
    pending.finish_tool_use();
    let UiEvent::Ask(request) = ui.next().await else {
        panic!("the tool asked a dialog");
    };
    assert!(!request.is_abandoned());

    core.abort();
    // The tool does not heed the abort, and is given up on once the grace has passed.
    let events = collect(events).await;

    assert!(request.is_abandoned());
    assert_eq!(
        describe_all(&events).last().map(String::as_str),
        Some("run_end aborted")
    );
}
