//! The key actions there are, which Focus each belongs to, the id the user writes for it in
//! `keybinds.toml`, and the keys it has out of the box.
//!
//! Whether an action acts or declines, and so lets its key fall outward, is for the code that
//! carries it out; it is a fixed property of the action, not something the user configures.

use std::fmt;

use super::target::TargetId;
use crate::scroll::Way;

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
    /// The conversation, which stays on show behind the draft and behind any question: the
    /// outermost Focus of every surface but a prompter's, which has no conversation.
    Conversation,
    /// The model picker, besides what any list has: marking models as favourites.
    ModelPicker,
    /// A list to choose from, with a filter box.
    Picker,
    /// A yes or no question.
    Confirm,
    /// A questionnaire: its tabs, its rows, and the answers on them.
    Questionnaire,
    /// Whatever question or choice is on show, which every one of them can be given up on: the
    /// Focus of each after its own, and the one a prompter that has no question open has left.
    Dialog,
}

impl Focus {
    /// Every Focus, in the order the docs and `/keymap` list them: the main draft's in the order
    /// routing walks them, then the Focuses of questions.
    pub(crate) const ALL: [Self; 10] = [
        Self::Completion,
        Self::Draft,
        Self::Input,
        Self::App,
        Self::Conversation,
        Self::ModelPicker,
        Self::Picker,
        Self::Confirm,
        Self::Questionnaire,
        Self::Dialog,
    ];

    /// The name of the Focus's table in `keybinds.toml`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Completion => "completion",
            Self::Draft => "draft",
            Self::Input => "input",
            Self::App => "app",
            Self::Conversation => "conversation",
            Self::ModelPicker => "model_picker",
            Self::Picker => "picker",
            Self::Confirm => "confirm",
            Self::Questionnaire => "questionnaire",
            Self::Dialog => "dialog",
        }
    }

    /// The keys of the Focus that are no key action, and cannot be rebound, written together
    /// with what they do: the digits of a questionnaire.
    pub(crate) fn fixed_keys(self) -> Option<(&'static str, &'static str)> {
        (self == Self::Questionnaire).then_some((
            "1–9",
            "Act on the row of that number as choose or toggle would; on Type something, move there",
        ))
    }

    /// Whether a key that types text can be bound in the Focus: only where such keys answer
    /// rather than type, or where typing goes first.
    pub(crate) fn binds_typing_keys(self) -> bool {
        matches!(self, Self::Confirm | Self::Questionnaire)
    }
}

impl Focus {
    /// What the Focus is, in one line, as `/keymap` and the docs say it.
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Completion => "the candidates for a command or its arguments, while they show",
            Self::Draft => "the main draft as a whole: Amend and its history",
            Self::Input => "editing text, in the draft and in forms",
            Self::App => "velox as a whole, once nothing nearer took the key",
            Self::Conversation => "the conversation, behind the draft and any question",
            Self::ModelPicker => "the model picker, besides what any picker has",
            Self::Picker => "a list to choose from, with a filter",
            Self::Confirm => "a yes or no question",
            Self::Questionnaire => "a questionnaire's tabs and rows",
            Self::Dialog => "any question or choice on show",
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
    Conversation(ConversationAction),
    ModelPicker(ModelPickerAction),
    Picker(PickerAction),
    Confirm(ConfirmAction),
    Questionnaire(QuestionnaireAction),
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
            Self::Conversation(_) => ConversationAction::FOCUS,
            Self::ModelPicker(_) => ModelPickerAction::FOCUS,
            Self::Picker(_) => PickerAction::FOCUS,
            Self::Confirm(_) => ConfirmAction::FOCUS,
            Self::Questionnaire(_) => QuestionnaireAction::FOCUS,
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
    /// What it does, in one line, as `/keymap` and the docs say it.
    pub(crate) description: &'static str,
}

/// Every action of every Focus, with its id and default keys.
pub(crate) fn catalog() -> impl Iterator<Item = Entry> {
    entries::<AppAction>()
        .chain(entries::<DraftAction>())
        .chain(entries::<CompletionAction>())
        .chain(entries::<InputAction>())
        .chain(entries::<ConversationAction>())
        .chain(entries::<ModelPickerAction>())
        .chain(entries::<PickerAction>())
        .chain(entries::<ConfirmAction>())
        .chain(entries::<QuestionnaireAction>())
        .chain(entries::<DialogAction>())
}

/// An action of a Focus with its id, default keys and one-line description.
type Listed<A> = (A, &'static str, &'static [&'static str], &'static str);

/// One kind of action, which is found again among the [`KeyAction`]s it went into.
pub(crate) trait Kind: Sized {
    /// `action`, when it is of this kind.
    fn found_in(action: KeyAction) -> Option<Self>;
}

/// The actions of one Focus.
pub(crate) trait Actions: Kind + Copy + Into<KeyAction> + 'static {
    const FOCUS: Focus;
    /// Each action with its id, default keys and description.
    const CATALOG: &'static [Listed<Self>];
}

