//! The velox TUI: the interactive Front-end.
//!
//! It draws on the terminal's main screen with a line renderer of its own (ADR 0002): finished
//! blocks go once into the terminal's scrollback, and only a live area at the bottom (the
//! streaming tail, running tool calls, the editor and the footer) is redrawn.
#![deny(missing_docs)]

mod app;
mod blocks;
mod card;
mod editor;
mod footer;
mod highlight;
mod markdown;
mod screen;
mod style;
mod terminal;
mod tui;
mod wrap;

pub use screen::Size;
pub use tui::{Options, Terminal, run, run_with};
