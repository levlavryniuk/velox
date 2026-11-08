//! Keys the user bound to a target in `keybinds.toml`: a Command to run, a model to stage, a
//! thinking level to stage. Keys in, what the terminal, the plugin and the config file show out.

#![cfg(test)]

mod common;

use std::path::Path;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use velox_terminal_ui::{Keymap, Options};
use velox_test_fakes::{FakeProviderHandle, Harness, commands_plugin};

use common::{Shot, Step, Type, Wait, command, key, options, play, quit, silent};

fn alt(c: char) -> Step {
    Step::Input(Event::Key(KeyEvent::new(
        KeyCode::Char(c),
        KeyModifiers::ALT,
    )))
}

fn keyed(keybinds: &str) -> Options {
    Options {
        keymap: Keymap::parse(keybinds, Path::new("keybinds.toml")).unwrap(),
        ..options()
    }
}

/// `alt+<key>` runs the Command `name` with `args`.
fn running(name: &str, args: &str, key: char) -> String {
    format!("[[app.run_command]]\ncommand = \"{name}\"\nargs = \"{args}\"\nkeys = \"alt+{key}\"\n")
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

/// The picture with its line breaks and runs of spaces made one space, for a message that wraps.
fn flat(picture: &str) -> String {
    picture.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::test]
async fn a_key_runs_a_plugin_command_and_leaves_the_draft_and_its_history_alone() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let mut steps = command("first");
    steps.extend([Wait(300), Type("draft"), alt('e'), Wait(150)]);
    steps.push(Shot("ran"));
    steps.extend([key(KeyCode::Up), Shot("recalled")]);
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed(&running("echo", "hi there", 'e')),
        steps,
        answer_ok,
    )
    .await;

    assert_eq!(log.entries(), ["cmds echo hi there"]);
    let ran = pictures.of("ran");
    assert!(
        ran.lines().any(|row| row == " draft"),
        "the draft stays: {ran}"
    );
    assert!(
        !ran.contains("> /echo"),
        "a command is not a message: {ran}"
    );
    let recalled = pictures.of("recalled");
    assert!(
        !recalled.contains("/echo"),
        "the key left no trace in the history: {recalled}"
    );
}

#[tokio::test]
async fn a_key_carries_out_a_reserved_command() {
    let mut harness = Harness::new().await;
    let mut steps = vec![alt('m'), Shot("models")];
    steps.extend([key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed(&running("model", "", 'm')),
        steps,
        silent,
    )
    .await;

    assert!(pictures.of("models").contains("Model  2 of 2"));
}

#[tokio::test]
async fn a_key_says_a_command_is_already_running_while_another_one_is() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let mut steps = command("/hang");
    steps.extend([alt('e'), Shot("busy"), key(KeyCode::Esc), Wait(200)]);
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed(&running("echo", "hi", 'e')),
        steps,
        silent,
    )
    .await;

    assert!(
        pictures.of("busy").contains("a command is already running"),
        "{}",
        pictures.of("busy")
    );
    assert_eq!(log.entries(), ["cmds hang cancelled"]);
}

#[tokio::test]
async fn a_key_for_a_command_nothing_has_says_so_and_does_nothing() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("draft"), alt('e'), Shot("unavailable")];
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed(&running("nope", "", 'e')),
        steps,
        silent,
    )
    .await;

    let unavailable = pictures.of("unavailable");
    assert!(
        flat(unavailable).contains("/nope is not available"),
        "{unavailable}"
    );
    assert!(unavailable.lines().any(|row| row == " draft"));
    assert!(harness.provider.recorded().await.is_empty());
}

#[tokio::test]
async fn a_key_for_a_command_whose_plugin_is_gone_says_so_after_a_reload() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n",
    )
    .unwrap();
    let options = Options {
        config_path: Some(path),
        ..keyed(&running("echo", "hi", 'e'))
    };
    let mut steps = vec![alt('e'), Wait(150)];
    steps.extend(command("/reload"));
    steps.extend([alt('e'), Shot("gone")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    assert_eq!(log.entries(), ["cmds echo hi"], "only before the reload");
    assert!(
        flat(pictures.of("gone")).contains("/echo is not available"),
        "{}",
        pictures.of("gone")
    );
}

#[tokio::test]
async fn a_key_for_a_skill_sends_it_as_a_message_like_typing_it_would() {
    let mut harness = Harness::new().await;
    let mut steps = vec![alt('v'), Wait(300), Shot("sent")];
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        keyed(&running("velox", "", 'v')),
        steps,
        answer_ok,
    )
    .await;

    assert!(
        pictures.of("sent").contains("> skill:velox"),
        "{}",
        pictures.of("sent")
    );
    assert_eq!(harness.provider.recorded().await.len(), 1);
}

#[tokio::test]
async fn bound_keys_go_with_the_keymap_a_reload_brings() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keybinds.toml");
    std::fs::write(&path, running("echo", "hi", 'e')).unwrap();
    let options = Options {
        keymap: Keymap::load(&path).unwrap(),
        keybinds_path: Some(path.clone()),
        ..options()
    };
    let mut steps = vec![alt('e'), Wait(150)];
    steps.extend(command("/reload"));
    steps.extend([alt('e'), Shot("rebound")]);
    steps.extend(quit());
    // The file changes before the keys are played, which is what a reload is for.
    std::fs::write(&path, running("nope", "", 'e')).unwrap();

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    assert_eq!(log.entries(), ["cmds echo hi"], "only before the reload");
    assert!(
        flat(pictures.of("rebound")).contains("/nope is not available"),
        "{}",
        pictures.of("rebound")
    );
}
