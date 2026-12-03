//! What plugins ask of the user and show them in the interactive Front-end: dialogs that take the
//! editor's place, notifications, footer statuses and widgets, drawn into a virtual terminal.

#![cfg(test)]

mod common;
#[path = "plugin_ui/questionnaire.rs"]
mod questionnaire;

use std::cell::RefCell;
use std::time::Duration;

use crossterm::event::KeyCode;
use serde_json::{Value, json};
use velox_terminal_ui::Options;
use velox_test_fakes::{FakeProviderHandle, Harness, UI_ID, tool_results, ui_plugin};

use common::{Shot, Type, Wait, command, ctrl, enter, key, options, play, quit, silent};

/// Options with a short working directory, so the footer has room for what plugins add to it.
fn roomy_footer() -> Options {
    Options {
        cwd: "/p".into(),
        ..options()
    }
}

/// The footer: the last line of `picture` with anything on it.
fn footer(picture: &str) -> &str {
    picture
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap()
}

async fn harness() -> Harness {
    Harness::with_plugins(vec![(UI_ID, ui_plugin())]).await
}

/// Plays the model: asks for the tool calls of `batches` one batch (an assistant message) after
/// the other, pausing `pause` before each, then says "ok". What the tools answered goes into
/// `answers`.
async fn calls(
    provider: &mut FakeProviderHandle,
    pause: Duration,
    batches: &[Vec<(&str, Value)>],
    answers: &RefCell<Vec<String>>,
) {
    let mut request = provider.next_request().await.unwrap();
    for (batch, calls) in batches.iter().enumerate() {
        tokio::time::sleep(pause).await;
        for (index, (name, args)) in calls.iter().enumerate() {
            request.tool_call(&format!("c{batch}-{index}"), name, args.clone());
        }
        request.finish_tool_use();
        request = provider.next_request().await.unwrap();
    }
    answers.borrow_mut().extend(
        tool_results(&request.request().messages)
            .into_iter()
            .map(|(_, _, text)| text),
    );
    request.text("ok");
    request.finish();
}

fn select_args() -> Value {
    json!({ "title": "Pick a branch", "options": ["main", "dev", "next"] })
}

/// Types "go" and waits for the run to have started, so the model's calls come mid-run.
fn start_run() -> Vec<common::Step> {
    vec![Type("go"), enter(), Wait(100)]
}

#[tokio::test]
async fn the_tools_that_ask_the_user_are_offered_only_while_the_tui_draws_their_dialogs() {
    let mut harness = harness().await;
    let offered = RefCell::new(Vec::new());
    let mut steps = start_run();
    steps.extend(quit());

    play(&mut harness, options(), steps, async |provider| {
        let request = provider.next_request().await.unwrap();
        let names = request.request().tools.iter().map(|tool| tool.name.clone());
        offered.borrow_mut().extend(names);
        request.text("ok");
        request.finish();
    })
    .await;

    let offered = offered.borrow();
    // `ask` opens every kind of dialog, questionnaires too.
    for asking in ["ask", "confirm", "input", "select"] {
        assert!(
            offered.iter().any(|name| name == asking),
            "{asking}: {offered:?}"
        );
    }
}

#[tokio::test]
async fn a_select_takes_the_editors_place_keeps_what_was_typed_and_answers_with_the_choice() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = start_run();
    steps.extend([
        Type("my draft"),
        Wait(500),
        Shot("asking"),
        Type("de"),
        Shot("filtered"),
        enter(),
        Wait(250),
        Shot("answered"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let batches = [vec![("select", select_args())]];
        calls(provider, Duration::from_millis(300), &batches, &answers).await;
    })
    .await;

    insta::assert_snapshot!("a_select_dialog", pictures.of("asking"));
    assert!(
        pictures.of("filtered").contains("1 of 3"),
        "{}",
        pictures.of("filtered")
    );
    assert_eq!(*answers.borrow(), ["answered 1"]);
    let after = pictures.of("answered");
    assert!(
        !after.contains("Pick a branch"),
        "the dialog closed: {after}"
    );
    assert!(after.contains("my draft"), "the draft is back: {after}");
}