fn entries<A: Actions>() -> impl Iterator<Item = Entry> {
    A::CATALOG
        .iter()
        .map(|&(action, id, defaults, description)| Entry {
            action: action.into(),
            id,
            defaults,
            description,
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
        (
            Self::ClearOrQuit,
            "clear_or_quit",
            &["ctrl+c"],
            "Clear the draft and leave Amend; pressed twice in a row, quit",
        ),
        (
            Self::Interrupt,
            "interrupt",
            &["escape"],
            "Abort the run, else cancel the running command",
        ),
        (
            Self::PageToolOutput,
            "page_tool_output",
            &["ctrl+o"],
            "Open the last tool output in the pager",
        ),
        (
            Self::OpenModels,
            "open_models",
            &["ctrl+l"],
            "Open the model picker",
        ),
        (
            Self::OpenThinking,
            "open_thinking",
            &[],
            "Open the thinking level picker",
        ),
        (
            Self::CycleModelNext,
            "cycle_model_next",
            &["ctrl+p"],
            "Stage the next favourite model",
        ),
        (
            Self::CycleModelPrev,
            "cycle_model_prev",
            &["ctrl+shift+p"],
            "Stage the previous favourite model",
        ),
        (
            Self::CycleThinking,
            "cycle_thinking",
            &["shift+tab"],
            "Stage the next thinking level",
        ),
    ];
}

/// What the key does to the main draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DraftAction {
    /// Opens the draft in the user's own editor; the text it comes back with is the draft,
    /// unsent.
    ExternalEditor,
    /// Reads an image from the system clipboard into the draft, as an `[image N]` token at the
    /// cursor.
    AttachImage,
    /// While amending, leaves Amend; idle with an empty draft, twice in a row, opens the Amend
    /// picker; otherwise declines.
    Amend,
    /// Puts back the draft the last clear-or-quit press cleared, ahead of the text now in the
    /// draft; declines when nothing was cleared.
    RecoverDraft,
    /// Recalls an older message from the top row of the draft; declines on any other row.
    HistoryPrev,
    /// Recalls a newer message from the bottom row of the draft; declines on any other row.
    HistoryNext,
}

impl Actions for DraftAction {
    const FOCUS: Focus = Focus::Draft;
    const CATALOG: &'static [Listed<Self>] = &[
        (
            Self::ExternalEditor,
            "external_editor",
            &["ctrl+e"],
            "Edit the draft in your own editor",
        ),
        (
            Self::AttachImage,
            "attach_image",
            &["ctrl+v"],
            "Attach an image from the clipboard",
        ),
        (
            Self::Amend,
            "amend",
            &["escape"],
            "Leave Amend; on an empty idle draft, pressed twice in a row, open the Amend picker",
        ),
        (
            Self::RecoverDraft,
            "recover_draft",
            &["ctrl+r"],
            "Put back the draft the last clear took",
        ),
        (
            Self::HistoryPrev,
            "history_prev",
            &["up"],
            "Recall an older message, from the top row of the draft",
        ),
        (
            Self::HistoryNext,
            "history_next",
            &["down"],
            "Recall a newer message, from the bottom row of the draft",
        ),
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
        (Self::Up, "up", &["up"], "Move up the candidates"),
        (Self::Down, "down", &["down"], "Move down the candidates"),
        (
            Self::Accept,
            "accept",
            &["tab"],
            "Take the candidate under the cursor",
        ),
        (
            Self::Dismiss,
            "dismiss",
            &["escape"],
            "Hide the candidates until the text changes",
        ),
        (
            Self::AcceptCommandName,
            "accept_command_name",
            &["enter"],
            "Take a command name that is only partly typed",
        ),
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
        (Self::Submit, "submit", &["enter"], "Send the draft"),
        (
            Self::Newline,
            "newline",
            &["shift+enter", "alt+enter", "ctrl+j"],
            "Start a new line",
        ),
        (Self::Left, "left", &["left"], "Move left"),
        (Self::Right, "right", &["right"], "Move right"),
        (Self::Up, "up", &["up"], "Move up a row"),
        (Self::Down, "down", &["down"], "Move down a row"),
        (
            Self::WordLeft,
            "word_left",
            &["alt+left", "ctrl+left", "alt+b"],
            "Move a word left",
        ),
        (
            Self::WordRight,
            "word_right",
            &["alt+right", "ctrl+right", "alt+f"],
            "Move a word right",
        ),
        (
            Self::LineStart,
            "line_start",
            &["home", "ctrl+a"],
            "Move to the start of the line",
        ),
        (
            Self::LineEnd,
            "line_end",
            &["end"],
            "Move to the end of the line",
        ),
        (
            Self::DeleteBack,
            "delete_back",
            &["backspace"],
            "Delete the character before the cursor",
        ),
        (
            Self::DeleteForward,
            "delete_forward",
            &["delete"],
            "Delete the character after the cursor",
        ),
        (
            Self::DeleteWordBack,
            "delete_word_back",
            &["ctrl+w", "alt+backspace"],
            "Delete the word before the cursor",
        ),
        (
            Self::DeleteToLineStart,
            "delete_to_line_start",
            &[],
            "Delete to the start of the line",
        ),
        (
            Self::DeleteToLineEnd,
            "delete_to_line_end",
            &["ctrl+k"],
            "Delete to the end of the line",
        ),
    ];
}

