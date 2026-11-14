//! `/keymap` at work: the keys in effect, as the pager shows them, from the live keymap.

#![cfg(test)]

mod common;

use std::path::Path;

use velox_terminal_ui::{Keymap, Options};
use velox_test_fakes::{Harness, commands_plugin};

use common::{Step, command, ctrl, options, play, quit, silent};

fn keyed(keybinds: &str) -> Options {
    Options {
        keymap: Keymap::parse(keybinds, Path::new("keybinds.toml")).unwrap(),
        ..options()
    }
}

/// What the pager showed once `steps` were played, when `/keymap` was asked for in them.
async fn paged(options: Options, steps: Vec<Step>) -> common::Pictures {
    let (plugin, _) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    play(&mut harness, options, steps, silent).await.1
}

fn asking_for_the_keymap() -> Vec<Step> {
    let mut steps = command("/keymap");
    steps.extend([common::Shot("after")]);
    steps.extend(quit());
    steps
}

#[tokio::test]
async fn keymap_lists_every_focus_with_the_default_keys() {
    let pictures = paged(options(), asking_for_the_keymap()).await;

    insta::assert_snapshot!("the_default_keymap", pictures.of("pager"));
}

#[tokio::test]
async fn keymap_adds_nothing_to_the_conversation() {
    let pictures = paged(options(), asking_for_the_keymap()).await;

    let after = pictures.of("after");
    assert!(!after.contains("keymap"), "{after}");
    assert!(!after.contains("clear_or_quit"), "{after}");
}

#[tokio::test]
async fn keymap_marks_custom_and_disabled_keys_and_flags_what_cannot_be_reached() {
    let keybinds = r#"
[input]
line_end = ["end", "ctrl+t"]
delete_word_back = []

[app]
open_thinking = "alt+t"

[[app.run_command]]
command = "echo"
args = "hello"
keys = "ctrl+g"

[[app.run_command]]
command = "gone"
keys = ["ctrl+x", "alt+x"]

[[app.select_model]]
model = "fake/fake-1"
level = "high"
keys = "alt+1"

[[app.select_model]]
model = "nobody/nothing"
keys = "alt+2"

[[app.set_thinking]]
level = "low"
keys = "alt+l"
"#;

    let pictures = paged(keyed(keybinds), asking_for_the_keymap()).await;

    insta::assert_snapshot!("custom_disabled_and_unavailable", pictures.of("pager"));
}

#[tokio::test]
async fn a_key_bound_to_keymap_opens_it() {
    let keybinds = "[[app.run_command]]\ncommand = \"keymap\"\nkeys = \"ctrl+g\"\n";
    let mut steps = vec![ctrl('g')];
    steps.extend(quit());

    let pictures = paged(keyed(keybinds), steps).await;

    let page = pictures.of("pager");
    assert!(page.starts_with("Keymap\n"), "{page}");
    assert!(page.contains("run_command"), "{page}");
}

#[tokio::test]
async fn keymap_has_no_key_of_its_own() {
    let keys = velox_terminal_ui::default_bindings();

    assert!(keys.iter().all(|binding| binding.action != "keymap"));
}

fn with_files(dir: &tempfile::TempDir, started_with: &str) -> Options {
    Options {
        config_path: Some(dir.path().join("config.toml")),
        keybinds_path: Some(dir.path().join("keybinds.toml")),
        ..keyed(started_with)
    }
}

const GOOD_CONFIG: &str = "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n";

/// Plays a `/reload` and then `/keymap`.
fn reloading_then_asking() -> Vec<Step> {
    let mut steps = command("/reload");
    steps.extend(command("/keymap"));
    steps.extend(quit());
    steps
}

/// The page with the temporary directory the files were in written as `<dir>`.
fn without_the_directory(page: &str, dir: &tempfile::TempDir) -> String {
    page.replace(dir.path().to_str().unwrap(), "<dir>")
}

#[tokio::test]
async fn keymap_after_a_failed_reload_shows_the_last_good_keymap_the_file_and_the_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), GOOD_CONFIG).unwrap();
    std::fs::write(
        dir.path().join("keybinds.toml"),
        "[input]\nline_end = \"ctrl+t\"\nbogus = \"alt+x\"\n",
    )
    .unwrap();

    let started_with = "[input]\nline_end = \"ctrl+t\"\n";
    let pictures = paged(with_files(&dir, started_with), reloading_then_asking()).await;

    insta::assert_snapshot!(
        "after_a_failed_reload",
        without_the_directory(pictures.of("pager"), &dir)
    );
}

#[tokio::test]
async fn keymap_after_a_good_reload_shows_the_new_keymap_and_no_failure() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), GOOD_CONFIG).unwrap();
    std::fs::write(
        dir.path().join("keybinds.toml"),
        "[input]\nline_end = \"ctrl+t\"\n",
    )
    .unwrap();

    let mut steps = command("/keymap");
    steps.extend(reloading_then_asking());
    // The first look is at the keymap the session started with, the second at the file's.
    let pictures = paged(with_files(&dir, ""), steps).await;

    let page = pictures.of("pager");
    let (before, after) = page.split_once("--- next page ---").unwrap();
    assert!(!before.contains("ctrl+t"), "{before}");
    assert!(after.contains("ctrl+t"), "{after}");
    assert!(!after.contains("last reload failed"), "{after}");
}
