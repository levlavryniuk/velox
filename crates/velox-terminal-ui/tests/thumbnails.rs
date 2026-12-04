//! Tool-output images as Thumbnails: in a terminal that draws Kitty Unicode placeholders, an image
//! in a tool result is drawn in its card, sent to the terminal before the rows that show it, and
//! freed when the conversation is gone. Elsewhere, and in every text view, it is a line that says
//! what it is.

#![cfg(test)]

mod common;

use std::collections::{BTreeSet, HashMap};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::json;
use velox_engine::ToolDisplay;
use velox_picture::Picture;
use velox_protocol::{
    AssistantBlock, AssistantMessage, ContentBlock, Message, Origin, StopReason, StyledLine,
    ToolCall, ToolResult,
};
use velox_terminal_ui::{GraphicsSupport, Options, Signal, Size};
use velox_test_fakes::{Emulator, Harness};

use common::{
    Pictures, SIZE, Shot, Step, Type, Wait, command, ctrl, options, play, play_on, quit, silent,
};

/// The character every placeholder cell is.
const PLACEHOLDER: char = '\u{10EEEE}';

/// A PNG of `width` × `height` pixels of noise from `seed`, which compresses badly.
fn png(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    let rgba = (0..width * height * 4)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            state.to_be_bytes()[1]
        })
        .collect();
    Picture::from_rgba(width, height, rgba).unwrap().png
}

/// A session in which `read` was called once for each result, which returned its blocks.
fn read_results(results: Vec<Vec<ContentBlock>>) -> Vec<Message> {
    let id = |index: usize| format!("r{index}");
    let calls = (0..results.len())
        .map(|index| {
            AssistantBlock::ToolCall(ToolCall {
                id: id(index),
                name: "read".to_owned(),
                args: json!({ "path": format!("{index}.png") }),
            })
        })
        .collect();
    let mut history = vec![
        Message::user("look"),
        Message::Assistant(AssistantMessage {
            content: calls,
            origin: Origin {
                provider: "fake".to_owned(),
                model: "fake-model".to_owned(),
            },
            usage: None,
            stop_reason: StopReason::ToolUse,
        }),
    ];
    history.extend(
        results
            .into_iter()
            .enumerate()
            .map(|(index, content)| Message::ToolResult {
                call_id: id(index),
                result: ToolResult {
                    content,
                    details: serde_json::Value::Null,
                    usage: None,
                    is_error: false,
                },
            }),
    );
    history
}

/// A session in which `read` returned one image, `width` × `height` pixels of noise.
fn one_read(width: u32, height: u32) -> Vec<Message> {
    read_results(vec![vec![ContentBlock::image(png(width, height, 1))]])
}

fn drawing(support: GraphicsSupport, history: Vec<Message>) -> Options {
    Options {
        history,
        graphics: support,
        ..options()
    }
}

/// Shows the session, takes a picture, and quits.
fn look() -> Vec<Step> {
    let mut steps = vec![Wait(200), Shot("shown")];
    steps.extend(quit());
    steps
}

/// The ids of the images sent in `written`, in the order they were sent.
fn sent(written: &str) -> Vec<u32> {
    ids_after(written, "a=T,U=1,f=100,q=2,i=")
}

/// The ids of the images freed in `written`.
fn deleted(written: &str) -> Vec<u32> {
    ids_after(written, "a=d,d=I,i=")
}

fn ids_after(written: &str, keys: &str) -> Vec<u32> {
    written
        .split(keys)
        .skip(1)
        .map(|rest| {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().unwrap()
        })
        .collect()
}

/// The rows of `picture` that are placeholder cells, as how many cells each has.
fn thumbnail_rows(picture: &str) -> Vec<usize> {
    picture
        .lines()
        .map(|line| line.matches(PLACEHOLDER).count())
        .filter(|&cells| cells > 0)
        .collect()
}

async fn shown(options: Options, steps: Vec<Step>) -> (Emulator, Pictures) {
    let mut harness = Harness::new().await;
    play(&mut harness, options, steps, silent).await
}