#[tokio::test]
async fn a_confirm_starts_on_no_and_answers_to_a_key() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let confirm = |title: &str| json!({ "dialog": { "kind": "confirm", "title": title, "message": "It cannot be undone.\nReally?" } });
    let mut steps = start_run();
    steps.extend([
        Wait(250),
        Shot("asking"),
        enter(),
        Wait(250),
        key(KeyCode::Char('y')),
        Wait(250),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let batches = [
            vec![("ask", confirm("Delete it?"))],
            vec![("ask", confirm("Delete it for good?"))],
        ];
        calls(provider, Duration::from_millis(100), &batches, &answers).await;
    })
    .await;

    insta::assert_snapshot!("a_confirm_dialog", pictures.of("asking"));
    assert_eq!(
        *answers.borrow(),
        [
            "answered Confirm { confirmed: false }",
            "answered Confirm { confirmed: true }"
        ]
    );
}

#[tokio::test]
async fn an_input_shows_its_placeholder_until_typing_and_answers_with_the_text() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = start_run();
    steps.extend([
        Wait(250),
        Shot("asking"),
        Type("feature/x"),
        Shot("typed"),
        enter(),
        Wait(250),
    ]);
    steps.extend(quit());
    let ask = json!({ "dialog": { "kind": "input", "title": "Branch name", "placeholder": "e.g. fix/login" } });

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let batches = [vec![("ask", ask)]];
        calls(provider, Duration::from_millis(150), &batches, &answers).await;
    })
    .await;

    insta::assert_snapshot!("an_input_dialog", pictures.of("asking"));
    let typed = pictures.of("typed");
    assert!(typed.contains("feature/x"), "{typed}");
    assert!(!typed.contains("e.g. fix/login"), "{typed}");
    assert_eq!(
        *answers.borrow(),
        ["answered Input { text: \"feature/x\" }"]
    );
}

#[tokio::test]
async fn escape_cancels_the_dialog_and_leaves_the_run_going() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = start_run();
    steps.extend([Wait(250), key(KeyCode::Esc), Wait(300), Shot("after")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let batches = [vec![("select", select_args())]];
        calls(provider, Duration::from_millis(150), &batches, &answers).await;
    })
    .await;

    assert_eq!(*answers.borrow(), ["cancelled"]);
    let after = pictures.of("after");
    assert!(
        !after.contains("aborted"),
        "the run was not aborted: {after}"
    );
    assert!(
        after.contains("ok"),
        "the run went on to its answer: {after}"
    );
}

#[tokio::test]
async fn a_dialog_with_a_limit_counts_down_and_times_out() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = start_run();
    steps.extend([Wait(250), Shot("counting"), Wait(1900), Shot("out of time")]);
    steps.extend(quit());
    let args = json!({ "title": "Quick, sure?", "timeout_ms": 2000 });

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let batches = [vec![("confirm", args)]];
        calls(provider, Duration::from_millis(100), &batches, &answers).await;
    })
    .await;

    insta::assert_snapshot!("a_dialog_with_a_countdown", pictures.of("counting"));
    let expired = pictures.of("out of time");
    assert!(!expired.contains("y yes"), "the dialog closed: {expired}");
    assert_eq!(*answers.borrow(), ["timed_out"]);
}

#[tokio::test]
async fn dialogs_from_parallel_calls_queue_and_show_one_at_a_time() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = start_run();
    steps.extend([
        Wait(250),
        Shot("first of two"),
        enter(),
        Wait(250),
        Shot("second of two"),
        key(KeyCode::Char('y')),
        Wait(250),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let batches = [vec![
            ("select", select_args()),
            ("confirm", json!({ "title": "Push?" })),
        ]];
        calls(provider, Duration::from_millis(150), &batches, &answers).await;
    })
    .await;

    insta::assert_snapshot!("the_first_of_two_dialogs", pictures.of("first of two"));
    let second = pictures.of("second of two");
    assert!(second.contains("Push?"), "{second}");
    assert!(
        !second.contains("dialog 1 of"),
        "nothing is waiting behind it: {second}"
    );
    assert_eq!(*answers.borrow(), ["answered 0", "answered true"]);
}

#[tokio::test]
async fn ctrl_u_and_ctrl_d_scroll_the_conversation_behind_a_dialog() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = start_run();
    steps.extend([
        Wait(300),
        Shot("latest"),
        ctrl('u'),
        Shot("up"),
        ctrl('d'),
        Shot("back"),
        enter(),
        Wait(250),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let request = provider.next_request().await.unwrap();
        let lines: Vec<String> = (1..=40).map(|n| format!("line {n:02}\n")).collect();
        request.text(&lines.join("\n"));
        request.tool_call("c0", "select", select_args());
        request.finish_tool_use();
        let request = provider.next_request().await.unwrap();
        answers.borrow_mut().extend(
            tool_results(&request.request().messages)
                .into_iter()
                .map(|(_, _, text)| text),
        );
        request.text("ok");
        request.finish();
    })
    .await;

    // Away from the latest, the conversation offers to jump back to it.
    let scrolled = |shot: &str| pictures.of(shot).contains("Jump to latest");
    assert!(!scrolled("latest"), "{}", pictures.of("latest"));
    assert!(scrolled("up"), "{}", pictures.of("up"));
    assert!(
        pictures.of("up").contains("Pick a branch"),
        "the dialog stays open"
    );
    assert!(!scrolled("back"), "{}", pictures.of("back"));
    assert_eq!(*answers.borrow(), ["answered 0"]);
}

