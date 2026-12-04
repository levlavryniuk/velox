//! Pasting images into the draft: Ctrl+V reads the clipboard, the draft holds an `[image N]` token
//! for each, and what is sent, amended and kept across a restart carries the images with it.

#![cfg(test)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use velox_protocol::{Image, Message, TextWithImages};
use velox_terminal_ui::{Keymap, Options};
use velox_test_fakes::{FakeProviderHandle, Harness};

use common::{
    Read, Shot, Step, Type, Wait, clipboard, command, ctrl, enter, key, options, play, quit, silent,
};

/// A read that finds the image whose PNG is the one byte `byte`.
fn found(byte: u8) -> Read {
    Read {
        image: Some(byte),
        hangs: false,
    }
}

const NOTHING: Read = Read {
    image: None,
    hangs: false,
};

const HANGS: Read = Read {
    image: None,
    hangs: true,
};

fn image(byte: u8) -> Image {
    Image { data: vec![byte] }
}

/// Options for a session whose clipboard answers `reads`.
fn pasting(reads: impl IntoIterator<Item = Read>) -> Options {
    Options {
        clipboard: clipboard(reads),
        ..options()
    }
}

/// Ctrl+V, and long enough for the clipboard to answer.
fn paste() -> Vec<Step> {
    vec![ctrl('v'), Wait(150)]
}

/// Answers every request with "ok", until none comes for a while.
async fn answer_all(provider: &mut FakeProviderHandle) {
    while let Ok(Some(request)) =
        tokio::time::timeout(Duration::from_secs(2), provider.next_request()).await
    {
        request.text("ok");
        request.finish();
    }
}

#[tokio::test]
async fn ctrl_v_puts_a_numbered_token_at_the_cursor() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("ab"), key(KeyCode::Left)];
    steps.extend(paste());
    steps.extend(paste());
    steps.push(Shot("pasted"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, pasting([found(1), found(2)]), steps, silent).await;

    assert!(
        pictures.of("pasted").contains(" a[image 1][image 2]b"),
        "{}",
        pictures.of("pasted")
    );
}

#[tokio::test]
async fn an_empty_or_hung_clipboard_changes_nothing_and_typing_goes_on() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("hello")];
    steps.extend(paste());
    steps.push(Shot("empty"));
    steps.extend([ctrl('v'), Type(" there"), Shot("while it hangs")]);
    steps.extend([Wait(2_300), Shot("given up")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, pasting([NOTHING, HANGS]), steps, silent).await;

    for shot in ["empty", "while it hangs", "given up"] {
        let picture = pictures.of(shot);
        assert!(!picture.contains("[image"), "{shot}: {picture}");
        assert!(
            !picture.to_lowercase().contains("clipboard"),
            "{shot}: {picture}"
        );
    }
    assert!(pictures.of("empty").contains(" hello"));
    assert!(pictures.of("while it hangs").contains(" hello there"));
    assert!(pictures.of("given up").contains(" hello there"));
}

#[tokio::test]
async fn only_images_whose_token_is_left_are_sent_each_right_after_it() {
    let mut harness = Harness::new().await;
    let mut steps = paste();
    steps.extend(paste());
    steps.extend([key(KeyCode::Home)]);
    steps.extend(std::iter::repeat_with(|| key(KeyCode::Delete)).take("[image 1]".len()));
    steps.extend([
        key(KeyCode::End),
        Type(" and [image 5]"),
        enter(),
        Wait(300),
    ]);
    steps.extend(quit());

    play(
        &mut harness,
        pasting([found(11), found(22)]),
        steps,
        answer_all,
    )
    .await;

    let sent = TextWithImages::new("[image 2] and [image 5]").with_image(2, image(22));
    let requests = harness.provider.recorded().await;
    assert_eq!(requests.last().unwrap().messages, [Message::user(sent)]);
}

