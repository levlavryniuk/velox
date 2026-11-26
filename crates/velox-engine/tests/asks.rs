//! Who can answer: a tool that asks the user is offered only on the turns where a Front-end that
//! draws its dialogs holds the `Ui`, and a dialog nobody is there to draw comes back not shown.

#![cfg(test)]

use serde_json::{Value, json};
use velox_engine::UiEvent;
use velox_protocol::{Dialog, DialogKind, Request};
use velox_test_fakes::{
    Asked, Harness, Transport, UI_ID, collect, example_binary, tool_results, ui_plugin,
};

/// The tools of the UI plugin that ask the user, sorted.
const ASKING: [&str; 4] = ["ask", "confirm", "input", "select"];

async fn harness(transport: Transport) -> Harness {
    let plugin = transport.load(ui_plugin(), example_binary("ui-plugin"));
    Harness::with_plugins(vec![(UI_ID, plugin)]).await
}

/// The names of the tools `request` offers, sorted.
fn offered(request: &Request) -> Vec<String> {
    let mut names: Vec<_> = request.tools.iter().map(|tool| tool.name.clone()).collect();
    names.sort();
    names
}

/// Which of the tools that ask the user `request` offers.
fn asking_offered(request: &Request) -> Vec<String> {
    offered(request)
        .into_iter()
        .filter(|name| ASKING.contains(&name.as_str()))
        .collect()
}

fn notify_args() -> Value {
    json!({ "level": "info", "text": "working" })
}

fn select_args() -> Value {
    json!({ "title": "Pick a branch", "options": ["main", "dev"] })
}

velox_test_fakes::over_both_transports! {
    async fn a_front_end_is_offered_the_tools_whose_dialogs_it_draws_and_no_others(transport) {
        let mut harness = harness(transport).await;
        let _ui = harness.script_ui_drawing(&[DialogKind::Select, DialogKind::Input], []);

        let events = harness.submit("go").unwrap();
        let pending = harness.provider.next_request().await.unwrap();
        let asking = asking_offered(pending.request());
        pending.text("ok");
        pending.finish();
        collect(events).await;

        assert_eq!(asking, ["input", "select"]);
    }

    async fn a_call_that_slips_through_still_runs_and_its_dialog_is_not_shown(transport) {
        let mut harness = harness(transport).await;
        let mut ui = harness.script_ui_drawing(&[DialogKind::Select], []);

        let events = harness.submit("go").unwrap();
        let provider = &mut harness.provider;
        let results = ui
            .serve(async {
                let pending = provider.next_request().await.unwrap();
                pending.tool_call("c0", "confirm", json!({ "title": "Push?" }));
                pending.finish_tool_use();
                let pending = provider.next_request().await.unwrap();
                let results = tool_results(&pending.request().messages);
                pending.text("ok");
                pending.finish();
                collect(events).await;
                results
            })
            .await;

        assert_eq!(results, [("c0".to_owned(), false, "not_shown".to_owned())]);
        assert_eq!(ui.asked(), []);
        assert_eq!(
            ui.unshown(),
            [Asked {
                plugin: UI_ID.to_owned(),
                dialog: Dialog::Confirm {
                    title: "Push?".to_owned(),
                    message: None,
                },
                timeout: None,
            }]
        );
    }
}

#[tokio::test]
async fn a_tool_that_asks_is_offered_from_the_turn_after_a_front_end_takes_the_ui_until_it_lets_go()
{
    let mut harness = harness(Transport::InProcess).await;
    let events = harness.submit("go").unwrap();

    let before = harness.provider.next_request().await.unwrap();
    let offered_before = offered(before.request());
    before.tool_call("c0", "notify", notify_args());
    before.finish_tool_use();
    let ui = harness.script_ui([]);
    let held = harness.provider.next_request().await.unwrap();
    let offered_while_held = asking_offered(held.request());
    held.tool_call("c1", "notify", notify_args());
    held.finish_tool_use();
    drop(ui);
    let after = harness.provider.next_request().await.unwrap();
    let offered_after = asking_offered(after.request());
    after.text("ok");
    after.finish();
    collect(events).await;

    assert!(
        offered_before.contains(&"notify".to_owned()),
        "a tool that asks nothing is offered: {offered_before:?}"
    );
    assert!(
        !offered_before
            .iter()
            .any(|name| ASKING.contains(&name.as_str())),
        "{offered_before:?}"
    );
    assert_eq!(offered_while_held, ASKING);
    assert!(offered_after.is_empty(), "{offered_after:?}");
}

#[tokio::test]
async fn a_dialog_on_screen_when_the_front_end_goes_away_is_cancelled_and_one_waiting_is_not_shown()
{
    let mut harness = harness(Transport::InProcess).await;
    let mut ui = harness.core().take_ui(&DialogKind::ALL).unwrap();
    let events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.tool_call("c0", "select", select_args());
    pending.tool_call("c1", "confirm", json!({ "title": "Push?" }));
    pending.finish_tool_use();

    let UiEvent::Ask(mut on_screen) = ui.next().await else {
        panic!("a tool asked a dialog");
    };
    on_screen.mark_shown();
    let select_on_screen = on_screen.dialog.kind() == DialogKind::Select;
    // Gives the other tool its turn to ask, so its dialog waits behind this one.
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    drop((on_screen, ui));
    let pending = harness.provider.next_request().await.unwrap();
    let results = tool_results(&pending.request().messages);
    pending.text("ok");
    pending.finish();
    collect(events).await;

    let outcomes: Vec<_> = results.iter().map(|(_, _, text)| text.as_str()).collect();
    let expected = if select_on_screen {
        ["cancelled", "not_shown"]
    } else {
        ["not_shown", "cancelled"]
    };
    assert_eq!(outcomes, expected);
}
