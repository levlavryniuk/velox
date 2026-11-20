//! The velox TUI: the interactive Front-end.
//!
//! It draws on the terminal's main screen with a line renderer of its own (ADR 0002): finished
//! blocks go once into the terminal's scrollback, and only a live area at the bottom (the
//! streaming tail, running tool calls, the editor and the footer) is redrawn.
#![deny(missing_docs)]

mod actions;
mod amend;
mod app;
mod backdrop;
mod background;
mod blocks;
mod card;
mod completion;
mod console;
mod dialog;
mod draft_file;
mod editing;
mod editor;
mod enable;
mod external_editor;
mod footer;
mod fuzzy;
mod highlight;
mod image;
mod keymap;
mod keymap_page;
mod markdown;
mod model_picker;
mod paths;
mod pick;
mod picker;
mod plugin_dialog;
mod prompter;
mod screen;
mod shown;
mod staging;
mod style;
mod terminal;
mod terminal_background;
mod theme;
mod theme_picker;
mod tui;
mod wrap;

pub use external_editor::EditorEnv;
pub use keymap::{DefaultBinding, Keymap, KeymapError, default_bindings};
pub use pick::{pick_session, pick_session_with};
pub use prompter::Prompter;
pub use screen::Size;
pub use terminal::StdTerminal;
pub use theme::{BundledTheme, PinError, Theme, ThemeError, Tone};
pub use tui::{Options, Signal, Terminal, run, run_with};