#[tokio::test]
async fn a_steer_carries_its_image_to_the_next_request() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("go"), enter(), Wait(200)];
    steps.extend(paste());
    steps.extend([Type(" now"), enter(), Wait(1_500)]);
    steps.extend(quit());
    let script = async |provider: &mut FakeProviderHandle| {
        let first = provider.next_request().await.unwrap();
        first.text("working");
        tokio::time::sleep(Duration::from_millis(500)).await;
        first.finish();
        let second = provider.next_request().await.unwrap();
        second.text("ok");
        second.finish();
    };

    play(&mut harness, pasting([found(7)]), steps, script).await;

    let requests = harness.provider.recorded().await;
    let steer = TextWithImages::new("[image 1] now").with_image(1, image(7));
    assert_eq!(
        requests.last().unwrap().messages.last(),
        Some(&Message::user(steer))
    );
}

#[tokio::test]
async fn amending_brings_the_images_back_and_a_new_paste_continues_the_numbers() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("look at ")];
    steps.extend(paste());
    steps.extend([enter(), Wait(300)]);
    steps.extend(command("/amend"));
    steps.extend([enter(), Shot("amending"), Type(" and ")]);
    steps.extend(paste());
    steps.extend([enter(), Wait(300)]);
    steps.extend(quit());

    let (_, pictures) = play(
        &mut harness,
        pasting([found(1), found(2)]),
        steps,
        answer_all,
    )
    .await;

    assert!(
        pictures.of("amending").contains(" look at [image 1]"),
        "{}",
        pictures.of("amending")
    );
    let amended = TextWithImages::new("look at [image 1] and [image 2]")
        .with_image(1, image(1))
        .with_image(2, image(2));
    let requests = harness.provider.recorded().await;
    assert_eq!(requests.last().unwrap().messages, [Message::user(amended)]);
}

#[tokio::test]
async fn the_draft_keeps_its_images_across_a_restart_in_a_private_json_file() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("keep ")];
    steps.extend(paste());
    steps.extend([Wait(600)]);
    steps.extend(quit());
    play(&mut harness, pasting([found(9)]), steps, silent).await;

    let file = harness
        .core()
        .session_path()
        .await
        .unwrap()
        .with_extension("draft");
    let stored: TextWithImages = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(stored.text, "keep [image 1]");
    assert_eq!(stored.images.get(&1), Some(&image(9)));
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let mut harness = harness.resumed().await;
    let mut steps = vec![Wait(200), Shot("restored"), enter(), Wait(300)];
    steps.extend(quit());
    let (_, pictures) = play(&mut harness, options(), steps, answer_all).await;

    assert!(pictures.of("restored").contains(" keep [image 1]"));
    let sent = TextWithImages::new("keep [image 1]").with_image(1, image(9));
    let requests = harness.provider.recorded().await;
    assert_eq!(requests.last().unwrap().messages, [Message::user(sent)]);
}

#[tokio::test]
async fn the_action_can_be_rebound_and_dialogs_ignore_it() {
    let keymap = Keymap::parse(
        "[draft]\nattach_image = \"alt+v\"\n",
        Path::new("keybinds.toml"),
    );
    let rebound = Options {
        keymap: keymap.unwrap(),
        clipboard: clipboard([found(1), found(2)]),
        ..options()
    };
    let alt_v = Step::Input(Event::Key(KeyEvent::new(
        KeyCode::Char('v'),
        KeyModifiers::ALT,
    )));
    let mut harness = Harness::new().await;
    let mut steps = paste();
    steps.push(Shot("old key"));
    steps.extend([alt_v, Wait(150), Shot("new key")]);
    steps.extend(command("/model"));
    steps.extend([
        ctrl('v'),
        Wait(150),
        key(KeyCode::Esc),
        Shot("after the dialog"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, rebound, steps, silent).await;

    assert!(!pictures.of("old key").contains("[image"));
    assert!(pictures.of("new key").contains(" [image 1]"));
    assert!(!pictures.of("after the dialog").contains("[image 2]"));
}
