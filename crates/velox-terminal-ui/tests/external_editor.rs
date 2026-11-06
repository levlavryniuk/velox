//! The draft in the user's own editor: Ctrl+E opens it, and what comes back is the draft, unsent.
//! The editors are small shell scripts, named by the environment the way a user would.

#![cfg(test)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::KeyCode;
use tempfile::TempDir;
use velox_terminal_ui::{EditorEnv, Options};
use velox_test_fakes::{FakeProviderHandle, Harness};

use common::{
    Pictures, Shot, Step, Type, Wait, command, ctrl, enter, key, options, play, quit, silent,
};

/// How long to give a fake editor to start, run and hand the terminal back, which a busy machine
/// stretches: macOS looks at a script the first time it runs.
const EDITING: u64 = 3_000;

/// A paste long enough to be shown as a marker.
const TWELVE_LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12";

/// A directory for the fake editors to live and leave their records in; it is also the session's
/// working directory.
struct Workshop {
    dir: TempDir,
}

impl Workshop {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// An executable shell script with `body`, which is run with the draft's path as its last
    /// argument. Its path.
    fn editor(&self, name: &str, body: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// What the editor `body` writes into the draft's file, then exits successfully.
    fn writing(&self, content: &str) -> PathBuf {
        self.editor(
            &format!("writes {content}"),
            &format!("printf '{content}' > \"$1\""),
        )
    }

    /// Options for a session in this directory whose `$VISUAL` is `visual`.
    fn session(&self, visual: impl AsRef<str>) -> Options {
        Options {
            cwd: self.dir.path().to_owned(),
            editor: EditorEnv {
                visual: Some(visual.as_ref().to_owned()),
                editor: None,
            },
            ..options()
        }
    }

    fn uses(&self, editor: &Path) -> Options {
        self.session(quoted(editor))
    }

    /// The first line of the record `name`, which an editor made.
    fn recorded(&self, name: &str) -> String {
        fs::read_to_string(self.path(name))
            .unwrap()
            .trim()
            .to_owned()
    }
}

/// Plays `steps` against a model that is never asked anything.
async fn playing(options: Options, steps: Vec<Step>) -> Pictures {
    let mut harness = Harness::new().await;
    play(&mut harness, options, steps, silent).await.1
}

/// Whether `text` is a row of the draft: the text and its padding, where scrollback has a marker.
fn in_the_draft(picture: &str, text: &str) -> bool {
    picture.lines().any(|row| row == format!(" {text}"))
}

/// `picture` with its runs of white space made single spaces, so a notice that wrapped is one
/// piece of text.
fn flat(picture: &str) -> String {
    picture.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `path` as one word of a command.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.display())
}

fn ctrl_e() -> Step {
    ctrl('e')
}

/// Opens the editor on the draft, and takes a picture of what is left.
fn edit(typed: &'static str, shot: &'static str) -> Vec<Step> {
    let mut steps = vec![Type(typed), ctrl_e(), Wait(EDITING), Shot(shot)];
    steps.extend(quit());
    steps
}

#[tokio::test]
async fn the_edited_text_is_the_draft_and_is_not_sent() {
    let shop = Workshop::new();
    let editor = shop.writing("rewritten");

    let pictures = playing(shop.uses(&editor), edit("original", "edited")).await;

    let edited = pictures.of("edited");
    assert!(in_the_draft(edited, "rewritten"), "{edited}");
    assert!(
        !edited.contains("> rewritten") && !edited.contains("original"),
        "{edited}"
    );
}

#[tokio::test]
async fn the_cursor_is_at_the_end_of_what_came_back() {
    let shop = Workshop::new();
    let editor = shop.writing("one two");
    let mut steps = vec![Type("x"), ctrl_e(), Wait(EDITING), Type("!"), Shot("typed")];
    steps.extend(quit());

    let pictures = playing(shop.uses(&editor), steps).await;

    assert!(
        in_the_draft(pictures.of("typed"), "one two!"),
        "{}",
        pictures.of("typed")
    );
}

