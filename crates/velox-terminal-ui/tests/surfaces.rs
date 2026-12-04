//! The keymap on every surface of the interactive Front-end besides the main draft: pickers,
//! confirmations and plugin forms, with the dialog masking the app. Keys in, what the terminal
//! shows and what the plugin was told out. Every hint is the keymap's: it follows a rebound key
//! and leaves out one that is turned off.

#![cfg(test)]

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use velox_terminal_ui::{Keymap, Options};
use velox_test_fakes::{FakeProviderHandle, Harness, UI_ID, tool_results, ui_plugin};

use common::{Shot, Step, Type, Wait, command, ctrl, enter, key, options, play, quit, silent};

/// The text of the draft file at `path`, which holds the draft as JSON.
fn saved_text(path: &std::path::Path) -> String {
    let saved: velox_protocol::TextWithImages =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    saved.text
}

#[tokio::test]
async fn a_draft_before_the_first_message_is_saved_and_restored() {
    let mut harness = Harness::new().await;
    let session = harness.core().session_path().await.unwrap();
    let draft = session.with_extension("draft");
    let check = draft.clone();
    play(
        &mut harness,
        options(),
        vec![Type("unfinished prompt"), Wait(700)],
        async move |_| {
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(!check.exists(), "the draft should be debounced");
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(saved_text(&check), "unfinished prompt");
        },
    )
    .await;
    assert!(
        session.exists(),
        "the session must be discoverable before its first message"
    );

    let mut resumed = harness.resumed().await;
    let (_, pictures) = play(
        &mut resumed,
        options(),
        vec![Shot("restored"), Wait(50), ctrl('c')],
        silent,
    )
    .await;
    assert!(
        pictures.of("restored").contains("unfinished prompt"),
        "{}",
        pictures.of("restored")
    );
    assert!(
        !draft.exists(),
        "clearing the editor must remove the saved draft"
    );
}

#[tokio::test]
async fn quitting_with_ctrl_c_restores_the_unsent_draft_on_continue() {
    let mut harness = Harness::new().await;
    play(
        &mut harness,
        options(),
        vec![Type("keep this draft"), Wait(600), ctrl('c'), ctrl('c')],
        silent,
    )
    .await;
    let mut resumed = harness.resumed().await;
    let (_, pictures) = play(&mut resumed, options(), vec![Shot("draft")], silent).await;
    assert!(
        pictures.of("draft").contains("keep this draft"),
        "{}",
        pictures.of("draft")
    );
}

#[tokio::test]
async fn quitting_before_the_save_delay_keeps_the_draft() {
    let mut harness = Harness::new().await;
    play(
        &mut harness,
        options(),
        vec![Type("quick draft"), ctrl('c'), ctrl('c')],
        silent,
    )
    .await;
    let mut resumed = harness.resumed().await;
    let (_, pictures) = play(&mut resumed, options(), vec![Shot("draft")], silent).await;
    assert!(
        pictures.of("draft").contains("quick draft"),
        "{}",
        pictures.of("draft")
    );
}

#[tokio::test]
async fn clearing_then_typing_replaces_the_old_draft_even_when_quitting() {
    let mut harness = Harness::new().await;
    play(
        &mut harness,
        options(),
        vec![
            Type("old draft"),
            ctrl('c'),
            Type("new draft"),
            ctrl('c'),
            ctrl('c'),
        ],
        silent,
    )
    .await;
    let mut resumed = harness.resumed().await;
    let (_, pictures) = play(&mut resumed, options(), vec![Shot("draft")], silent).await;
    assert!(
        pictures.of("draft").contains("new draft"),
        "{}",
        pictures.of("draft")
    );
    assert!(
        !pictures.of("draft").contains("old draft"),
        "{}",
        pictures.of("draft")
    );
}

#[tokio::test]
async fn a_large_paste_is_saved_in_full_and_removed_on_submission() {
    const TEXT: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven\n";
    let mut harness = Harness::new().await;
    let path = harness
        .core()
        .session_path()
        .await
        .unwrap()
        .with_extension("draft");
    let check = path.clone();
    play(
        &mut harness,
        options(),
        vec![Type(TEXT), Wait(700), enter(), Wait(200)],
        async move |provider| {
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert_eq!(saved_text(&check), TEXT);
            let request = provider.next_request().await.unwrap();
            request.text("ok");
            request.finish();
        },
    )
    .await;
    assert!(!path.exists(), "a submitted draft must not be restored");
}

/// Options with the keymap `keybinds` describes.
fn keyed(keybinds: &str) -> Options {
    Options {
        keymap: Keymap::parse(keybinds, Path::new("keybinds.toml")).unwrap(),
        ..options()
    }
}