#[tokio::test]
async fn a_notification_is_a_line_in_the_conversation_styled_by_its_level() {
    let mut harness = harness().await;
    let mut steps = command("/notify info the build is green");
    steps.extend(command("/notify warning the disk is nearly full"));
    steps.extend(command("/notify error the deploy failed"));
    steps.push(Shot("notified"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    insta::assert_snapshot!("notifications", pictures.of("notified"));
}

#[tokio::test]
async fn statuses_follow_the_footer_and_are_cut_to_fit() {
    let mut harness = harness().await;
    let mut steps = command("/status git main");
    steps.extend(command("/status mode plan"));
    steps.push(Shot("two statuses"));
    steps.extend(command("/status git"));
    steps.push(Shot("one removed"));
    steps.extend(command(
        "/status mode a very long status that cannot possibly fit beside everything else",
    ));
    steps.push(Shot("cut"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, roomy_footer(), steps, silent).await;

    insta::assert_snapshot!("statuses_in_the_footer", pictures.of("two statuses"));
    let removed = pictures.of("one removed");
    assert!(
        removed.contains("plan") && !removed.contains("main"),
        "{removed}"
    );
    let footer = footer(pictures.of("cut"));
    assert!(footer.contains('…'), "{footer}");
    assert!(
        footer.chars().count() <= usize::from(common::SIZE.width),
        "{footer}"
    );
}

#[tokio::test]
async fn what_a_tool_spent_joins_the_session_cost_live_and_after_a_resume_but_not_the_context() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("spend"), enter(), Wait(400), Shot("live")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, roomy_footer(), steps, async |provider| {
        let request = provider.next_request().await.unwrap();
        request.tool_call("s", "spend", json!({}));
        request.finish_tool_use();
        let request = provider.next_request().await.unwrap();
        request.text("spent it");
        request.finish();
    })
    .await;

    assert_eq!(
        footer(pictures.of("live")),
        "/p · fake/fake-1 (off) · 0/100k · $0.250"
    );

    let history = harness.session_messages();
    let displays = harness.core().tool_displays(&history).await;
    let resumed = Options {
        history,
        displays,
        ..roomy_footer()
    };
    let mut steps = vec![Wait(200), Shot("resumed")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, resumed, steps, silent).await;

    assert_eq!(
        footer(pictures.of("resumed")),
        "/p · fake/fake-1 (off) · 0/100k · $0.250"
    );
}

#[tokio::test]
async fn a_widget_shows_above_the_queued_steers_until_it_is_cleared() {
    let mut harness = harness().await;
    let mut steps = start_run();
    steps.extend(command("/widget todo write tests | ship it"));
    steps.extend([Type("steer me"), enter(), Wait(100), Shot("widget")]);
    steps.extend(command("/widget todo"));
    steps.push(Shot("cleared"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let request = provider.next_request().await.unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        request.text("ok");
        request.finish();
    })
    .await;

    insta::assert_snapshot!("a_widget_above_a_steer", pictures.of("widget"));
    assert!(!pictures.of("cleared").contains("ship it"));
    assert!(
        pictures.of("cleared").contains("steer me"),
        "the steer stays queued"
    );
}

#[tokio::test]
async fn a_reload_forgets_what_the_old_plugins_showed() {
    let mut harness = harness().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        format!(
            "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"{UI_ID}\"\n"
        ),
    )
    .unwrap();
    let options = Options {
        config_path: Some(path),
        ..roomy_footer()
    };
    let mut steps = command("/status git main");
    steps.push(Shot("before"));
    steps.extend(command("/reload"));
    steps.push(Shot("after"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    assert!(
        pictures.of("before").contains("main"),
        "{}",
        pictures.of("before")
    );
    assert!(
        !pictures.of("after").contains(" main"),
        "{}",
        pictures.of("after")
    );
}