#[tokio::test]
async fn an_unchanged_file_leaves_the_draft_exactly_as_it_was() {
    let shop = Workshop::new();
    let editor = shop.editor("idle", "true");
    let mut steps = vec![
        Type("abc"),
        key(KeyCode::Home),
        ctrl_e(),
        Wait(EDITING),
        Type("X"),
        Shot("typed"),
    ];
    steps.extend(quit());

    let pictures = playing(shop.uses(&editor), steps).await;

    assert!(
        in_the_draft(pictures.of("typed"), "Xabc"),
        "{}",
        pictures.of("typed")
    );
}

#[tokio::test]
async fn a_large_paste_is_exported_whole_and_comes_back_as_a_marker_when_unchanged() {
    let shop = Workshop::new();
    let copy = shop.path("exported");
    let editor = shop.editor("copies", &format!("cp \"$1\" '{}'", copy.display()));
    let mut steps = vec![Type(TWELVE_LINES), ctrl_e(), Wait(EDITING), Shot("after")];
    steps.extend(quit());

    let pictures = playing(shop.uses(&editor), steps).await;

    let exported = fs::read_to_string(copy).unwrap();
    assert_eq!(exported, TWELVE_LINES.trim_end());
    assert!(
        pictures.of("after").contains("[paste #1 +12 lines]"),
        "{}",
        pictures.of("after")
    );
}

#[tokio::test]
async fn the_editor_is_run_with_the_draft_as_its_one_last_argument() {
    let shop = Workshop::new();
    let editor = shop.editor(
        "recording editor",
        &format!(
            "printf '%s\\n' \"$@\" > '{}'; pwd >> '{}'",
            shop.path("argv").display(),
            shop.path("argv").display()
        ),
    );
    let visual = format!("'{}' --wait --name 'a b'", editor.display());

    playing(shop.session(visual), edit("x", "after")).await;

    let argv = shop.recorded("argv");
    let lines: Vec<&str> = argv.lines().collect();
    assert_eq!(lines[..3], ["--wait", "--name", "a b"]);
    assert!(lines[3].ends_with("/draft.md"), "{argv}");
    let cwd = fs::canonicalize(shop.dir.path()).unwrap();
    assert_eq!(fs::canonicalize(lines[4]).unwrap(), cwd);
}

#[tokio::test]
async fn no_shell_is_involved_in_running_the_editor() {
    let shop = Workshop::new();
    let editor = shop.editor(
        "args",
        &format!("printf '%s\\n' \"$@\" > '{}'", shop.path("argv").display()),
    );
    let visual = format!("{} '$HOME' ';' 'touch pwned'", editor.display());

    playing(shop.session(visual), edit("x", "after")).await;

    let argv = shop.recorded("argv");
    assert!(argv.starts_with("$HOME\n;\ntouch pwned\n"), "{argv}");
    assert!(!shop.path("pwned").exists());
}

#[tokio::test]
async fn visual_is_used_before_editor_and_a_blank_one_falls_through() {
    let shop = Workshop::new();
    let visual = shop.writing("from visual");
    let editor = shop.writing("from editor");
    let both = Options {
        editor: EditorEnv {
            visual: Some(quoted(&visual)),
            editor: Some(quoted(&editor)),
        },
        ..shop.session("")
    };
    let blank_visual = Options {
        editor: EditorEnv {
            visual: Some("  ".to_owned()),
            editor: Some(quoted(&editor)),
        },
        ..shop.session("")
    };

    let first = playing(both, edit("x", "after")).await;
    let second = playing(blank_visual, edit("x", "after")).await;

    assert!(in_the_draft(first.of("after"), "from visual"));
    assert!(in_the_draft(second.of("after"), "from editor"));
}

#[tokio::test]
async fn with_no_editor_in_the_environment_the_user_is_told_and_the_draft_stays() {
    let shop = Workshop::new();
    let options = Options {
        editor: EditorEnv::default(),
        ..shop.session("")
    };

    let pictures = playing(options, edit("keep me", "after")).await;

    let after = flat(pictures.of("after"));
    assert!(
        after.contains("neither $VISUAL nor $EDITOR is set"),
        "{after}"
    );
    assert!(in_the_draft(pictures.of("after"), "keep me"));
}

