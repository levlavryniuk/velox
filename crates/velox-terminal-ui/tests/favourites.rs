//! Favourite models at work in the interactive Front-end: marking them in the model picker,
//! cycling through them, and the thinking level each one remembers. Keys in, what the terminal
//! shows and what the config file holds out.

#![cfg(test)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use velox_protocol::{Credential, ThinkingLevel};
use velox_terminal_ui::{Keymap, Options};
use velox_test_fakes::Harness;

use common::{Shot, Step, Type, Wait, command, ctrl, enter, key, options, play, quit, silent};

/// `code` pressed with `modifiers` held.
fn chord(code: KeyCode, modifiers: KeyModifiers) -> Step {
    Step::Input(Event::Key(KeyEvent::new(code, modifiers)))
}

fn alt(c: char) -> Step {
    chord(KeyCode::Char(c), KeyModifiers::ALT)
}

fn ctrl_shift(c: char) -> Step {
    chord(
        KeyCode::Char(c),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}

/// Shift+Tab, which a terminal reports as its own key.
fn shift_tab() -> Step {
    chord(KeyCode::BackTab, KeyModifiers::SHIFT)
}

/// A harness whose user has marked `models`, in that order.
async fn marked(models: &[&str]) -> Harness {
    let harness = Harness::new().await;
    mark(&harness, models).await;
    harness
}

async fn mark(harness: &Harness, models: &[&str]) {
    for model in models {
        harness
            .core()
            .mark_favourite(&model.parse().unwrap())
            .await
            .unwrap();
    }
}

/// The favourites the Core has, as `model` or `model@level`.
fn favourites(harness: &Harness) -> Vec<String> {
    harness
        .core()
        .favourites()
        .iter()
        .map(|favourite| match favourite.thinking {
            Some(level) => format!("{}@{}", favourite.model, level.name()),
            None => favourite.model.to_string(),
        })
        .collect()
}

fn keyed(keybinds: &str) -> Options {
    Options {
        keymap: Keymap::parse(keybinds, Path::new("keybinds.toml")).unwrap(),
        ..options()
    }
}

/// Makes the directory the config file is in read-only, so that nothing can be saved to it, and
/// puts it back when dropped.
struct Unwritable(std::path::PathBuf);

impl Unwritable {
    fn config_of(harness: &Harness) -> Self {
        let directory = harness.config_path().parent().unwrap().to_owned();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();
        Self(directory)
    }
}

impl Drop for Unwritable {
    fn drop(&mut self) {
        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// The footer row, which says what is in use and, beside it, what is staged.
fn footer(picture: &str) -> &str {
    picture
        .lines()
        .rfind(|row| row.contains("/work/project"))
        .unwrap_or_default()
}

/// The selection displayed in the footer; choosing never writes a transcript notice.
fn staged(picture: &str) -> Option<&str> {
    assert!(!picture.contains("Next message:"), "{picture}");
    assert!(!footer(picture).contains("next:"), "{picture}");
    footer(picture).split(" · ").nth(1)
}

/// The picture with its line breaks and runs of spaces made one space, for a message that wraps.
fn flat(picture: &str) -> String {
    picture.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::test]
async fn the_model_picker_lists_the_favourites_first_and_then_the_other_models() {
    let mut harness = marked(&["fake/fake-2"]).await;
    let mut steps = command("/model");
    steps.extend([Shot("models"), key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    insta::assert_snapshot!("favourites_first", pictures.of("models"));
}

#[tokio::test]
async fn ctrl_f_marks_the_model_under_the_cursor_keeping_the_filter_and_the_cursor_on_it() {
    let mut harness = marked(&["fake/fake-1"]).await;
    let mut steps = command("/model");
    steps.extend([
        Type("fake-2"),
        Shot("filtered"),
        ctrl('f'),
        Wait(100),
        Shot("marked"),
        ctrl('f'),
        Wait(100),
        Shot("unmarked"),
        key(KeyCode::Esc),
        Shot("closed"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    insta::assert_snapshot!(
        "a_filtered_model_before_it_is_marked",
        pictures.of("filtered")
    );
    insta::assert_snapshot!("a_filtered_model_once_marked", pictures.of("marked"));
    insta::assert_snapshot!("a_filtered_model_once_unmarked", pictures.of("unmarked"));
    assert!(
        !footer(pictures.of("closed")).contains("next:"),
        "marking chose nothing: {}",
        pictures.of("closed")
    );
    assert_eq!(favourites(&harness), ["fake/fake-1"]);
}

#[tokio::test]
async fn a_model_marked_again_after_being_unmarked_goes_last() {
    let mut harness = marked(&["fake/fake-1", "fake/fake-2"]).await;
    // The cursor starts on fake-1, the model in use, and stays on it as it moves between groups.
    let mut steps = command("/model");
    steps.extend([ctrl('f'), Wait(100), Shot("unmarked"), ctrl('f'), Wait(100)]);
    steps.extend([Shot("marked again"), key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    insta::assert_snapshot!("a_favourite_unmarked", pictures.of("unmarked"));
    insta::assert_snapshot!(
        "a_favourite_marked_again_goes_last",
        pictures.of("marked again")
    );
    assert_eq!(favourites(&harness), ["fake/fake-2", "fake/fake-1"]);
}

#[tokio::test]
async fn ctrl_f_with_no_model_matching_the_filter_has_nothing_to_mark() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([Type("zzz"), ctrl('f'), Wait(100), Shot("nothing")]);
    steps.extend([key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(pictures.of("nothing").contains("no match"));
    assert_eq!(favourites(&harness), Vec::<String>::new());
}

#[tokio::test]
async fn a_favourite_that_cannot_be_saved_is_reported_and_the_model_stays_where_it_was() {
    let mut harness = Harness::new().await;
    let _read_only = Unwritable::config_of(&harness);
    let mut steps = command("/model");
    steps.extend([ctrl('f'), Wait(100), Shot("refused"), key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let refused = pictures.of("refused");
    assert!(refused.contains("config.toml"), "{refused}");
    assert!(
        !refused.contains("Favourites"),
        "membership is unchanged: {refused}"
    );
    assert_eq!(favourites(&harness), Vec::<String>::new());
}

/// `/model`, and a picture of the picker.
fn the_models_shown() -> Vec<Step> {
    let mut steps = command("/model");
    steps.extend([Shot("models"), key(KeyCode::Esc)]);
    steps.extend(quit());
    steps
}

#[tokio::test]
async fn the_hint_shows_the_effective_key_and_goes_when_the_key_is_turned_off() {
    for (keybinds, hint) in [
        ("", Some("ctrl+f favourite")),
        (
            "[model_picker]\ntoggle_favourite = \"alt+f\"\n",
            Some("alt+f favourite"),
        ),
        ("[model_picker]\ntoggle_favourite = []\n", None),
    ] {
        let mut harness = Harness::new().await;

        let (_, pictures) = play(&mut harness, keyed(keybinds), the_models_shown(), silent).await;

        let shown = pictures.of("models");
        match hint {
            Some(hint) => assert!(shown.contains(hint), "{shown}"),
            None => assert!(!shown.contains("favourite"), "{shown}"),
        }
    }
}

#[tokio::test]
async fn ctrl_l_opens_the_models() {
    let mut harness = Harness::new().await;
    let mut steps = vec![ctrl('l'), Shot("models"), key(KeyCode::Esc)];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(pictures.of("models").contains("Model  2 of 2"));
}

#[tokio::test]
async fn next_and_previous_cycle_through_the_favourites_and_wrap_round_at_both_ends() {
    let mut harness = marked(&["fake/fake-1", "fake/fake-2"]).await;
    let mut steps = vec![ctrl('p'), Shot("next")];
    steps.extend([ctrl('p'), Shot("next wraps")]);
    steps.extend([ctrl_shift('p'), Shot("previous wraps")]);
    steps.extend([ctrl_shift('p'), Shot("previous")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("next")), Some("fake/fake-2 (off)"));
    assert_eq!(staged(pictures.of("next wraps")), Some("fake/fake-1 (off)"));
    assert_eq!(
        staged(pictures.of("previous wraps")),
        Some("fake/fake-2 (off)")
    );
    assert_eq!(staged(pictures.of("previous")), Some("fake/fake-1 (off)"));
}

#[tokio::test]
async fn cycling_goes_from_the_choice_that_is_staged_and_not_the_model_in_use() {
    let mut harness = marked(&["fake/fake-2", "fake/fake-1"]).await;
    // fake-1 is in use and the second favourite; the first is staged, so next goes to the second.
    let mut steps = vec![ctrl('p'), Shot("first"), ctrl('p'), Shot("second")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("first")), Some("fake/fake-2 (off)"));
    assert_eq!(staged(pictures.of("second")), Some("fake/fake-1 (off)"));
}

#[tokio::test]
async fn with_no_favourite_there_is_nothing_to_cycle_to() {
    let mut harness = Harness::new().await;
    let mut steps = vec![ctrl('p'), Shot("none")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let none = pictures.of("none");
    assert!(
        flat(none)
            .contains("no favourite model to cycle to: mark some with Ctrl+F in the model picker"),
        "{none}"
    );
    assert!(!footer(none).contains("next:"));
}

#[tokio::test]
async fn one_favourite_is_chosen_if_it_is_not_in_use_and_otherwise_cycling_does_nothing() {
    let mut harness = marked(&["fake/fake-2"]).await;
    let mut steps = vec![ctrl('p'), Shot("chosen"), ctrl('p'), Shot("again")];
    steps.extend([ctrl_shift('p'), Shot("backwards")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("chosen")), Some("fake/fake-2 (off)"));
    assert_eq!(footer(pictures.of("again")), footer(pictures.of("chosen")));
    assert_eq!(
        footer(pictures.of("backwards")),
        footer(pictures.of("chosen"))
    );
    let said = |name| pictures.of(name).matches("Next message:").count();
    assert_eq!(said("backwards"), 0, "cycling is silent");
}

#[tokio::test]
async fn a_favourite_no_provider_offers_is_skipped() {
    let mut harness = marked(&["fake/fake-1", "gone/for-now", "fake/fake-2"]).await;
    let mut steps = vec![
        ctrl('p'),
        Shot("past it"),
        ctrl('p'),
        ctrl('p'),
        Shot("round"),
    ];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("past it")), Some("fake/fake-2 (off)"));
    assert!(!pictures.of("past it").contains("gone/for-now"));
    // fake-2, then fake-1 again, then fake-2: the missing one was never stopped at.
    assert_eq!(staged(pictures.of("round")), Some("fake/fake-2 (off)"));
    assert_eq!(
        favourites(&harness)[1],
        "gone/for-now",
        "it is still a favourite"
    );
}

#[tokio::test]
async fn a_favourite_that_is_offered_but_cannot_be_chosen_is_an_error_and_not_skipped() {
    let mut harness = Harness::keyed(Credential::api_key("sk-1")).await;
    mark(&harness, &["fake/fake-1", "fake/fake-2"]).await;
    harness.core().logout("fake").await.unwrap();
    let mut steps = vec![ctrl('p'), Shot("refused")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let refused = pictures.of("refused");
    assert!(refused.contains("fake"), "{refused}");
    assert!(!footer(refused).contains("next:"), "{refused}");
}

#[tokio::test]
async fn choosing_a_favourite_brings_back_the_level_asked_of_it_and_shows_what_it_runs_at() {
    let mut harness = marked(&["fake/fake-1", "fake/fake-2"]).await;
    harness
        .core()
        .set_favourite_thinking(&"fake/fake-2".parse().unwrap(), ThinkingLevel::High)
        .await
        .unwrap();
    harness
        .core()
        .set_favourite_thinking(&"fake/fake-1".parse().unwrap(), ThinkingLevel::Xhigh)
        .await
        .unwrap();
    let mut steps = vec![ctrl('p'), Shot("cycled")];
    steps.extend([ctrl_shift('p'), Shot("cycled to the model in use")]);
    steps.extend(command("/model"));
    steps.extend([key(KeyCode::Down), enter(), Wait(100), Shot("picked")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("cycled")), Some("fake/fake-2 (high)"));
    // fake-1 only runs at off, which is what the footer displays.
    assert_eq!(
        staged(pictures.of("cycled to the model in use")),
        Some("fake/fake-1 (off)")
    );
    assert_eq!(staged(pictures.of("picked")), Some("fake/fake-2 (high)"));
    assert_eq!(
        favourites(&harness),
        ["fake/fake-1@xhigh", "fake/fake-2@high"],
        "clamping did not erase what was asked for"
    );
}

#[tokio::test]
async fn a_favourite_with_no_level_of_its_own_gets_the_one_the_config_asks_for() {
    let mut harness = marked(&["fake/fake-2"]).await;
    let config = std::fs::read_to_string(harness.config_path()).unwrap();
    std::fs::write(
        harness.config_path(),
        format!("thinking = \"low\"\n{config}"),
    )
    .unwrap();
    let loaded = velox_engine::Config::load(&harness.config_path()).unwrap();
    harness.core().reload(loaded).await.unwrap();
    let mut steps = vec![ctrl('p'), Shot("cycled")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("cycled")), Some("fake/fake-2 (low)"));
}

#[tokio::test]
async fn a_model_that_is_not_a_favourite_keeps_the_level_that_is_staged() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([key(KeyCode::Down), enter(), Wait(100)]);
    steps.extend(command("/thinking"));
    steps.extend([key(KeyCode::Down), key(KeyCode::Down), enter(), Wait(100)]);
    steps.push(Shot("high"));
    steps.extend(command("/model"));
    steps.extend([key(KeyCode::Up), enter(), Wait(100), Shot("other model")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("high")), Some("fake/fake-2 (high)"));
    // fake-1 can only run at off; choosing it matches the working selection.
    assert_eq!(
        staged(pictures.of("other model")),
        Some("fake/fake-1 (off)")
    );
    assert!(
        favourites(&harness).is_empty(),
        "nothing is remembered for a model that is not a favourite"
    );
}

#[tokio::test]
async fn a_level_chosen_for_a_favourite_is_remembered_in_the_config() {
    let mut harness = marked(&["fake/fake-2"]).await;
    let mut steps = vec![ctrl('p')];
    steps.extend(command("/thinking"));
    steps.extend([key(KeyCode::Down), key(KeyCode::Down), enter(), Wait(100)]);
    steps.extend(quit());

    play(&mut harness, options(), steps, silent).await;

    assert_eq!(favourites(&harness), ["fake/fake-2@high"]);
    let written = std::fs::read_to_string(harness.config_path()).unwrap();
    assert!(written.contains("thinking = \"high\""), "{written}");
}

#[tokio::test]
async fn a_level_that_cannot_be_remembered_still_applies_and_says_it_was_not_saved() {
    let mut harness = marked(&["fake/fake-2"]).await;
    let mut steps = vec![ctrl('p')];
    steps.extend(command("/thinking"));
    let _read_only = Unwritable::config_of(&harness);
    steps.extend([key(KeyCode::Down), key(KeyCode::Down), enter(), Wait(100)]);
    steps.push(Shot("unsaved"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let unsaved = pictures.of("unsaved");
    assert!(
        unsaved.contains("thinking changed, favourite preference not"),
        "{unsaved}"
    );
    // A long temporary path wraps the warning right after the colon.
    assert!(unsaved.contains("saved:"), "{unsaved}");
    assert_eq!(staged(unsaved), Some("fake/fake-2 (high)"));
    assert_eq!(favourites(&harness), ["fake/fake-2"]);
}

#[tokio::test]
async fn unmarking_forgets_the_level_but_not_the_choice_in_use() {
    let mut harness = marked(&["fake/fake-2"]).await;
    harness
        .core()
        .set_favourite_thinking(&"fake/fake-2".parse().unwrap(), ThinkingLevel::High)
        .await
        .unwrap();
    let mut steps = vec![ctrl('p')];
    steps.extend(command("/model"));
    steps.extend([ctrl('f'), Wait(100), key(KeyCode::Esc), Shot("unmarked")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("unmarked")), Some("fake/fake-2 (high)"));
    assert_eq!(favourites(&harness), Vec::<String>::new());
}

#[tokio::test]
async fn shift_tab_cycles_the_thinking_levels_of_the_model_and_wraps_round() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([key(KeyCode::Down), enter(), Wait(100)]);
    steps.extend([shift_tab(), Shot("low")]);
    steps.extend([shift_tab(), Shot("high")]);
    steps.extend([shift_tab(), Shot("off")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(staged(pictures.of("low")), Some("fake/fake-2 (low)"));
    assert_eq!(staged(pictures.of("high")), Some("fake/fake-2 (high)"));
    assert_eq!(staged(pictures.of("off")), Some("fake/fake-2 (off)"));
}

#[tokio::test]
async fn a_model_with_no_levels_to_choose_among_has_none_to_cycle() {
    let mut harness = Harness::new().await;
    let mut steps = vec![shift_tab(), Shot("none")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("none")
            .contains("Fake 1 has no thinking levels to cycle through"),
        "{}",
        pictures.of("none")
    );
}

#[tokio::test]
async fn the_keys_follow_the_keymap() {
    let mut harness = marked(&["fake/fake-1", "fake/fake-2"]).await;
    let keybinds =
        "[app]\ncycle_model_next = \"alt+n\"\nopen_thinking = \"alt+t\"\nopen_models = []\n";
    let mut steps = vec![
        ctrl('p'),
        ctrl('l'),
        Shot("the old keys do nothing"),
        alt('n'),
        Shot("rebound"),
        alt('t'),
        Shot("thinking"),
        key(KeyCode::Esc),
    ];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, keyed(keybinds), steps, silent).await;

    let idle = pictures.of("the old keys do nothing");
    assert!(!footer(idle).contains("next:"), "{idle}");
    assert!(!idle.contains("Model  2 of 2"), "{idle}");
    assert_eq!(staged(pictures.of("rebound")), Some("fake/fake-2 (off)"));
    assert!(pictures.of("thinking").contains("Thinking level"));
}
