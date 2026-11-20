//! The keymap at work on the main draft: keys in, what the terminal shows out. Focus precedence,
//! declining, rebound and disabled keys, second presses, and reloading the keymap.

#![cfg(test)]

mod common;

use std::path::Path;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use velox_protocol::Message;
use velox_terminal_ui::{Keymap, Options};
use velox_test_fakes::{FakeProviderHandle, Harness};

use common::{Shot, Step, Type, Wait, command, ctrl, enter, key, options, play, quit, silent};

/// Options with the keymap `keybinds` describes.
fn keyed(keybinds: &str) -> Options {
    Options {
        keymap: Keymap::parse(keybinds, Path::new("keybinds.toml")).unwrap(),
        ..options()
    }
}

/// Options for a session that shows an earlier message, which the draft can recall.
fn remembering(keybinds: &str) -> Options {
    Options {
        history: vec![Message::user("older")],
        ..keyed(keybinds)
    }
}

/// Whether `text` is a row of the draft, which is a row of just the text and its padding; the
/// same text in scrollback has a marker before it.
fn in_the_draft(picture: &str, text: &str) -> bool {
    picture.lines().any(|row| row == format!(" {text}"))
}

fn typed(c: char) -> Step {
    key(KeyCode::Char(c))
}

/// A key pressed with `modifiers` held.
fn chord(code: KeyCode, modifiers: KeyModifiers) -> Step {
    Step::Input(Event::Key(KeyEvent::new(code, modifiers)))
}

/// The auto-repeat of a key that is being held.
fn repeat(code: KeyCode, modifiers: KeyModifiers) -> Step {
    let held = KeyEvent::new_with_kind(code, modifiers, KeyEventKind::Repeat);
    Step::Input(Event::Key(held))
}

fn alt(code: KeyCode) -> Step {
    chord(code, KeyModifiers::ALT)
}

/// Answers the requests with "ok" until none comes for a while.
async fn answer_ok(provider: &mut FakeProviderHandle) {
    while let Ok(Some(request)) =
        tokio::time::timeout(Duration::from_secs(2), provider.next_request()).await
    {
        request.text("ok");
        request.finish();
    }
}

/// Plays `steps` against a model that is never asked anything.
async fn playing(options: Options, steps: Vec<Step>) -> common::Pictures {
    let mut harness = Harness::new().await;
    play(&mut harness, options, steps, silent).await.1
}

#[tokio::test]
async fn end_moves_to_the_end_of_the_line_and_ctrl_e_no_longer_does() {
    let mut steps = vec![Type("abc"), key(KeyCode::Home), ctrl('e'), typed('X')];
    steps.extend([Shot("after_ctrl_e"), key(KeyCode::End), typed('Y')]);
    steps.extend([Shot("after_end")]);
    steps.extend(quit());

    let pictures = playing(options(), steps).await;

    assert!(pictures.of("after_ctrl_e").contains(" Xabc"));
    assert!(pictures.of("after_end").contains(" XabcY"));
}

#[tokio::test]
async fn ctrl_enter_no_longer_submits_and_enter_does() {
    let mut steps = vec![
        Type("hello"),
        chord(KeyCode::Enter, KeyModifiers::CONTROL),
        Wait(100),
        Shot("held"),
        enter(),
        Wait(300),
        Shot("sent"),
    ];
    steps.extend(quit());

    let mut harness = Harness::new().await;
    let (_, pictures) = play(&mut harness, options(), steps, answer_ok).await;

    assert!(
        !pictures.of("held").contains("> hello"),
        "{}",
        pictures.of("held")
    );
    assert!(pictures.of("held").contains(" hello"));
    assert!(
        pictures.of("sent").contains("> hello"),
        "{}",
        pictures.of("sent")
    );
}

#[tokio::test]
async fn alt_backspace_deletes_a_word() {
    let mut steps = vec![Type("one two"), alt(KeyCode::Backspace), Shot("deleted")];
    steps.extend(quit());

    let pictures = playing(options(), steps).await;

    let deleted = pictures.of("deleted");
    assert!(deleted.contains(" one"), "{deleted}");
    assert!(!deleted.contains("two"), "{deleted}");
}