/// A key pressed with `modifiers` held.
fn chord(code: KeyCode, modifiers: KeyModifiers) -> Step {
    Step::Input(Event::Key(KeyEvent::new(code, modifiers)))
}

/// Whether `picture` shows the cursor of the picker on `entry`.
fn cursor_on(picture: &str, entry: &str) -> bool {
    picture.contains(&format!("▸ {entry}"))
}

#[tokio::test]
async fn a_rebound_picker_key_moves_the_cursor_where_the_old_one_no_longer_does() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([
        Shot("open"),
        key(KeyCode::Down),
        Shot("old key"),
        ctrl('j'),
        Shot("new key"),
        key(KeyCode::Esc),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed("[picker]\ndown = \"ctrl+j\"\n"),
        steps,
        silent,
    )
    .await;

    assert!(
        pictures.of("open").contains("↑/ctrl+j move · "),
        "the hint names the key: {}",
        pictures.of("open")
    );
    assert!(cursor_on(pictures.of("old key"), "fake/fake-1"));
    assert!(cursor_on(pictures.of("new key"), "fake/fake-2"));
}

#[tokio::test]
async fn a_picker_whose_cancel_is_turned_off_stays_open_on_escape_and_says_nothing_of_it() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([
        Shot("open"),
        key(KeyCode::Esc),
        ctrl('c'),
        Shot("after both"),
        enter(),
        Wait(100),
        Shot("chosen"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed("[dialog]\ncancel = []\n"),
        steps,
        silent,
    )
    .await;

    let hint = pictures
        .of("open")
        .lines()
        .find(|row| row.contains("↑↓ move"))
        .unwrap();
    assert_eq!(hint, " ↑↓ move · enter choose · ctrl+f favourite");
    assert!(pictures.of("after both").contains("Model"));
    assert!(!pictures.of("chosen").contains("Model"), "enter chose");
}

#[tokio::test]
async fn a_dialog_masks_the_app_so_its_keys_do_nothing_behind_a_picker() {
    let mut harness = Harness::new().await;
    // With ctrl+c no longer giving up, it is only the app's clear-or-quit, which twice quits.
    let mut steps = command("/model");
    steps.extend([ctrl('c'), ctrl('c'), Shot("still open"), key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed("[dialog]\ncancel = \"escape\"\n"),
        steps,
        silent,
    )
    .await;

    assert!(pictures.of("still open").contains("Model"));
}

/// Plays the model asking the user `dialog`, which `answers` hear the reply to.
async fn asking(provider: &mut FakeProviderHandle, dialog: Value, answers: &RefCell<Vec<String>>) {
    let request = provider.next_request().await.unwrap();
    request.tool_call("ask-1", "ask", json!({ "dialog": dialog }));
    request.finish_tool_use();
    let request = provider.next_request().await.unwrap();
    answers.borrow_mut().extend(
        tool_results(&request.request().messages)
            .into_iter()
            .map(|(_, _, text)| text),
    );
    request.text("ok");
    request.finish();
}

fn confirm() -> Value {
    json!({ "kind": "confirm", "title": "Delete it?" })
}

/// Types "go", so the model's question comes mid-run and takes the editor's place.
fn go_and_wait() -> Vec<Step> {
    vec![Type("go"), enter(), Wait(400)]
}

/// Plays `steps` while the model asks `dialog`; what the plugin was told is the result.
async fn asked(
    keybinds: &str,
    dialog: Value,
    mut steps: Vec<Step>,
) -> (common::Pictures, Vec<String>) {
    let mut harness = Harness::with_plugins(vec![(UI_ID, ui_plugin())]).await;
    let answers = RefCell::new(Vec::new());
    let mut all = go_and_wait();
    all.append(&mut steps);
    all.extend(quit());

    let (_, pictures) = play(&mut harness, keyed(keybinds), all, async |provider| {
        asking(provider, dialog, &answers).await;
    })
    .await;

    (pictures, answers.into_inner())
}

#[tokio::test]
async fn shift_y_and_shift_n_answer_a_confirmation_by_default() {
    let steps = vec![chord(KeyCode::Char('Y'), KeyModifiers::SHIFT), Wait(300)];
    let (_, said) = asked("", confirm(), steps).await;
    assert_eq!(said, ["answered Confirm { confirmed: true }"]);

    let steps = vec![chord(KeyCode::Char('N'), KeyModifiers::SHIFT), Wait(300)];
    let (_, said) = asked("", confirm(), steps).await;
    assert_eq!(said, ["answered Confirm { confirmed: false }"]);
}

#[tokio::test]
async fn a_rebound_confirm_key_answers_where_the_old_one_no_longer_does() {
    let steps = vec![
        key(KeyCode::Char('y')),
        Shot("old key"),
        key(KeyCode::Char('o')),
        Wait(300),
    ];

    let (pictures, said) = asked("[confirm]\nyes = \"o\"\nno = \"x\"\n", confirm(), steps).await;

    assert!(pictures.of("old key").contains("Delete it?"));
    assert!(
        pictures.of("old key").contains(" o yes · x no · ← move"),
        "{}",
        pictures.of("old key")
    );
    assert_eq!(said, ["answered Confirm { confirmed: true }"]);
}

#[tokio::test]
async fn a_confirmation_whose_keys_are_turned_off_leaves_them_out_of_the_hint() {
    let steps = vec![
        key(KeyCode::Esc),
        enter(),
        Shot("nothing"),
        key(KeyCode::Char('n')),
        Wait(300),
    ];

    let (pictures, said) = asked(
        "[dialog]\ncancel = []\n[confirm]\nchoose = []\n",
        confirm(),
        steps,
    )
    .await;

    let shown = pictures.of("nothing");
    assert!(shown.contains("Delete it?"), "still asking: {shown}");
    let hint = shown.lines().find(|row| row.contains("y yes")).unwrap();
    assert_eq!(hint, " y yes · n no · ← move");
    assert_eq!(said, ["answered Confirm { confirmed: false }"]);
}

fn input() -> Value {
    json!({ "kind": "input", "title": "Branch name" })
}

#[tokio::test]
async fn a_plugin_form_edits_with_the_input_keys_and_hints_only_the_keys_that_are_on() {
    let steps = vec![
        Type("bc"),
        key(KeyCode::Home),
        key(KeyCode::Char('a')),
        ctrl('b'),
        key(KeyCode::Char('X')),
        Shot("edited"),
        enter(),
        Wait(300),
    ];

    let (pictures, said) = asked(
        "[input]\nline_start = \"ctrl+b\"\n[dialog]\ncancel = []\n",
        input(),
        steps,
    )
    .await;

    let shown = pictures.of("edited");
    assert!(
        shown.contains("Xbca"),
        "home no longer goes to the start: {shown}"
    );
    let hint = shown.lines().find(|row| row.contains("submit")).unwrap();
    assert_eq!(hint, " enter submit");
    assert_eq!(said, ["answered Input { text: \"Xbca\" }"]);
}

#[tokio::test]
async fn a_plugin_form_gives_up_on_the_dialogs_cancel_key() {
    let steps = vec![ctrl('c'), Wait(300)];

    let (_, said) = asked("", input(), steps).await;

    assert_eq!(said, ["cancelled"]);
}

#[tokio::test]
async fn a_plugin_picker_follows_the_pickers_keys() {
    let select =
        json!({ "kind": "select", "title": "Pick a branch", "options": ["main", "dev", "next"] });
    let steps = vec![ctrl('j'), ctrl('j'), enter(), Wait(300)];

    let (_, said) = asked("[picker]\ndown = \"ctrl+j\"\n", select, steps).await;

    assert_eq!(said, ["answered Select { index: 2 }"]);
}

#[tokio::test]
async fn the_second_press_notices_name_the_keys_the_actions_have() {
    let mut harness = Harness::new().await;
    let steps = vec![Type("abc"), ctrl('q'), Shot("quit"), ctrl('q')];

    let (_, pictures) = play(
        &mut harness,
        keyed("[app]\nclear_or_quit = \"ctrl+q\"\n"),
        steps,
        silent,
    )
    .await;

    assert!(pictures.of("quit").contains("Press Ctrl+Q again to quit"));
}

#[tokio::test]
async fn the_amend_notice_names_the_key_amend_has() {
    let mut harness = Harness::new().await;
    let mut steps = vec![ctrl('g'), Shot("armed")];
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed("[draft]\namend = \"ctrl+g\"\n"),
        steps,
        silent,
    )
    .await;

    assert!(
        pictures
            .of("armed")
            .contains("Press Ctrl+G again to amend an earlier message")
    );
}

#[tokio::test]
async fn the_status_of_a_run_offers_the_interrupt_key_and_stops_when_it_is_turned_off() {
    let run = || {
        let mut steps = vec![Type("go"), enter(), Wait(200), Shot("working")];
        steps.extend(quit());
        steps
    };
    let mut harness = Harness::new().await;
    let (_, rebound) = play(
        &mut harness,
        keyed("[app]\ninterrupt = \"ctrl+x\"\n"),
        run(),
        silent,
    )
    .await;
    let mut harness = Harness::new().await;
    let (_, disabled) = play(
        &mut harness,
        keyed("[app]\ninterrupt = []\n"),
        run(),
        silent,
    )
    .await;

    assert!(rebound.of("working").contains("Working… (Ctrl+X to abort)"));
    assert!(disabled.of("working").contains("Working…"));
    assert!(!disabled.of("working").contains("to abort"));
}

/// How long the scenarios that wait for the model's question give it.
const _: Duration = Duration::from_millis(400);