#[tokio::test]
async fn a_read_image_draws_in_its_card_shaped_to_fit_and_sent_before_its_rows() {
    let (terminal, pictures) =
        shown(drawing(GraphicsSupport::Direct, one_read(400, 100)), look()).await;

    // 400 × 100 pixels in cells of 8 × 16, the shape assumed when the terminal does not say.
    assert_eq!(
        thumbnail_rows(pictures.of("shown")),
        [50; 7],
        "{}",
        pictures.of("shown")
    );
    let written = terminal.written();
    let transmit = written.find("\x1b_Ga=T,U=1,f=100,q=2,i=").unwrap();
    assert!(transmit < written.find(PLACEHOLDER).unwrap());
    assert!(
        written.contains(",c=50,r=7,m=1;"),
        "a large image goes in chunks"
    );
    assert!(written.contains("\x1b_Gq=2,m=0;"));
}

#[tokio::test]
async fn under_tmux_the_image_is_passed_through_with_its_escapes_doubled() {
    let (terminal, pictures) =
        shown(drawing(GraphicsSupport::Tmux, one_read(400, 100)), look()).await;

    let written = terminal.written();
    assert!(written.contains("\x1bPtmux;\x1b\x1b_Ga=T,U=1,"));
    assert_eq!(
        written.matches("\x1b_G").count(),
        written.matches("\x1b\x1b_G").count(),
        "every graphics sequence is wrapped"
    );
    assert_eq!(thumbnail_rows(pictures.of("shown")).len(), 7);
}

#[tokio::test]
async fn an_image_is_sent_once_and_again_whenever_the_terminal_may_have_lost_it() {
    let mut steps = vec![
        Wait(200),
        Type("typing redraws the screen"),
        Wait(100),
        Step::Input(Event::FocusGained),
        Step::Input(Event::Resize(SIZE.width, SIZE.height)),
        Signal::Continue.into(),
        Wait(100),
    ];
    steps.extend(quit());

    let (terminal, _) = shown(drawing(GraphicsSupport::Direct, one_read(16, 16)), steps).await;

    let sent = sent(&terminal.written());
    assert_eq!(
        sent.len(),
        4,
        "once, then after a focus-in, a resize and a continue"
    );
    assert!(sent.iter().all(|id| *id == sent[0]));
}

/// Two images in one result.
fn two_images() -> Vec<Message> {
    read_results(vec![vec![
        ContentBlock::image(png(16, 16, 1)),
        ContentBlock::image(png(16, 16, 2)),
    ]])
}

#[tokio::test]
async fn exit_frees_every_image_sent() {
    let (terminal, _) = shown(drawing(GraphicsSupport::Direct, two_images()), look()).await;

    let written = terminal.written();
    let sent: BTreeSet<u32> = sent(&written).into_iter().collect();
    let deleted: BTreeSet<u32> = deleted(&written).into_iter().collect();
    assert_eq!(sent.len(), 2);
    assert_eq!(deleted, sent);
}

#[tokio::test]
async fn a_new_session_frees_every_image_sent() {
    let mut steps = vec![Wait(200)];
    steps.extend(command("/new"));
    steps.push(Wait(200));
    steps.extend(quit());

    let (terminal, _) = shown(drawing(GraphicsSupport::Direct, two_images()), steps).await;

    let written = terminal.written();
    let sent: BTreeSet<u32> = sent(&written).into_iter().collect();
    let deleted = deleted(&written);
    assert_eq!(
        deleted.len(),
        2,
        "freed by /new, and nothing left for the exit"
    );
    assert_eq!(deleted.into_iter().collect::<BTreeSet<u32>>(), sent);
}