#[tokio::test]
async fn a_rebound_default_works_on_its_new_key_and_not_on_the_old_one() {
    let mut steps = vec![Type("abc"), key(KeyCode::Home), ctrl('t'), typed('X')];
    steps.extend([
        key(KeyCode::Home),
        key(KeyCode::End),
        typed('Y'),
        Shot("typed"),
    ]);
    steps.extend(quit());

    let pictures = playing(keyed("[input]\nline_end = \"ctrl+t\"\n"), steps).await;

    assert!(
        pictures.of("typed").contains(" YabcX"),
        "{}",
        pictures.of("typed")
    );
}

#[tokio::test]
async fn a_disabled_default_has_no_route_left() {
    let mut steps = vec![
        Type("a"),
        chord(KeyCode::Enter, KeyModifiers::SHIFT),
        alt(KeyCode::Enter),
        ctrl('j'),
        typed('b'),
        Shot("typed"),
    ];
    steps.extend(quit());

    let pictures = playing(keyed("[input]\nnewline = []\n"), steps).await;

    assert!(
        pictures.of("typed").contains(" ab"),
        "{}",
        pictures.of("typed")
    );
}

#[tokio::test]
async fn disabling_clear_or_quit_leaves_ctrl_c_with_nothing_to_do() {
    let mut steps = vec![Type("keep"), ctrl('c'), ctrl('c'), Shot("kept"), ctrl('u')];
    steps.extend(command("/quit"));

    let pictures = playing(keyed("[app]\nclear_or_quit = []\n"), steps).await;

    assert!(
        pictures.of("kept").contains(" keep"),
        "{}",
        pictures.of("kept")
    );
}

#[tokio::test]
async fn up_moves_through_the_rows_of_a_draft_and_recalls_history_only_from_the_top() {
    let mut steps = vec![Type("one\ntwo"), key(KeyCode::Up), Shot("moved")];
    steps.extend([
        key(KeyCode::Up),
        Shot("recalled"),
        key(KeyCode::Down),
        Shot("back"),
    ]);
    steps.extend(quit());

    let pictures = playing(remembering(""), steps).await;

    let moved = pictures.of("moved");
    assert!(
        in_the_draft(moved, "one") && in_the_draft(moved, "two"),
        "{moved}"
    );
    let recalled = pictures.of("recalled");
    assert!(
        in_the_draft(recalled, "older") && !in_the_draft(recalled, "two"),
        "{recalled}"
    );
    let back = pictures.of("back");
    assert!(
        in_the_draft(back, "one") && in_the_draft(back, "two"),
        "{back}"
    );
}

#[tokio::test]
async fn up_moves_the_candidates_while_there_are_some_and_not_the_history() {
    let mut steps = vec![Type("/re"), key(KeyCode::Up), Shot("up")];
    steps.extend(quit());

    let pictures = playing(remembering(""), steps).await;

    assert!(
        !in_the_draft(pictures.of("up"), "older"),
        "{}",
        pictures.of("up")
    );
    assert!(in_the_draft(pictures.of("up"), "/re"));
}

#[tokio::test]
async fn up_declines_to_the_history_once_completion_gives_it_up() {
    let mut steps = vec![Type("/re"), key(KeyCode::Esc), key(KeyCode::Up), Shot("up")];
    steps.extend(quit());

    let pictures = playing(remembering(""), steps).await;

    assert!(
        in_the_draft(pictures.of("up"), "older"),
        "{}",
        pictures.of("up")
    );
}

/// A session with one exchange in it, which is something to amend.
fn after_a_question() -> Vec<Step> {
    command("a question")
}

/// Plays `steps` after a question the model answered.
async fn amending(keybinds: &str, steps: Vec<Step>) -> common::Pictures {
    let mut harness = Harness::new().await;
    let mut asked = after_a_question();
    asked.extend(steps);
    play(&mut harness, keyed(keybinds), asked, answer_ok)
        .await
        .1
}

