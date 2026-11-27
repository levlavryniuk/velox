//! `/theme`: the picker, and what choosing a theme does to the theme file, the screen and the
//! terminal's background, against a real Core and a virtual terminal.

#![cfg(test)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::KeyCode;
use tempfile::TempDir;
use velox_terminal_ui::{Options, Theme};
use velox_test_fakes::{Emulator, FakeProviderHandle, Harness, Paint};

use common::{
    SIZE, Shot, Type, Wait, command, enter, key, options, play, play_asking_on, quit, silent,
};

/// A theme file in a directory of its own.
struct ThemeFile {
    dir: TempDir,
    path: PathBuf,
}

impl ThemeFile {
    /// A directory with a theme file holding `source`, or none when it is `None`.
    fn holding(source: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        if let Some(source) = source {
            fs::write(&path, source).unwrap();
        }
        Self { dir, path }
    }

    /// The options of a session that started with what the file holds.
    fn options(&self) -> Options {
        let source = fs::read_to_string(&self.path).unwrap_or_default();
        Options {
            theme: Theme::parse(&source, &self.path, Some("truecolor")).unwrap(),
            theme_path: Some(self.path.clone()),
            ..options()
        }
    }

    fn text(&self) -> Option<String> {
        fs::read_to_string(&self.path).ok()
    }
}

const MOCHA_ACCENT: Paint = Paint::Rgb(0xcb, 0xa6, 0xf7);
const LATTE_ACCENT: Paint = Paint::Rgb(0x88, 0x39, 0xef);
const LATTE_TEXT: Paint = Paint::Rgb(0x4c, 0x4f, 0x69);

/// What sets the terminal's background to `rgb`, as the terminal is told.
fn set(rgb: &str) -> String {
    format!("\x1b]11;rgb:{rgb}\x1b\\")
}

const MOCHA_BACKGROUND: &str = "1e1e/1e1e/2e2e";
const LATTE_BACKGROUND: &str = "efef/f1f1/f5f5";

/// How often `written` sets or resets the terminal's background.
fn background_changes(written: &str) -> usize {
    written.matches("\x1b]11;rgb:").count() + written.matches("\x1b]111\x1b\\").count()
}

/// The foreground colour of the text that begins with `text` on the screen.
fn colour_of(terminal: &Emulator, text: &str) -> Paint {
    let (row, column) = terminal
        .find(text)
        .unwrap_or_else(|| panic!("`{text}` is not on the screen:\n{}", terminal.transcript()));
    terminal.colours(row, column).unwrap().0
}

/// The terminal does not say its background, and is waited for this long.
const WAIT: Option<Duration> = Some(Duration::from_millis(50));

/// Answers every request with "ok".
async fn answer_all(provider: &mut FakeProviderHandle) {
    while let Ok(Some(request)) =
        tokio::time::timeout(Duration::from_secs(3), provider.next_request()).await
    {
        request.text("ok");
        request.finish();
    }
}

/// When, while a scenario waits with the picker open, the file is changed behind its back.
const EDIT_AFTER: Duration = Duration::from_millis(400);

/// A script that changes the theme file to `source` while the picker is open, as the user's
/// editor would, and answers every request with "ok".
fn edit_then_answer_all<'a>(
    file: &'a ThemeFile,
    source: &'a str,
) -> impl AsyncFnOnce(&mut FakeProviderHandle) + 'a {
    async move |provider| {
        tokio::time::sleep(EDIT_AFTER).await;
        fs::write(&file.path, source).unwrap();
        answer_all(provider).await;
    }
}

/// A model that streams for a while, then is done.
async fn streams_for_a_while(provider: &mut FakeProviderHandle) {
    let first = provider.next_request().await.unwrap();
    first.text("working on it");
    tokio::time::sleep(Duration::from_millis(1800)).await;
    first.finish();
}

