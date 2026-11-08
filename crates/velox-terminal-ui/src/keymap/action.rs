//! The key actions there are, which Focus each belongs to, the id the user writes for it in
//! `keybinds.toml`, and the keys it has out of the box.
//!
//! Whether an action acts or declines, and so lets its key fall outward, is for the code that
//! carries it out; it is a fixed property of the action, not something the user configures.

use std::fmt;

use super::target::TargetId;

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
    /// The model picker, besides what any list has: marking models as favourites.
    ModelPicker,
    /// A list to choose from, with a filter box.
    Picker,
    /// A yes or no question.
    Confirm,
    /// Whatever question or choice is on show, which every one of them can be given up on: the
    /// outermost Focus of each, and the one a prompter that has no question open has left.
    Dialog,
}

impl Focus {
    /// Every Focus, in the order the docs and `/keymap` list them: the main draft's in the order
    /// routing walks them, then the Focuses of questions.
    pub(crate) const ALL: [Self; 8] = [
        Self::Completion,
        Self::Draft,
        Self::Input,
        Self::App,
        Self::ModelPicker,
        Self::Picker,
        Self::Confirm,
        Self::Dialog,
    ];

    /// The name of the Focus's table in `keybinds.toml`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Completion => "completion",
            Self::Draft => "draft",
            Self::Input => "input",
            Self::App => "app",
            Self::ModelPicker => "model_picker",
            Self::Picker => "picker",
            Self::Confirm => "confirm",
            Self::Dialog => "dialog",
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
    ModelPicker(ModelPickerAction),
    Picker(PickerAction),
    Confirm(ConfirmAction),
    Dialog(DialogAction),
}

impl KeyAction {
    /// The Focus whose table the action is in.
    pub(crate) fn focus(self) -> Focus {
        match self {
            Self::App(_) => AppAction::FOCUS,
            Self::Draft(_) => DraftAction::FOCUS,
            Self::Completion(_) => CompletionAction::FOCUS,
            Self::Input(_) => InputAction::FOCUS,
            Self::ModelPicker(_) => ModelPickerAction::FOCUS,
            Self::Picker(_) => PickerAction::FOCUS,
            Self::Confirm(_) => ConfirmAction::FOCUS,
            Self::Dialog(_) => DialogAction::FOCUS,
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
        .chain(entries::<ModelPickerAction>())
        .chain(entries::<PickerAction>())
        .chain(entries::<ConfirmAction>())
        .chain(entries::<DialogAction>())
}

/// An action of a Focus with its id and default keys.
type Listed<A> = (A, &'static str, &'static [&'static str]);

/// One kind of action, which is found again among the [`KeyAction`]s it went into.
pub(crate) trait Kind: Sized {
    /// `action`, when it is of this kind.
    fn found_in(action: KeyAction) -> Option<Self>;
}

/// The actions of one Focus.
pub(crate) trait Actions: Kind + Copy + Into<KeyAction> + 'static {
    const FOCUS: Focus;
    /// Each action with its id and default keys.
    const CATALOG: &'static [Listed<Self>];
}

fn entries<A: Actions>() -> impl Iterator<Item = Entry> {
    A::CATALOG.iter().map(|&(action, id, defaults)| Entry {
        action: action.into(),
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
    /// Opens the model picker.
    OpenModels,
    /// Opens the picker of the thinking levels the next message's model supports.
    OpenThinking,
    /// Stages the next favourite model, wrapping round after the last.
    CycleModelNext,
    /// Stages the previous favourite model, wrapping round before the first.
    CycleModelPrev,
    /// Stages the next thinking level the next message's model supports, wrapping round.
    CycleThinking,
    /// What the user bound a key to by naming its target, such as a Command to run. It is in no
    /// catalog: it has no id and no default keys, and the keymap it came from knows its target.
    Bound(TargetId),
}

impl Actions for AppAction {
    const FOCUS: Focus = Focus::App;
    const CATALOG: &'static [Listed<Self>] = &[
        (Self::ClearOrQuit, "clear_or_quit", &["ctrl+c"]),
        (Self::Interrupt, "interrupt", &["escape"]),
        (Self::PageToolOutput, "page_tool_output", &["ctrl+o"]),
        (Self::OpenModels, "open_models", &["ctrl+l"]),
        (Self::OpenThinking, "open_thinking", &[]),
        (Self::CycleModelNext, "cycle_model_next", &["ctrl+p"]),
        (Self::CycleModelPrev, "cycle_model_prev", &["ctrl+shift+p"]),
        (Self::CycleThinking, "cycle_thinking", &["shift+tab"]),
    ];
}

/// What the key does to the main draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DraftAction {
    /// Opens the draft in the user's own editor; the text it comes back with is the draft,
    /// unsent.
    ExternalEditor,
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
    const CATALOG: &'static [Listed<Self>] = &[
        (Self::ExternalEditor, "external_editor", &["ctrl+e"]),
        (Self::Amend, "amend", &["escape"]),
        (Self::HistoryPrev, "history_prev", &["up"]),
        (Self::HistoryNext, "history_next", &["down"]),
    ];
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
    const CATALOG: &'static [Listed<Self>] = &[
        (Self::Up, "up", &["up"]),
        (Self::Down, "down", &["down"]),
        (Self::Accept, "accept", &["tab"]),
        (Self::Dismiss, "dismiss", &["escape"]),
        (Self::AcceptCommandName, "accept_command_name", &["enter"]),
    ];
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
    const CATALOG: &'static [Listed<Self>] = &[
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
}

/// What the key does to the list of models, besides what it does to any list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ModelPickerAction {
    /// Marks the model the cursor is on as a favourite, or takes the mark off; declines while no
    /// model matches the filter.
    ToggleFavourite,
}