#[tokio::test]
async fn an_editor_that_cannot_be_started_is_reported_and_none_is_tried_instead() {
    let shop = Workshop::new();
    let options = Options {
        editor: EditorEnv {
            visual: Some("/no/such/editor".to_owned()),
            editor: Some(quoted(&shop.writing("fallback"))),
        },
        ..shop.session("")
    };

    let pictures = playing(options, edit("keep me", "after")).await;

    let after = flat(pictures.of("after"));
    assert!(
        after.contains("Cannot run the editor `/no/such/editor`"),
        "{after}"
    );
    assert!(in_the_draft(pictures.of("after"), "keep me"));
}

#[tokio::test]
async fn an_editor_that_fails_after_saving_keeps_the_draft_and_the_saved_file() {
    let shop = Workshop::new();
    let editor = shop.editor(
        "cq",
        &format!(
            "printf 'saved' > \"$1\"; echo \"$1\" > '{}'; exit 1",
            shop.path("where").display()
        ),
    );

    let pictures = playing(shop.uses(&editor), edit("original", "after")).await;

    let after = pictures.of("after");
    assert!(in_the_draft(after, "original"), "{after}");
    let saved = shop.recorded("where");
    assert!(flat(after).contains("ended with exit status: 1"), "{after}");
    assert!(flat(after).contains("Your edits are kept in"), "{after}");
    assert_eq!(fs::read_to_string(&saved).unwrap(), "saved");
    fs::remove_dir_all(Path::new(&saved).parent().unwrap()).unwrap();
}

#[tokio::test]
async fn an_editor_that_fails_having_saved_nothing_leaves_nothing_behind() {
    let shop = Workshop::new();
    let editor = shop.editor(
        "cq",
        &format!("echo \"$1\" > '{}'; exit 1", shop.path("where").display()),
    );

    let pictures = playing(shop.uses(&editor), edit("original", "after")).await;

    assert!(in_the_draft(pictures.of("after"), "original"));
    assert!(!flat(pictures.of("after")).contains("kept in"));
    assert!(!Path::new(&shop.recorded("where")).exists());
}

#[tokio::test]
async fn a_deleted_file_keeps_the_draft() {
    let shop = Workshop::new();
    let editor = shop.editor("rm", "rm \"$1\"");

    let pictures = playing(shop.uses(&editor), edit("original", "after")).await;

    let after = pictures.of("after");
    assert!(in_the_draft(after, "original"), "{after}");
    assert!(flat(after).contains("could not be read"), "{after}");
}

#[tokio::test]
async fn text_that_is_not_utf8_keeps_the_draft_and_the_file() {
    let shop = Workshop::new();
    let editor = shop.editor(
        "latin1",
        &format!(
            "printf 'caf\\351' > \"$1\"; echo \"$1\" > '{}'",
            shop.path("where").display()
        ),
    );

    let pictures = playing(shop.uses(&editor), edit("original", "after")).await;

    let after = pictures.of("after");
    assert!(in_the_draft(after, "original"), "{after}");
    assert!(flat(after).contains("is not valid UTF-8"), "{after}");
    let kept = shop.recorded("where");
    assert!(Path::new(&kept).exists());
    fs::remove_dir_all(Path::new(&kept).parent().unwrap()).unwrap();
}

#[tokio::test]
async fn a_terminal_control_sequence_is_not_let_into_the_draft() {
    let shop = Workshop::new();
    let editor = shop.editor(
        "escape",
        &format!(
            "printf 'a\\033[2Jb' > \"$1\"; echo \"$1\" > '{}'",
            shop.path("where").display()
        ),
    );

    let pictures = playing(shop.uses(&editor), edit("original", "after")).await;

    let after = pictures.of("after");
    assert!(in_the_draft(after, "original"), "{after}");
    assert!(
        flat(after).contains("holds a control character (U+001B)"),
        "{after}"
    );
    fs::remove_dir_all(Path::new(&shop.recorded("where")).parent().unwrap()).unwrap();
}

#[tokio::test]
async fn a_saved_empty_file_clears_the_draft() {
    let shop = Workshop::new();
    let editor = shop.writing("");

    let pictures = playing(shop.uses(&editor), edit("original", "after")).await;

    assert!(
        !pictures.of("after").contains("original"),
        "{}",
        pictures.of("after")
    );
}