/// What the key does to the conversation on show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ConversationAction {
    /// Scrolls it up half a screen.
    ScrollUp,
    /// Scrolls it down half a screen.
    ScrollDown,
}

impl ConversationAction {
    /// Which way it scrolls.
    pub(crate) fn way(self) -> Way {
        match self {
            Self::ScrollUp => Way::Up,
            Self::ScrollDown => Way::Down,
        }
    }
}

impl Actions for ConversationAction {
    const FOCUS: Focus = Focus::Conversation;
    const CATALOG: &'static [Listed<Self>] = &[
        (
            Self::ScrollUp,
            "scroll_up",
            &["ctrl+u"],
            "Scroll the conversation up half a screen",
        ),
        (
            Self::ScrollDown,
            "scroll_down",
            &["ctrl+d"],
            "Scroll the conversation down half a screen",
        ),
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
    const CATALOG: &'static [Listed<Self>] = &[(
        Self::ToggleFavourite,
        "toggle_favourite",
        &["ctrl+f"],
        "Mark the model under the cursor as a favourite, or take the mark off",
    )];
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
    /// Empties the filter; declines while it is empty.
    ClearFilter,
}

impl Actions for PickerAction {
    const FOCUS: Focus = Focus::Picker;
    const CATALOG: &'static [Listed<Self>] = &[
        (Self::Up, "up", &["up", "ctrl+p"], "Move up"),
        (Self::Down, "down", &["down", "ctrl+n"], "Move down"),
        (Self::PageUp, "page_up", &["pageup"], "Move a page up"),
        (
            Self::PageDown,
            "page_down",
            &["pagedown"],
            "Move a page down",
        ),
        (
            Self::Choose,
            "choose",
            &["enter"],
            "Take the entry under the cursor",
        ),
        (
            Self::DeleteBack,
            "delete_back",
            &["backspace"],
            "Delete the last character of the filter",
        ),
        (
            Self::ClearFilter,
            "clear_filter",
            &["ctrl+u"],
            "Clear the filter",
        ),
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
        (Self::Yes, "yes", &["y", "shift+y"], "Answer yes"),
        (Self::No, "no", &["n", "shift+n"], "Answer no"),
        (
            Self::Toggle,
            "toggle",
            &["left", "right", "tab", "shift+tab"],
            "Move to the other answer",
        ),
        (
            Self::Choose,
            "choose",
            &["enter"],
            "Give the answer under the cursor",
        ),
    ];
}

/// What the key does to a questionnaire. The digits are no action of it: they are fixed, and pick
/// the row of their number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum QuestionnaireAction {
    /// Moves up a row, wrapping round to the last.
    Up,
    /// Moves down a row, wrapping round to the first.
    Down,
    /// Goes to the next question, then the Submit tab, wrapping round.
    NextTab,
    /// Goes to the previous question, wrapping round.
    PrevTab,
    /// Answers with the row (single-select), finishes the question (multi-select), or submits
    /// (the Submit tab).
    Choose,
    /// Ticks the row or takes the tick off, on a multi-select question; declines on any other.
    Toggle,
    /// Opens the note on the question, or on the whole questionnaire from the Submit tab.
    Note,
}

impl Actions for QuestionnaireAction {
    const FOCUS: Focus = Focus::Questionnaire;
    const CATALOG: &'static [Listed<Self>] = &[
        (Self::Up, "up", &["up", "ctrl+p"], "Move up a row"),
        (Self::Down, "down", &["down", "ctrl+n"], "Move down a row"),
        (
            Self::NextTab,
            "next_tab",
            &["tab", "right"],
            "Go to the next question, then to Submit",
        ),
        (
            Self::PrevTab,
            "prev_tab",
            &["shift+tab", "left"],
            "Go to the previous question",
        ),
        (
            Self::Choose,
            "choose",
            &["enter"],
            "Answer with the row, finish a multi-select question, or submit",
        ),
        (
            Self::Toggle,
            "toggle",
            &["space"],
            "Tick the row of a multi-select question, or take the tick off",
        ),
        (
            Self::Note,
            "note",
            &["n"],
            "Write a note on the question, or on all of them from Submit",
        ),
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
    const CATALOG: &'static [Listed<Self>] = &[(
        Self::Cancel,
        "cancel",
        &["escape", "ctrl+c"],
        "Give the question up",
    )];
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
    ConversationAction => Conversation,
    ModelPickerAction => ModelPicker,
    PickerAction => Picker,
    ConfirmAction => Confirm,
    QuestionnaireAction => Questionnaire,
    DialogAction => Dialog,
}
