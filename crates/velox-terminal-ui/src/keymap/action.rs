//! The key actions the main draft has, which Focus each belongs to, the id the user writes for it
//! in `keybinds.toml`, and the keys it has out of the box.
//!
//! Whether an action acts or declines, and so lets its key fall outward, is for the code that
//! carries it out; it is a fixed property of the action, not something the user configures.

use std::fmt;

/// What currently receives keys. A key is looked up in each Focus of a chain, innermost first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Focus {
    /// The candidates for what is being typed after a slash, while they are on show.
    Completion,
    /// The main draft as a whole: Amend and the draft's history.
    Draft,
    /// Editing text.
    Input,
    /// Velox as a whole: what is left once nothing nearer wanted the key.
    App,
}

impl Focus {
    /// Every Focus, in the order the docs and `/keymap` list them: the order routing walks them.
    pub(crate) const ALL: [Self; 4] = [Self::Completion, Self::Draft, Self::Input, Self::App];

    /// The name of the Focus's table in `keybinds.toml`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Completion => "completion",
            Self::Draft => "draft",
            Self::Input => "input",
            Self::App => "app",
        }
    }
}

impl fmt::Display for Focus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A named front-end behaviour a key triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum KeyAction {
    App(AppAction),
    Draft(DraftAction),
    Completion(CompletionAction),
    Input(InputAction),
}

impl KeyAction {
    /// The Focus whose table the action is in.
    pub(crate) fn focus(self) -> Focus {
        match self {
            Self::App(_) => AppAction::FOCUS,
            Self::Draft(_) => DraftAction::FOCUS,
            Self::Completion(_) => CompletionAction::FOCUS,
            Self::Input(_) => InputAction::FOCUS,
        }
    }
}

/// One action in the catalog: its id and the keys it has until the user says otherwise.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    pub(crate) action: KeyAction,
    pub(crate) id: &'static str,
    pub(crate) defaults: &'static [&'static str],
}

/// Every action of every Focus, with its id and default keys.
pub(crate) fn catalog() -> impl Iterator<Item = Entry> {
    entries::<AppAction>()
        .chain(entries::<DraftAction>())
        .chain(entries::<CompletionAction>())
        .chain(entries::<InputAction>())
}

/// The actions of one Focus.
trait Actions: Copy + 'static {
    const FOCUS: Focus;
    /// Each action with its id and default keys.
    const CATALOG: &'static [(Self, &'static str, &'static [&'static str])];

    fn in_catalog(self) -> KeyAction;
}

fn entries<A: Actions>() -> impl Iterator<Item = Entry> {
    A::CATALOG.iter().map(|&(action, id, defaults)| Entry {
        action: action.in_catalog(),
        id,
        defaults,
    })
}

/// What the key does to velox as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AppAction {
    /// Clears the draft and leaves Amend; twice in a row, quits.
    ClearOrQuit,
    /// Aborts the Run, else cancels the running Command; declines with neither.
    Interrupt,
    /// Opens the last committed tool output in the pager.
    PageToolOutput,
}

impl Actions for AppAction {
    const FOCUS: Focus = Focus::App;
    const CATALOG: &'static [(Self, &'static str, &'static [&'static str])] = &[
        (Self::ClearOrQuit, "clear_or_quit", &["ctrl+c"]),
        (Self::Interrupt, "interrupt", &["escape"]),
        (Self::PageToolOutput, "page_tool_output", &["ctrl+o"]),
    ];

    fn in_catalog(self) -> KeyAction {
        KeyAction::App(self)
    }
}

/// What the key does to the main draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DraftAction {
    /// While amending, leaves Amend; idle with an empty draft, twice in a row, opens the Amend
    /// picker; otherwise declines.
    Amend,
    /// Recalls an older message from the top row of the draft; declines on any other row.
    HistoryPrev,
    /// Recalls a newer message from the bottom row of the draft; declines on any other row.
    HistoryNext,
}

impl Actions for DraftAction {
    const FOCUS: Focus = Focus::Draft;
    const CATALOG: &'static [(Self, &'static str, &'static [&'static str])] = &[
        (Self::Amend, "amend", &["escape"]),
        (Self::HistoryPrev, "history_prev", &["up"]),
        (Self::HistoryNext, "history_next", &["down"]),
    ];

    fn in_catalog(self) -> KeyAction {
        KeyAction::Draft(self)
    }
}

/// What the key does to the candidates on show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CompletionAction {
    Up,
    Down,
    /// Takes the candidate the cursor is on.
    Accept,
    /// Hides the candidates until the text changes.
    Dismiss,
    /// Takes a command name that is only partly typed; declines on a whole name and while
    /// arguments are completed.
    AcceptCommandName,
}

impl Actions for CompletionAction {
    const FOCUS: Focus = Focus::Completion;
    const CATALOG: &'static [(Self, &'static str, &'static [&'static str])] = &[
        (Self::Up, "up", &["up"]),
        (Self::Down, "down", &["down"]),
        (Self::Accept, "accept", &["tab"]),
        (Self::Dismiss, "dismiss", &["escape"]),
        (Self::AcceptCommandName, "accept_command_name", &["enter"]),
    ];

    fn in_catalog(self) -> KeyAction {
        KeyAction::Completion(self)
    }
}

/// What the key does to the text being edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum InputAction {
    Submit,
    Newline,
    Left,
    Right,
    /// Moves up a visual row.
    Up,
    /// Moves down a visual row.
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    DeleteBack,
    DeleteForward,
    DeleteWordBack,
    DeleteToLineStart,
    DeleteToLineEnd,
}

impl Actions for InputAction {
    const FOCUS: Focus = Focus::Input;
    const CATALOG: &'static [(Self, &'static str, &'static [&'static str])] = &[
        (Self::Submit, "submit", &["enter"]),
        (
            Self::Newline,
            "newline",
            &["shift+enter", "alt+enter", "ctrl+j"],
        ),
        (Self::Left, "left", &["left"]),
        (Self::Right, "right", &["right"]),
        (Self::Up, "up", &["up"]),
        (Self::Down, "down", &["down"]),
        (
            Self::WordLeft,
            "word_left",
            &["alt+left", "ctrl+left", "alt+b"],
        ),
        (
            Self::WordRight,
            "word_right",
            &["alt+right", "ctrl+right", "alt+f"],
        ),
        (Self::LineStart, "line_start", &["home", "ctrl+a"]),
        (Self::LineEnd, "line_end", &["end"]),
        (Self::DeleteBack, "delete_back", &["backspace"]),
        (Self::DeleteForward, "delete_forward", &["delete"]),
        (
            Self::DeleteWordBack,
            "delete_word_back",
            &["ctrl+w", "alt+backspace"],
        ),
        (Self::DeleteToLineStart, "delete_to_line_start", &["ctrl+u"]),
        (Self::DeleteToLineEnd, "delete_to_line_end", &["ctrl+k"]),
    ];

    fn in_catalog(self) -> KeyAction {
        KeyAction::Input(self)
    }
}