#[tokio::test]
async fn escape_twice_on_an_idle_empty_draft_opens_the_amend_picker() {
    let mut steps = vec![key(KeyCode::Esc), key(KeyCode::Esc), Shot("picker")];
    steps.push(key(KeyCode::Esc));
    steps.extend(quit());

    let pictures = amending("", steps).await;

    assert!(pictures.of("picker").contains("Amend a message"));
}

#[tokio::test]
async fn amend_counts_presses_of_any_of_its_keys_and_another_key_in_between_starts_over() {
    let keybinds = "[draft]\namend = [\"escape\", \"ctrl+g\"]\n";
    let mut steps = vec![
        key(KeyCode::Esc),
        ctrl('g'),
        Shot("two_keys"),
        key(KeyCode::Esc),
    ];
    steps.extend([
        key(KeyCode::Esc),
        ctrl('x'),
        key(KeyCode::Esc),
        Shot("interrupted"),
    ]);
    steps.extend(quit());

    let pictures = amending(keybinds, steps).await;

    assert!(pictures.of("two_keys").contains("Amend a message"));
    assert!(!pictures.of("interrupted").contains("Amend a message"));
}

#[tokio::test]
async fn disabling_amend_removes_the_double_escape() {
    let mut steps = vec![key(KeyCode::Esc), key(KeyCode::Esc), Shot("pressed")];
    steps.extend(quit());

    let pictures = amending("[draft]\namend = []\n", steps).await;

    assert!(!pictures.of("pressed").contains("Amend a message"));
}

#[tokio::test]
async fn clear_or_quit_counts_consecutive_presses_of_any_of_its_keys() {
    let keybinds = "[app]\nclear_or_quit = [\"ctrl+c\", \"ctrl+q\"]\n";
    // A scenario cannot send keys to a Front-end that quit, so this ends on its own only when
    // the second key, a different one, quit.
    let steps = vec![Type("abc"), ctrl('c'), Shot("cleared"), ctrl('q')];

    let pictures = playing(keyed(keybinds), steps).await;

    assert!(!pictures.of("cleared").contains(" abc"));
    assert!(
        pictures
            .of("cleared")
            .contains("Press Ctrl+C again to quit")
    );
}

#[tokio::test]
async fn another_key_between_two_presses_starts_the_count_over() {
    // The last Ctrl+C is the second of its own pair, which quits; a count that had not started
    // over would have quit at the one before it.
    let steps = vec![
        Type("abc"),
        ctrl('c'),
        typed('x'),
        ctrl('c'),
        Shot("again"),
        ctrl('c'),
    ];

    let pictures = playing(options(), steps).await;

    assert!(pictures.of("again").contains("Press Ctrl+C again to quit"));
}

#[tokio::test]
async fn a_held_key_neither_counts_as_the_second_press_nor_loses_the_first() {
    let steps = vec![
        Type("abc"),
        ctrl('c'),
        repeat(KeyCode::Char('c'), KeyModifiers::CONTROL),
        Shot("held"),
        ctrl('c'),
    ];

    let pictures = playing(options(), steps).await;

    assert!(pictures.of("held").contains("Press Ctrl+C again to quit"));
}

#[tokio::test]
async fn a_paste_is_text_and_never_a_key() {
    let mut steps = vec![Type("line one\nline two\u{3}\u{1b}"), Shot("pasted")];
    steps.extend(quit());

    let pictures = playing(remembering(""), steps).await;

    let pasted = pictures.of("pasted");
    assert!(
        pasted.contains(" line one") && pasted.contains(" line two"),
        "{pasted}"
    );
    assert!(!pasted.contains("> line one"), "not submitted: {pasted}");
    assert!(!pasted.contains("Amend a message"), "{pasted}");
}

