//! The `amend` hook through the Front-end seam: it is told what the amend cut once the session
//! is cut and before the run starts again, and a plugin that fails or hangs does not stop it.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;
use velox_protocol::Hook;
use velox_test_fakes::{
    CALLS_ID, Harness, amend_report, calls_plugin, collect, describe_all, example_binary,
    failing_hooks_plugin, hanging_plugin, start_core,
};

/// Runs `input` while the model appends one `note` entry, then answers `ok`.
async fn run_with_a_note(harness: &mut Harness, input: &str, note: u32) {
    let events = harness.submit(input).unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let request = json!({ "call": "append_entry", "kind": "note", "data": note });
    pending.tool_call("c1", "core_call", json!({ "request": request }));
    pending.finish_tool_use();
    let pending = harness.provider.next_request().await.unwrap();
    pending.text("ok");
    pending.finish();
    collect(events).await;
}

velox_test_fakes::over_both_transports! {
    async fn the_hook_is_told_what_was_cut_from_a_session_that_is_already_cut(transport) {
        let plugin = transport.load(calls_plugin(), example_binary("calls-plugin"));
        let mut harness = Harness::with_plugins(vec![(CALLS_ID, plugin)]).await;
        run_with_a_note(&mut harness, "one", 1).await;
        run_with_a_note(&mut harness, "two", 2).await;
        let mut ui = harness.script_ui([]);

        let amended = ui
            .serve(async { harness.core().amend(1, "two again").await.unwrap() })
            .await;

        // `two`, its tool call, the result and the answer were cut; the note written in them
        // too, which is the only entry of the plugin that is in that stretch.
        assert_eq!(ui.notices(), [amend_report(4, &["note"], 4)]);
        assert_eq!(amended.kept.len(), 4);
    }
}

#[tokio::test]
async fn a_hook_that_fails_does_not_stop_the_amend_and_the_user_is_told() {
    let (core, mut provider) = start_core(
        "",
        "[[plugin]]\nid = \"broken\"\n",
        vec![("broken", failing_hooks_plugin("broken", &[Hook::Amend]))],
    )
    .await;
    let events = core.submit("first").unwrap();
    provider.next_request().await.unwrap().finish();
    collect(events).await;

    let amended = core.amend(0, "second").await.unwrap();
    let request = provider.next_request().await.unwrap();
    let sent = request.request().messages.clone();
    request.finish();
    let events = collect(amended.events).await;

    assert_eq!(sent, [velox_protocol::Message::user("second")]);
    assert_eq!(
        describe_all(&events)[0],
        "warning plugin `broken`: amend hook failed, what it changed in the discarded turns was not reverted: hook broke"
    );
}

#[tokio::test(start_paused = true)]
async fn a_hook_that_does_not_answer_in_time_is_given_up_on_at_its_timeout() {
    let (core, mut provider) = start_core(
        "[hooks]\ntimeout = \"2s\"",
        "[[plugin]]\nid = \"stuck\"\n",
        vec![("stuck", hanging_plugin("stuck", &[Hook::Amend]))],
    )
    .await;
    let events = core.submit("first").unwrap();
    provider.next_request().await.unwrap().finish();
    collect(events).await;
    let started = Instant::now();

    let amended = core.amend(0, "second").await.unwrap();

    assert_eq!(started.elapsed(), Duration::from_secs(2));
    provider.next_request().await.unwrap().finish();
    let events = collect(amended.events).await;
    assert_eq!(
        describe_all(&events)[0],
        "warning plugin `stuck`: amend hook failed, what it changed in the discarded turns was not reverted: no answer within 2s"
    );
}
