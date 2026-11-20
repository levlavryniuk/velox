//! Choosing a session before there is a Core: what `vx -r` shows.

use std::io::{self, Write};

use crossterm::event::{Event as Input, KeyEventKind};
use velox_engine::SessionInfo;

use crate::app::Action;
use crate::dialog::{Dialog, Outcome};
use crate::keymap::Keymap;
use crate::keys::Keys;
use crate::screen::{Cursor, Live, Screen, Size};
use crate::terminal::{self, StdTerminal};
use crate::terminal_background::Rgb;
use crate::theme::{Theme, Tone};
use crate::tui::Terminal;

/// Shows `sessions` on the terminal and returns the id of the one the user chooses, or `None`
/// when they give up. The keys are the ones `keymap` has, and the colours are `theme`'s.
///
/// # Errors
///
/// Returns the error when the terminal cannot be set up, read or written.
pub async fn pick_session(
    sessions: &[SessionInfo],
    keymap: &Keymap,
    theme: Theme,
) -> io::Result<Option<String>> {
    let raw_mode = terminal::RawMode::enter()?;
    let (width, height) = crossterm::terminal::size()?;
    let picked = pick_session_with(
        sessions,
        Size { width, height },
        StdTerminal::new(),
        io::stdout(),
        keymap,
        theme,
    )
    .await;
    drop(raw_mode);
    picked
}

/// [`pick_session`] on any `terminal` and `out`, for a screen of `size`.
///
/// # Errors
///
/// Returns the error when `terminal` fails or `out` cannot be written.
pub async fn pick_session_with<T, W>(
    sessions: &[SessionInfo],
    size: Size,
    mut terminal: T,
    mut out: W,
    keymap: &Keymap,
    theme: Theme,
) -> io::Result<Option<String>>
where
    T: Terminal,
    W: Write,
{
    let mut keys = Keys::default();
    let tone = keys
        .background(&mut terminal, &mut out)
        .await?
        .map_or(Tone::Dark, Rgb::tone);
    let mut dialog = Dialog::sessions(sessions);
    let mut screen = Screen::new(out, size, theme.for_tone(tone));
    let picked = loop {
        draw(&mut screen, &dialog, keymap)?;
        let Some(input) = keys.next(&mut terminal).await else {
            break None;
        };
        match input? {
            Input::Key(key) if key.kind == KeyEventKind::Release => {}
            Input::Key(key) => match dialog.handle(key, keymap) {
                Outcome::Chose(Action::Resume(id)) => break Some(id),
                Outcome::Closed => break None,
                Outcome::Open
                | Outcome::Chose(_)
                | Outcome::Next(_)
                | Outcome::Meanwhile(_)
                | Outcome::Amend { .. } => {}
            },
            Input::Resize(width, height) => screen.resize(Size { width, height }),
            Input::Paste(_) | Input::FocusGained | Input::FocusLost | Input::Mouse(_) => {}
        }
    };
    screen.clear_live()?;
    Ok(picked)
}

fn draw<W: Write>(screen: &mut Screen<W>, dialog: &Dialog, keymap: &Keymap) -> io::Result<()> {
    let size = screen.size();
    let view = dialog.view(usize::from(size.width), usize::from(size.height), keymap);
    let cursor = Cursor {
        row: view.cursor_row,
        col: view.cursor_col,
    };
    screen.present(
        &[],
        &Live {
            rows: view.rows,
            cursor: Some(cursor),
        },
    )
}
