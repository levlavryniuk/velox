//! The conversation scrolls in a viewport of its own above an editor that stays where it is,
//! and the mouse selects in it, since the terminal's own scrollback and selection are not there.

#![cfg(test)]

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use velox_test_fakes::{FakeProviderHandle, Harness};

use common::{Shot, Step, Type, Wait, command, ctrl, options, play, quit, silent};

/// Forty paragraphs: far more than a screen.
fn forty_lines() -> String {
    (1..=40)
        .map(|n| format!("line {n:02}"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Answers the first message with forty lines and every one after with "second answer".
async fn long_then_short(provider: &mut FakeProviderHandle) {
    let first = provider.next_request().await.unwrap();
    first.text(&forty_lines());
    first.finish();
    while let Ok(Some(request)) =
        tokio::time::timeout(std::time::Duration::from_secs(2), provider.next_request()).await
    {
        request.text("second answer");
        request.finish();
    }
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Step {
    Step::Input(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }))
}

/// The row of the screen that the copy button is on, under a two-line code block that the
/// answer to the first message opens with a line of prose.
const BUTTON_ROW: u16 = 7;

/// A press and a release of the left button on one cell.
fn click(column: u16, row: u16) -> [Step; 2] {
    [
        mouse(MouseEventKind::Down(MouseButton::Left), column, row),
        mouse(MouseEventKind::Up(MouseButton::Left), column, row),
    ]
}

#[tokio::test]
async fn the_editor_stays_put_while_the_conversation_scrolls_and_typing_does_not_snap_back() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.extend([
        Wait(200),
        Shot("latest"),
        ctrl('u'),
        Shot("up"),
        Type("still typing"),
        Shot("typing"),
        ctrl('d'),
        Shot("back"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, long_then_short).await;

    let latest = pictures.of("latest");
    assert!(
        latest.contains("line 40") && !latest.contains("line 01"),
        "{latest}"
    );
    assert!(!latest.contains("Jump to latest"), "{latest}");
    let up = pictures.of("up");
    assert!(!up.contains("line 40") && up.contains("line 3"), "{up}");
    assert!(up.contains("Jump to latest"), "{up}");
    let typing = pictures.of("typing");
    assert!(typing.contains("still typing"), "{typing}");
    assert!(
        typing.contains("Jump to latest"),
        "typing did not scroll: {typing}"
    );
    let back = pictures.of("back");
    assert!(
        back.contains("line 40") && !back.contains("Jump to latest"),
        "{back}"
    );
    assert!(back.contains("still typing"), "{back}");
}

#[tokio::test]
async fn sending_a_message_goes_back_to_the_latest() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.extend([Wait(200), ctrl('u'), ctrl('u')]);
    steps.extend(command("again"));
    steps.extend([Wait(300), Shot("after")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, long_then_short).await;

    let after = pictures.of("after");
    assert!(after.contains("second answer"), "{after}");
    assert!(!after.contains("Jump to latest"), "{after}");
}

#[tokio::test]
async fn the_wheel_scrolls_and_the_button_goes_back_to_the_latest() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.push(Wait(200));
    steps.extend((0..3).map(|_| mouse(MouseEventKind::ScrollUp, 10, 5)));
    steps.push(Shot("scrolled"));
    // The button is on the last row of the viewport, which is the one above the editor's rule.
    steps.extend(click(40, 17));
    steps.push(Shot("latest"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, long_then_short).await;

    let scrolled = pictures.of("scrolled");
    assert!(
        scrolled.contains("Jump to latest") && !scrolled.contains("line 40"),
        "{scrolled}"
    );
    let latest = pictures.of("latest");
    assert!(
        latest.contains("line 40") && !latest.contains("Jump to latest"),
        "{latest}"
    );
}

#[tokio::test]
async fn a_triple_click_copies_the_row_to_the_clipboard() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.push(Wait(200));
    // The last row of the viewport is the last line of the answer.
    for _ in 0..3 {
        steps.extend(click(3, 17));
    }
    steps.extend(quit());

    let (terminal, _) = play(&mut harness, options(), steps, long_then_short).await;

    let copied = format!("\x1b]52;c;{}\x07", STANDARD.encode("  line 40"));
    assert!(
        terminal.written().contains(&copied),
        "{:?}",
        terminal.written()
    );
}

#[tokio::test]
async fn leaving_puts_the_whole_conversation_in_the_shell_and_nothing_else() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.push(Wait(200));
    steps.extend(quit());

    let (terminal, _) = play(&mut harness, options(), steps, long_then_short).await;

    let shell = terminal.transcript();
    assert!(shell.contains("> go") && shell.contains("line 01") && shell.contains("line 40"));
    assert!(
        !shell.contains("again to quit") && !shell.contains("fake/fake-1"),
        "{shell}"
    );
    assert!(terminal.cursor_visible());
    let last = shell.lines().last().unwrap_or_default();
    assert_eq!(last, "  line 40", "the shell's prompt comes after it");
}

#[tokio::test]
async fn a_click_on_the_button_of_a_code_block_copies_the_code_as_it_was_written() {
    let mut harness = Harness::new().await;
    let mut steps = command("go");
    steps.extend([Wait(200), Shot("answered")]);
    steps.extend(click(5, BUTTON_ROW));
    steps.push(Shot("pressed"));
    steps.extend(quit());

    let (terminal, pictures) = play(&mut harness, options(), steps, async |provider| {
        let request = provider.next_request().await.unwrap();
        request.text("Corrected:\n\n```\nHello Ann,\n  see you soon.\n```");
        request.finish();
    })
    .await;

    let answered = pictures.of("answered");
    assert_eq!(
        answered.lines().nth(usize::from(BUTTON_ROW)),
        Some("    [copy]"),
        "{answered}"
    );
    let copied = format!(
        "\x1b]52;c;{}\x07",
        STANDARD.encode("Hello Ann,\n  see you soon.")
    );
    assert!(
        terminal.written().contains(&copied),
        "{:?}",
        terminal.written()
    );
    let shell = terminal.transcript();
    assert!(
        shell.contains("see you soon.") && !shell.contains("[copy]"),
        "a button is nothing in the shell: {shell}"
    );
}

#[tokio::test]
async fn a_conversation_that_fits_has_nothing_to_scroll() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("hello"), ctrl('u'), ctrl('d'), Shot("after")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let after = pictures.of("after");
    assert!(
        after.contains("hello") && !after.contains("Jump to latest"),
        "{after}"
    );
}