#[tokio::test]
async fn the_picker_lists_the_themes_with_the_one_in_use_selected() {
    let file = ThemeFile::holding(None);
    let mut steps = command("/theme");
    steps.push(Shot("picker"));
    steps.extend([key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut Harness::new().await, file.options(), steps, silent).await;

    insta::assert_snapshot!("the_theme_picker", pictures.of("picker"));
}

#[tokio::test]
async fn the_picker_shows_a_theme_as_the_users_overrides_make_it_and_labels_what_is_the_terminals()
{
    let file = ThemeFile::holding(Some(
        "extends = \"gruvbox-light\"\n[colors]\nbackground = \"default\"\nsurface = \"default\"\n",
    ));
    let mut steps = command("/theme");
    steps.push(Shot("picker"));
    steps.extend([key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut Harness::new().await, file.options(), steps, silent).await;

    insta::assert_snapshot!(
        "the_theme_picker_with_the_terminals_own_colours",
        pictures.of("picker")
    );
}

/// `text` as it is written to the terminal in the true colour `rgb`, with `behind` behind it.
fn painted(rgb: (u8, u8, u8), behind: Option<(u8, u8, u8)>, text: &str) -> String {
    let (red, green, blue) = rgb;
    let behind = behind.map_or_else(String::new, |(red, green, blue)| {
        format!(";48;2;{red};{green};{blue}")
    });
    format!("\x1b[38;2;{red};{green};{blue}{behind}m{text}\x1b[0m")
}

#[tokio::test]
async fn the_swatches_and_the_sample_are_drawn_in_the_colours_of_the_theme_they_show() {
    let file = ThemeFile::holding(Some("[colors]\nwarning = \"#123456\"\n"));
    let mut steps = command("/theme");
    steps.extend([key(KeyCode::Esc)]);
    steps.extend(quit());

    let (terminal, _) = play(&mut Harness::new().await, file.options(), steps, silent).await;

    // Mocha is selected, with the user's warning in place of its own.
    let swatches = [
        (0x1e, 0x1e, 0x2e),
        (0x31, 0x32, 0x44),
        (0xcd, 0xd6, 0xf4),
        (0xcb, 0xa6, 0xf7),
        (0xa6, 0xe3, 0xa1),
        (0x12, 0x34, 0x56),
        (0xf3, 0x8b, 0xa8),
    ];
    let row: String = swatches
        .iter()
        .map(|rgb| painted(*rgb, None, "██"))
        .collect();
    let written = terminal.written();
    assert!(
        written.contains(&row),
        "the swatches of the row: {written:?}"
    );
    let text_on_the_surface = painted((0xcd, 0xd6, 0xf4), Some((0x31, 0x32, 0x44)), "Text     ");
    assert!(
        written.contains(&text_on_the_surface),
        "the sample: {written:?}"
    );
}

#[tokio::test]
async fn moving_the_cursor_applies_nothing_and_cancelling_changes_neither_the_file_nor_the_theme() {
    let file = ThemeFile::holding(None);
    let mut steps = command("/theme");
    steps.extend([
        key(KeyCode::Down),
        key(KeyCode::Down),
        Wait(50),
        Shot("browsing"),
    ]);
    steps.extend([key(KeyCode::Esc), Wait(50)]);
    steps.extend(command("go"));
    steps.extend(quit());

    let (terminal, pictures) = play_asking_on(
        SIZE,
        &mut Harness::new().await,
        file.options(),
        WAIT,
        steps,
        answer_all,
    )
    .await;

    assert!(
        pictures.of("browsing").contains("▸ Dracula"),
        "{}",
        pictures.of("browsing")
    );
    assert_eq!(file.text(), None, "the file was not even created");
    assert_eq!(colour_of(&terminal, "> go"), MOCHA_ACCENT);
    assert_eq!(
        background_changes(&terminal.written()),
        2,
        "set once for the theme in use and given back at exit"
    );
}

#[tokio::test]
async fn choosing_saves_the_theme_and_draws_the_whole_conversation_in_it() {
    let file = ThemeFile::holding(Some("# my colours\n[colors]\nborder = 238 # quiet\n"));
    let mut steps = command("first");
    steps.extend(command("/theme"));
    steps.extend([Type("latte"), enter(), Wait(150)]);
    steps.extend(command("second"));
    steps.extend(quit());

    let (terminal, _) = play_asking_on(
        SIZE,
        &mut Harness::new().await,
        file.options(),
        WAIT,
        steps,
        answer_all,
    )
    .await;

    assert_eq!(
        file.text().unwrap(),
        "extends = \"catppuccin-latte\"\n# my colours\n[colors]\nborder = 238 # quiet\n"
    );
    assert_eq!(
        colour_of(&terminal, "> first"),
        LATTE_ACCENT,
        "what was said before changes with the theme"
    );
    assert_eq!(colour_of(&terminal, "> second"), LATTE_ACCENT);
    let shown = terminal.transcript();
    assert!(shown.contains("Theme: Catppuccin Latte"), "{shown}");
    let written = terminal.written();
    assert!(
        !written.contains("\x1b[3J"),
        "scrollback is not wiped: {written:?}"
    );
    assert!(written.contains(&set(MOCHA_BACKGROUND)));
    assert!(
        written.contains(&set(LATTE_BACKGROUND)),
        "the terminal takes the new background"
    );
}

#[tokio::test]
async fn a_theme_chosen_while_the_agent_works_applies_at_once_and_the_run_goes_on() {
    let file = ThemeFile::holding(None);
    let mut steps = command("go");
    steps.extend(command("/theme"));
    steps.extend([Type("latte"), enter(), Wait(150), Shot("during")]);
    steps.extend([Wait(2200)]);
    steps.extend(quit());

    let (terminal, pictures) = play_asking_on(
        SIZE,
        &mut Harness::new().await,
        file.options(),
        WAIT,
        steps,
        streams_for_a_while,
    )
    .await;

    assert!(
        pictures.of("during").contains("working on it"),
        "{}",
        pictures.of("during")
    );
    assert!(file.text().unwrap().contains("catppuccin-latte"));
    assert_eq!(
        colour_of(&terminal, "working on it"),
        LATTE_TEXT,
        "the answer, finished after the change, is drawn in the new theme"
    );
}

#[tokio::test]
async fn a_file_that_is_not_valid_any_more_is_reported_with_its_place_and_nothing_changes() {
    let broken = "[colors]\naccent = \"#12\"\n";
    let file = ThemeFile::holding(None);
    let mut steps = command("/theme");
    steps.extend([Wait(600), Type("latte"), enter(), Wait(150), Shot("failed")]);
    steps.extend(command("go"));
    steps.extend(quit());

    let (terminal, pictures) = play_asking_on(
        SIZE,
        &mut Harness::new().await,
        file.options(),
        WAIT,
        steps,
        edit_then_answer_all(&file, broken),
    )
    .await;

    let run_together: String = pictures.of("failed").split_whitespace().collect();
    for expected in [
        "thethemewasnotsaved",
        "theme.toml:2:10:`accent`:`#12`isnotacolour",
    ] {
        assert!(
            run_together.contains(expected),
            "{expected}: {}",
            pictures.of("failed")
        );
    }
    assert_eq!(
        file.text().unwrap(),
        broken,
        "the user's file is left alone"
    );
    assert_eq!(colour_of(&terminal, "> go"), MOCHA_ACCENT);
    assert_eq!(background_changes(&terminal.written()), 2);
}

#[tokio::test]
async fn overrides_the_user_added_while_choosing_are_the_ones_applied() {
    let file = ThemeFile::holding(Some("[colors]\naccent = \"#ff0000\"\n"));
    let mut steps = command("/theme");
    steps.extend([Wait(600), Type("latte"), enter(), Wait(150)]);
    steps.extend(command("go"));
    steps.extend(quit());

    let (terminal, _) = play_asking_on(
        SIZE,
        &mut Harness::new().await,
        file.options(),
        WAIT,
        steps,
        edit_then_answer_all(&file, "[colors]\naccent = \"#00ff00\" # greener\n"),
    )
    .await;

    assert_eq!(
        file.text().unwrap(),
        "extends = \"catppuccin-latte\"\n[colors]\naccent = \"#00ff00\" # greener\n"
    );
    assert_eq!(colour_of(&terminal, "> go"), Paint::Rgb(0, 255, 0));
}

#[tokio::test]
async fn a_file_that_cannot_be_written_is_reported_and_nothing_changes() {
    let source = "extends = \"catppuccin-mocha\"\n";
    let file = ThemeFile::holding(Some(source));
    let directory = file.dir.path().to_owned();
    let mut steps = command("/theme");
    steps.extend([Wait(600), Type("latte"), enter(), Wait(150), Shot("failed")]);
    steps.extend(command("go"));
    steps.extend(quit());

    let (terminal, pictures) = play_asking_on(
        SIZE,
        &mut Harness::new().await,
        file.options(),
        WAIT,
        steps,
        async |provider| {
            tokio::time::sleep(EDIT_AFTER).await;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o500)).unwrap();
            answer_all(provider).await;
        },
    )
    .await;

    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        pictures.of("failed").contains("could not write"),
        "{}",
        pictures.of("failed")
    );
    assert_eq!(file.text().unwrap(), source);
    assert_eq!(colour_of(&terminal, "> go"), MOCHA_ACCENT);
}

#[tokio::test]
async fn without_anywhere_to_save_the_choice_the_picker_does_not_open() {
    let mut steps = command("/theme");
    steps.push(Shot("refused"));
    steps.extend(quit());

    let (_, pictures) = play(&mut Harness::new().await, options(), steps, silent).await;

    let run_together: String = pictures.of("refused").split_whitespace().collect();
    assert!(
        run_together.contains("thereisnothemefiletosaveachoicein"),
        "{}",
        pictures.of("refused")
    );
    assert!(!pictures.of("refused").contains("Catppuccin"));
}