#[tokio::test]
async fn the_file_is_private_and_goes_when_the_draft_is_back() {
    let shop = Workshop::new();
    let editor = shop.editor(
        "ls",
        &format!(
            "ls -ld \"$(dirname \"$1\")\" \"$1\" | cut -c1-10 > '{}'; dirname \"$1\" >> '{}'",
            shop.path("modes").display(),
            shop.path("modes").display()
        ),
    );

    playing(shop.uses(&editor), edit("x", "after")).await;

    let modes = shop.recorded("modes");
    let lines: Vec<&str> = modes.lines().collect();
    assert_eq!(lines[..2], ["drwx------", "-rw-------"]);
    assert!(
        !Path::new(lines[2]).exists(),
        "{} was not removed",
        lines[2]
    );
}

#[tokio::test]
async fn editing_sends_nothing_and_leaves_the_history_and_amending_as_they_were() {
    let shop = Workshop::new();
    let editor = shop.writing("amended text");
    let mut steps = command("first question");
    steps.extend([
        key(KeyCode::Esc),
        key(KeyCode::Esc),
        enter(),
        Wait(100),
        ctrl_e(),
        Wait(EDITING),
        Shot("edited"),
        key(KeyCode::Esc),
        Shot("left"),
        key(KeyCode::Up),
        Shot("recalled"),
    ]);
    steps.extend(quit());

    let mut harness = Harness::new().await;
    let (_, pictures) = play(&mut harness, shop.uses(&editor), steps, answer_ok).await;

    assert!(
        in_the_draft(pictures.of("edited"), "amended text"),
        "{}",
        pictures.of("edited")
    );
    assert!(
        !pictures.of("left").contains("amended text"),
        "{}",
        pictures.of("left")
    );
    assert!(
        in_the_draft(pictures.of("recalled"), "first question"),
        "{}",
        pictures.of("recalled")
    );
}

#[tokio::test]
async fn a_visible_completion_that_does_not_want_the_key_lets_the_editor_open() {
    let shop = Workshop::new();
    let editor = shop.writing("edited");
    let mut steps = vec![
        Type("/mo"),
        Shot("completing"),
        ctrl_e(),
        Wait(EDITING),
        Shot("after"),
    ];
    steps.extend(quit());

    let pictures = playing(shop.uses(&editor), steps).await;

    assert!(
        pictures.of("completing").contains("/model"),
        "{}",
        pictures.of("completing")
    );
    assert!(
        in_the_draft(pictures.of("after"), "edited"),
        "{}",
        pictures.of("after")
    );
}

#[tokio::test]
async fn a_completion_that_takes_the_key_keeps_the_editor_closed() {
    let shop = Workshop::new();
    let editor = shop.writing("edited");
    let options = Options {
        keymap: velox_terminal_ui::Keymap::parse(
            "[completion]\naccept = \"ctrl+e\"\n",
            Path::new("keybinds.toml"),
        )
        .unwrap(),
        ..shop.uses(&editor)
    };
    let mut steps = vec![Type("/mo"), ctrl_e(), Wait(EDITING), Shot("after")];
    steps.extend(quit());

    let pictures = playing(options, steps).await;

    assert!(
        !pictures.of("after").contains("edited"),
        "{}",
        pictures.of("after")
    );
}

#[tokio::test]
async fn the_conversation_is_replayed_once_after_the_editor() {
    let shop = Workshop::new();
    let editor = shop.writing("next");
    let mut harness = Harness::new().await;
    let mut steps = command("hello");
    steps.extend([Type("draft"), ctrl_e(), Wait(EDITING), Shot("after")]);
    steps.extend(quit());

    let (terminal, pictures) = play(&mut harness, shop.uses(&editor), steps, answer_ok).await;

    let transcript = terminal.transcript();
    assert_eq!(transcript.matches("> hello").count(), 1, "{transcript}");
    assert_eq!(transcript.matches("fine").count(), 1, "{transcript}");
    assert!(in_the_draft(pictures.of("after"), "next"));
}

/// Answers the first request with "fine".
async fn answer_ok(provider: &mut FakeProviderHandle) {
    while let Ok(Some(request)) =
        tokio::time::timeout(Duration::from_secs(2), provider.next_request()).await
    {
        request.text("fine");
        request.finish();
    }
}
