//! The velox TUI: the interactive Front-end.
//!
//! It draws on the terminal's alternate screen with a line renderer of its own (ADR 0004): the
//! conversation scrolls in a viewport that velox owns, above a dock that stays at the bottom (the
//! editor or a question, and the footer), and the mouse scrolls and selects in it.
#![deny(missing_docs)]

mod actions;
mod amend;
mod app;
mod backdrop;
mod background;
mod blocks;
mod canvas;
mod card;
mod cells;
mod clipboard;
mod completion;
mod console;
mod dialog;
mod draft;
mod draft_file;
mod draft_store;
mod editing;
mod editor;
mod enable;
mod external_editor;
mod footer;
mod fuzzy;
mod geometry;
mod graphics;
mod highlight;
mod image;
mod inline;
mod keymap;
mod keymap_page;
mod markdown;
mod model_picker;
mod multiplexer;
mod paths;
mod pick;
mod picker;
mod plugin_dialog;
mod program_status;
mod prompter;
mod scroll;
mod selection;
mod shown;
mod staging;
mod style;
mod table;
mod terminal;
mod terminal_background;
mod theme;
mod theme_picker;
mod transcript;
mod tui;
mod view;
mod wrap;

pub use clipboard::{Clipboard, SystemClipboard};
pub use external_editor::EditorEnv;
pub use geometry::Size;
pub use graphics::GraphicsSupport;
pub use keymap::{DefaultBinding, Keymap, KeymapError, default_bindings};
pub use multiplexer::{Herdr, Multiplexer, PaneReport, PaneState};
pub use pick::{pick_session, pick_session_with};
pub use plugin_dialog::DIALOG_KINDS;
pub use prompter::Prompter;
pub use terminal::{StdTerminal, terminal_version};
pub use theme::{BundledTheme, PinError, Theme, ThemeError, Tone};
pub use tui::{Options, Signal, Terminal, run, run_with};