#[tokio::test]
async fn when_ids_run_out_images_out_of_view_give_theirs_up_and_are_sent_again_when_back() {
    // 43 cards of 6 one-pixel images each: 258 images, more than there are ids.
    let results = (0..43)
        .map(|card| {
            (0..6)
                .map(|index| ContentBlock::image(png(1, 1, card * 6 + index)))
                .collect()
        })
        .collect();
    let tall = Size {
        width: SIZE.width,
        height: 60,
    };
    let mut steps = vec![Wait(200)];
    steps.extend(std::iter::repeat_with(|| ctrl('u')).take(25));
    steps.extend(std::iter::repeat_with(|| ctrl('d')).take(25));
    steps.extend(quit());
    let mut harness = Harness::new().await;

    let (terminal, _) = play_on(
        tall,
        &mut harness,
        drawing(GraphicsSupport::Direct, read_results(results)),
        steps,
        silent,
    )
    .await;

    let sent = sent(&terminal.written());
    let ids: BTreeSet<u32> = sent.iter().copied().collect();
    assert_eq!(ids.len(), 255, "every id is used, and no more");
    assert!(
        sent.len() > 258,
        "the images at the bottom gave their ids up and were sent again: {}",
        sent.len()
    );
}

#[tokio::test]
async fn without_graphics_an_image_is_the_line_that_says_what_it_is() {
    let (terminal, pictures) =
        shown(drawing(GraphicsSupport::None, one_read(400, 100)), look()).await;

    assert!(pictures.of("shown").contains("[image png 400×100]"));
    assert!(!terminal.written().contains(PLACEHOLDER));
    assert!(!terminal.written().contains("\x1b_G"));
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Step {
    Step::Input(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }))
}

#[tokio::test]
async fn the_pager_a_copy_and_the_conversation_left_on_exit_show_the_line_that_stands_in() {
    // Two cells wide: narrower than the line that stands in for it.
    let mut steps = vec![
        Wait(200),
        ctrl('o'),
        Wait(100),
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        mouse(MouseEventKind::Drag(MouseButton::Left), 50, 15),
        mouse(MouseEventKind::Up(MouseButton::Left), 50, 15),
        Wait(100),
    ];
    steps.extend(quit());

    let (terminal, pictures) =
        shown(drawing(GraphicsSupport::Direct, one_read(16, 16)), steps).await;

    let caption = "[image png 16×16]";
    assert!(
        pictures.of("pager").contains(caption),
        "{}",
        pictures.of("pager")
    );
    let written = terminal.written();
    let copied = written.split("\x1b]52;c;").nth(1).unwrap();
    let copied = STANDARD
        .decode(copied.split('\x07').next().unwrap())
        .unwrap();
    let copied = String::from_utf8(copied).unwrap();
    assert!(copied.contains(caption), "{copied}");
    assert!(!copied.contains(PLACEHOLDER));
    let left = terminal.transcript();
    assert!(left.contains(caption), "{left}");
    assert!(!left.contains(PLACEHOLDER));
}

#[tokio::test]
async fn a_thumbnail_is_one_line_of_a_collapsed_card_and_a_plugins_display_replaces_it() {
    let text = ContentBlock::text("one\ntwo\nthree\nfour\nfive\nsix");
    let image = ContentBlock::image(png(16, 16, 1));
    let history = read_results(vec![vec![text.clone(), image.clone()], vec![text, image]]);
    let displays = HashMap::from([(
        "r1".to_owned(),
        ToolDisplay {
            call: None,
            result: Some(vec![StyledLine::plain("drawn by its plugin")]),
        },
    )]);
    let options = Options {
        displays,
        ..drawing(GraphicsSupport::Direct, history)
    };

    let (_, pictures) = shown(options, look()).await;

    let picture = pictures.of("shown");
    assert!(picture.contains("… 1 earlier lines"), "{picture}");
    assert!(picture.contains("drawn by its plugin"), "{picture}");
    assert_eq!(thumbnail_rows(picture), [2], "{picture}");
}

#[tokio::test]
async fn an_image_that_does_not_decode_is_the_line_that_says_what_it_is() {
    let mut broken = png(400, 100, 1);
    broken.truncate(broken.len() / 2);
    let history = read_results(vec![vec![ContentBlock::image(broken)]]);

    let (terminal, pictures) = shown(drawing(GraphicsSupport::Direct, history), look()).await;

    assert!(pictures.of("shown").contains("[image png 400×100]"));
    assert!(!terminal.written().contains(PLACEHOLDER));
    assert!(!terminal.written().contains("\x1b_G"));
}