/// A session that reads its config and keybinds from files in `dir`.
fn with_files(dir: &tempfile::TempDir, started_with: &str) -> Options {
    Options {
        config_path: Some(dir.path().join("config.toml")),
        keybinds_path: Some(dir.path().join("keybinds.toml")),
        ..keyed(started_with)
    }
}

const GOOD_CONFIG: &str = "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n";
const CTRL_T_KEYS: &str = "[input]\nline_end = \"ctrl+t\"\n";

/// Reloads, then types at the start of a line and moves to its end with Ctrl+T and End.
fn reload_and_try_the_keys() -> Vec<Step> {
    let mut steps = command("/reload");
    steps.extend([
        Shot("reloaded"),
        Type("abc"),
        key(KeyCode::Home),
        ctrl('t'),
        typed('X'),
    ]);
    steps.extend([
        key(KeyCode::Home),
        key(KeyCode::End),
        typed('Y'),
        Shot("typed"),
    ]);
    steps.extend(quit());
    steps
}

#[tokio::test]
async fn a_reload_swaps_in_a_good_keymap_even_when_the_config_is_broken() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), "model = [").unwrap();
    std::fs::write(dir.path().join("keybinds.toml"), CTRL_T_KEYS).unwrap();

    let pictures = playing(with_files(&dir, ""), reload_and_try_the_keys()).await;

    let reloaded = pictures.of("reloaded");
    assert!(reloaded.contains("Reloaded the keymap"), "{reloaded}");
    assert!(
        reloaded.contains("not reloaded, the old config is kept"),
        "{reloaded}"
    );
    assert!(
        pictures.of("typed").contains(" YabcX"),
        "{}",
        pictures.of("typed")
    );
}

#[tokio::test]
async fn a_reload_keeps_the_last_good_keymap_when_the_file_is_broken_and_still_reloads_the_config()
{
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), GOOD_CONFIG).unwrap();
    std::fs::write(
        dir.path().join("keybinds.toml"),
        "[input]\nbogus = \"ctrl+b\"\n",
    )
    .unwrap();

    let pictures = playing(with_files(&dir, CTRL_T_KEYS), reload_and_try_the_keys()).await;

    let reloaded = pictures.of("reloaded");
    assert!(
        reloaded.contains("not reloaded, the last good keymap is kept"),
        "{reloaded}"
    );
    let diagnostic = reloaded.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        diagnostic.contains("keybinds.toml:2:1: unknown action `bogus`"),
        "{reloaded}"
    );
    assert!(
        reloaded.contains("Reloaded the config and the plugins"),
        "{reloaded}"
    );
    assert!(
        pictures.of("typed").contains(" YabcX"),
        "{}",
        pictures.of("typed")
    );
}

#[tokio::test]
async fn a_reload_without_a_keybinds_file_goes_back_to_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), GOOD_CONFIG).unwrap();

    let pictures = playing(with_files(&dir, CTRL_T_KEYS), reload_and_try_the_keys()).await;

    assert!(pictures.of("reloaded").contains("Reloaded the keymap"));
    assert!(
        pictures.of("typed").contains(" XabcY"),
        "{}",
        pictures.of("typed")
    );
}

#[tokio::test]
async fn an_interrupt_on_a_new_key_aborts_the_run_and_escape_no_longer_does() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.extend([key(KeyCode::Esc), Wait(100), Shot("escaped")]);
    steps.extend([ctrl('g'), Wait(200), Shot("interrupted")]);
    steps.extend(quit());
    let working = async |provider: &mut FakeProviderHandle| {
        let request = provider.next_request().await.unwrap();
        request.text("Working on it");
        tokio::time::sleep(Duration::from_secs(1)).await;
    };

    let (_, pictures) = play(
        &mut harness,
        keyed("[app]\ninterrupt = \"ctrl+g\"\n"),
        steps,
        working,
    )
    .await;

    assert!(
        !pictures.of("escaped").contains("aborted"),
        "{}",
        pictures.of("escaped")
    );
    assert!(
        pictures.of("interrupted").contains("aborted"),
        "{}",
        pictures.of("interrupted")
    );
}