impl Actions for ModelPickerAction {
    const FOCUS: Focus = Focus::ModelPicker;
    const CATALOG: &'static [Listed<Self>] =
        &[(Self::ToggleFavourite, "toggle_favourite", &["ctrl+f"])];
}

/// What the key does to a list being chosen from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PickerAction {
    Up,
    Down,
    PageUp,
    PageDown,
    /// Takes the entry the cursor is on; declines while no entry matches the filter.
    Choose,
    /// Takes the last character off the filter.
    DeleteBack,
    ClearFilter,
}

impl Actions for PickerAction {
    const FOCUS: Focus = Focus::Picker;
    const CATALOG: &'static [Listed<Self>] = &[
        (Self::Up, "up", &["up", "ctrl+p"]),
        (Self::Down, "down", &["down", "ctrl+n"]),
        (Self::PageUp, "page_up", &["pageup"]),
        (Self::PageDown, "page_down", &["pagedown"]),
        (Self::Choose, "choose", &["enter"]),
        (Self::DeleteBack, "delete_back", &["backspace"]),
        (Self::ClearFilter, "clear_filter", &["ctrl+u"]),
    ];
}

/// What the key does to a yes or no question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ConfirmAction {
    /// Answers yes.
    Yes,
    /// Answers no.
    No,
    /// Moves the cursor to the other answer.
    Toggle,
    /// Gives the answer the cursor is on.
    Choose,
}

impl Actions for ConfirmAction {
    const FOCUS: Focus = Focus::Confirm;
    const CATALOG: &'static [Listed<Self>] = &[
        (Self::Yes, "yes", &["y", "shift+y"]),
        (Self::No, "no", &["n", "shift+n"]),
        (
            Self::Toggle,
            "toggle",
            &["left", "right", "tab", "shift+tab"],
        ),
        (Self::Choose, "choose", &["enter"]),
    ];
}

/// What the key does to a question or choice on show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DialogAction {
    /// Gives it up.
    Cancel,
}

impl Actions for DialogAction {
    const FOCUS: Focus = Focus::Dialog;
    const CATALOG: &'static [Listed<Self>] = &[(Self::Cancel, "cancel", &["escape", "ctrl+c"])];
}

/// What each kind of action needs to be told from the others: how it becomes a [`KeyAction`] and
/// how it is found again in one.
macro_rules! kinds_of_key_action {
    ($($action:ident => $variant:ident),* $(,)?) => {$(
        impl From<$action> for KeyAction {
            fn from(action: $action) -> Self {
                Self::$variant(action)
            }
        }

        impl Kind for $action {
            fn found_in(action: KeyAction) -> Option<Self> {
                if let KeyAction::$variant(own) = action {
                    Some(own)
                } else {
                    None
                }
            }
        }
    )*};
}

kinds_of_key_action! {
    AppAction => App,
    DraftAction => Draft,
    CompletionAction => Completion,
    InputAction => Input,
    ModelPickerAction => ModelPicker,
    PickerAction => Picker,
    ConfirmAction => Confirm,
    DialogAction => Dialog,
}
