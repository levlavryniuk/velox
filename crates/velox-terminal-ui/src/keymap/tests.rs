//! The keymap from text in to keymap or diagnostics out, and routing over the built-in table.

use std::path::Path;

use proptest::prelude::*;

use velox_protocol::ThinkingLevel;

use super::action::{self, Entry};
use super::*;

const FILE: &str = "/home/me/.config/velox/keybinds.toml";

fn load(source: &str) -> Result<Keymap, KeymapError> {
    Keymap::parse(source, Path::new(FILE))
}

fn keymap(source: &str) -> Keymap {
    load(source).unwrap()
}

fn key(written: &str) -> Key {
    written.parse().unwrap()
}

/// What `key` does in `focus`, as the action's id.
fn bound(keymap: &Keymap, focus: Focus, written: &str) -> Option<&'static str> {
    let action = *keymap.bindings.get(&(focus, key(written)))?;
    action::catalog()
        .find(|entry| entry.action == action)
        .map(|entry| entry.id)
}

fn problems(source: &str) -> String {
    load(source).unwrap_err().to_string()
}

#[test]
fn every_default_is_written_the_way_the_keymap_writes_a_key() {
    for binding in default_bindings() {
        for written in binding.keys {
            assert_eq!(key(written).to_string(), written, "{}", binding.action);
        }
    }
}

/// How the actions of `focus` stand in `keymap`, by id.
fn standing(keymap: &Keymap, focus: Focus) -> Vec<(&'static str, Standing)> {
    keymap
        .listing(focus)
        .into_iter()
        .map(|listed| (listed.id, listed.standing))
        .collect()
}

#[test]
fn an_action_the_user_did_not_touch_stands_at_its_defaults_even_with_none() {
    let keymap = Keymap::default();

    assert!(
        standing(&keymap, Focus::App)
            .iter()
            .all(|(_, standing)| *standing == Standing::Default)
    );
    let thinking = keymap
        .listing(Focus::App)
        .into_iter()
        .find(|listed| listed.id == "open_thinking")
        .unwrap();
    assert!(thinking.keys.is_empty() && thinking.standing == Standing::Default);
}

#[test]
fn an_action_given_other_keys_is_custom_and_one_given_none_is_disabled() {
    let keymap = keymap("[input]\nline_end = [\"end\", \"ctrl+t\"]\ndelete_back = []\n");

    let input = standing(&keymap, Focus::Input);
    assert!(input.contains(&("line_end", Standing::Custom)));
    assert!(input.contains(&("delete_back", Standing::Disabled)));
    assert!(input.contains(&("submit", Standing::Default)));
}

#[test]
fn an_action_that_lost_a_key_to_the_user_is_custom() {
    let keymap = keymap("[input]\nline_end = \"ctrl+j\"\n");

    assert!(standing(&keymap, Focus::Input).contains(&("newline", Standing::Custom)));
}

#[test]
fn with_no_file_the_defaults_apply() {
    let missing = Path::new("/nonexistent/velox/keybinds.toml");

    let keymap = Keymap::load(missing).unwrap();

    assert_eq!(bound(&keymap, Focus::Input, "ctrl+a"), Some("line_start"));
    assert_eq!(bound(&keymap, Focus::App, "ctrl+c"), Some("clear_or_quit"));
}

#[test]
fn the_model_keys_have_their_defaults() {
    let keymap = Keymap::default();

    for (focus, written, id) in [
        (Focus::App, "ctrl+l", "open_models"),
        (Focus::App, "ctrl+p", "cycle_model_next"),
        (Focus::App, "ctrl+shift+p", "cycle_model_prev"),
        (Focus::App, "shift+tab", "cycle_thinking"),
        (Focus::ModelPicker, "ctrl+f", "toggle_favourite"),
    ] {
        assert_eq!(bound(&keymap, focus, written), Some(id), "{written}");
    }
    assert!(
        action::catalog().any(|entry| entry.id == "open_thinking" && entry.defaults.is_empty()),
        "the thinking picker has no default key: `/thinking` covers it"
    );
}

#[test]
fn the_favourite_toggle_can_be_rebound_and_turned_off() {
    let rebound = keymap(
        r#"
        [model_picker]
        toggle_favourite = "alt+f"
        "#,
    );
    assert_eq!(
        bound(&rebound, Focus::ModelPicker, "alt+f"),
        Some("toggle_favourite")
    );
    assert_eq!(bound(&rebound, Focus::ModelPicker, "ctrl+f"), None);
    assert_eq!(
        rebound.label(ModelPickerAction::ToggleFavourite).as_deref(),
        Some("Alt+F")
    );

    let off = keymap("[model_picker]\ntoggle_favourite = []\n");
    assert_eq!(off.label(ModelPickerAction::ToggleFavourite), None);
}

#[test]
fn a_key_for_the_model_picker_is_a_key_for_that_list_only() {
    let keymap = keymap(
        r#"
        [picker]
        up = ["up", "ctrl+f"]
        "#,
    );

    let routed = |chain: &[Focus]| keymap.route(chain, key("ctrl+f"), Reaction::Acts);
    assert_eq!(
        routed(&specialised_picker(Focus::ModelPicker)),
        Some(KeyAction::ModelPicker(ModelPickerAction::ToggleFavourite)),
        "the model picker's own action comes first"
    );
    assert_eq!(
        routed(&question(Focus::Picker)),
        Some(KeyAction::Picker(PickerAction::Up)),
        "any other list has no favourites"
    );
}

#[test]
fn an_empty_file_is_the_defaults() {
    let keymap = keymap("");

    assert_eq!(bound(&keymap, Focus::Input, "end"), Some("line_end"));
}

#[test]
fn a_file_that_cannot_be_read_is_an_error_and_not_the_defaults() {
    let directory = tempfile::tempdir().unwrap();

    let error = Keymap::load(directory.path()).unwrap_err();

    assert!(matches!(error, KeymapError::Read { .. }), "{error}");
}

#[test]
fn what_a_user_writes_for_an_action_replaces_its_defaults() {
    let keymap = keymap(
        r#"
        [input]
        line_end = "ctrl+e"
        "#,
    );

    assert_eq!(bound(&keymap, Focus::Input, "ctrl+e"), Some("line_end"));
    assert_eq!(bound(&keymap, Focus::Input, "end"), None);
}

#[test]
fn an_action_takes_a_list_of_keys() {
    let keymap = keymap(
        r#"
        [input]
        word_left = ["alt+left", "ctrl+b"]
        "#,
    );

    assert_eq!(bound(&keymap, Focus::Input, "alt+left"), Some("word_left"));
    assert_eq!(bound(&keymap, Focus::Input, "ctrl+b"), Some("word_left"));
    assert_eq!(bound(&keymap, Focus::Input, "alt+b"), None);
}

#[test]
fn an_empty_list_disables_an_action() {
    let keymap = keymap(
        r"
        [app]
        page_tool_output = []
        ",
    );

    assert_eq!(bound(&keymap, Focus::App, "ctrl+o"), None);
    assert_eq!(bound(&keymap, Focus::App, "ctrl+c"), Some("clear_or_quit"));
}

#[test]
fn an_action_that_is_not_mentioned_keeps_its_defaults() {
    let keymap = keymap(
        r#"
        [input]
        left = "ctrl+b"
        "#,
    );

    assert_eq!(bound(&keymap, Focus::Input, "right"), Some("right"));
    assert_eq!(bound(&keymap, Focus::Input, "left"), None);
}

#[test]
fn a_key_the_user_claims_is_taken_from_the_default_action_that_keeps_its_other_keys() {
    let keymap = keymap(
        r#"
        [input]
        left = "ctrl+a"
        "#,
    );

    assert_eq!(bound(&keymap, Focus::Input, "ctrl+a"), Some("left"));
    assert_eq!(bound(&keymap, Focus::Input, "home"), Some("line_start"));
}

#[test]
fn a_key_is_claimed_per_focus() {
    let keymap = keymap(
        r#"
        [app]
        page_tool_output = "up"
        "#,
    );

    assert_eq!(bound(&keymap, Focus::App, "up"), Some("page_tool_output"));
    assert_eq!(bound(&keymap, Focus::Input, "up"), Some("up"));
    assert_eq!(bound(&keymap, Focus::Draft, "up"), Some("history_prev"));
}

#[test]
fn keys_are_written_in_any_case_and_order_of_modifiers() {
    let keymap = keymap(
        r#"
        [input]
        delete_word_back = "Alt+Ctrl+Backspace"
        "#,
    );

    assert_eq!(
        bound(&keymap, Focus::Input, "ctrl+alt+backspace"),
        Some("delete_word_back")
    );
}

/// What the key `written` in `[app]` aims at, when it is bound to a target.
fn aimed_at(keymap: &Keymap, written: &str) -> Option<Target> {
    let action = keymap.bindings.get(&(Focus::App, key(written)))?;
    let KeyAction::App(AppAction::Bound(id)) = action else {
        return None;
    };
    keymap.target(*id).cloned()
}

#[test]
fn a_key_is_bound_to_a_command_a_model_or_a_thinking_level_by_naming_it() {
    let keymap = keymap(
        r#"
[[app.run_command]]
command = "todo"
args = "list"
keys = ["ctrl+t", "alt+t"]

[[app.run_command]]
command = "reload"
keys = "alt+r"

[[app.select_model]]
model = "anthropic/claude-sonnet-4"
keys = "alt+1"

[[app.select_model]]
model = "openai/gpt-5"
level = "high"
keys = "alt+2"

[[app.set_thinking]]
level = "xhigh"
keys = "alt+h"
"#,
    );

    let todo = Target::Command {
        name: "todo".to_owned(),
        args: "list".to_owned(),
    };
    assert_eq!(aimed_at(&keymap, "ctrl+t"), Some(todo.clone()));
    assert_eq!(aimed_at(&keymap, "alt+t"), Some(todo));
    assert_eq!(
        aimed_at(&keymap, "alt+r"),
        Some(Target::Command {
            name: "reload".to_owned(),
            args: String::new()
        })
    );
    assert_eq!(
        aimed_at(&keymap, "alt+1"),
        Some(Target::Model {
            model: "anthropic/claude-sonnet-4".parse().unwrap(),
            level: None
        })
    );
    assert_eq!(
        aimed_at(&keymap, "alt+2"),
        Some(Target::Model {
            model: "openai/gpt-5".parse().unwrap(),
            level: Some(ThinkingLevel::High)
        })
    );
    assert_eq!(
        aimed_at(&keymap, "alt+h"),
        Some(Target::Thinking(ThinkingLevel::Xhigh))
    );
}

#[test]
fn bindings_may_be_written_as_a_list_of_inline_tables() {
    let keymap = keymap(
        "[app]\nset_thinking = [{ level = \"low\", keys = \"alt+l\" }, { level = \"off\", keys = [] }]\n",
    );

    assert_eq!(
        aimed_at(&keymap, "alt+l"),
        Some(Target::Thinking(ThinkingLevel::Low))
    );
}

#[test]
fn a_key_bound_to_a_target_is_taken_from_the_default_action_that_keeps_its_other_keys() {
    let keymap = keymap(
        "[[app.run_command]]\ncommand = \"todo\"\nkeys = \"ctrl+o\"\n\n\
         [[app.select_model]]\nmodel = \"a/b\"\nkeys = \"ctrl+l\"\n",
    );

    assert_eq!(bound(&keymap, Focus::App, "ctrl+o"), None);
    assert!(aimed_at(&keymap, "ctrl+o").is_some());
    assert!(aimed_at(&keymap, "ctrl+l").is_some());
    assert_eq!(
        bound(&keymap, Focus::App, "ctrl+p"),
        Some("cycle_model_next")
    );
}

#[test]
fn a_target_takes_a_key_from_an_action_the_user_gave_it_in_the_same_file_only_as_an_error() {
    let diagnostics = problems(
        "[app]\ninterrupt = \"alt+a\"\n\n[[app.run_command]]\ncommand = \"todo\"\nkeys = \"alt+a\"\n",
    );

    insta::assert_snapshot!(diagnostics, @"/home/me/.config/velox/keybinds.toml:6:8: `alt+a` is already bound to `interrupt` in [app]");
}

#[test]
fn every_kind_of_mistake_in_a_binding_is_reported_with_its_line_and_column() {
    let diagnostics = problems(
        r#"[[app.run_command]]
command = "/todo"
keys = "ctrl+t"

[[app.run_command]]
command = "two words"
keys = "ctrl+y"

[[app.run_command]]
args = "x"
keys = "ctrl+u"

[[app.run_command]]
command = "todo"

[[app.run_command]]
command = "todo"
colour = "red"
keys = "t"

[[app.select_model]]
model = "no-slash"
level = "extreme"
keys = "alt+1"

[[app.select_model]]
model = 5
keys = "alt+2"

[[app.set_thinking]]
keys = "alt+3"
"#,
    );

    insta::assert_snapshot!(diagnostics, @r#"
    /home/me/.config/velox/keybinds.toml:2:11: `/todo`: write the name of the Command without its slash
    /home/me/.config/velox/keybinds.toml:6:11: `two words`: a Command name is a single word, `todo`
    /home/me/.config/velox/keybinds.toml:9:1: missing `command`
    /home/me/.config/velox/keybinds.toml:13:1: `run_command` needs `keys`
    /home/me/.config/velox/keybinds.toml:18:1: unknown field `colour` of `run_command`: the fields are command, args, keys
    /home/me/.config/velox/keybinds.toml:19:8: `t` types text, so it cannot be bound in [app]: add ctrl or alt
    /home/me/.config/velox/keybinds.toml:22:9: invalid model `no-slash`: expected `provider_id/model_id`
    /home/me/.config/velox/keybinds.toml:23:9: unknown thinking level `extreme`: the levels are off, minimal, low, medium, high, xhigh
    /home/me/.config/velox/keybinds.toml:27:9: `model` must be a string
    /home/me/.config/velox/keybinds.toml:30:1: missing `level`
    "#);
}

#[test]
fn a_binding_that_is_not_a_table_is_reported() {
    let diagnostics = problems("[app]\nselect_model = \"alt+4\"\nset_thinking = [1]\n");

    insta::assert_snapshot!(diagnostics, @r#"
    /home/me/.config/velox/keybinds.toml:2:16: `select_model` must be an array of tables: `[[app.select_model]]`
    /home/me/.config/velox/keybinds.toml:3:17: `set_thinking` must be an array of tables: `[[app.set_thinking]]`
    "#);
}

#[test]
fn a_binding_given_to_a_key_twice_is_a_duplicate_across_actions() {
    let diagnostics = problems(
        "[[app.run_command]]\ncommand = \"a\"\nkeys = \"alt+1\"\n\n\
         [[app.set_thinking]]\nlevel = \"low\"\nkeys = \"alt+1\"\n",
    );

    insta::assert_snapshot!(diagnostics, @"/home/me/.config/velox/keybinds.toml:7:8: `alt+1` is already bound to `run_command` in [app]");
}

#[test]
fn the_parameterized_actions_belong_to_app_and_nowhere_else() {
    let diagnostics = problems("[input]\nrun_command = \"ctrl+t\"\n");

    assert!(
        diagnostics.contains("unknown action `run_command` in [input]"),
        "{diagnostics}"
    );
    assert!(problems("[app]\nbogus = 1\n").contains("select_model, set_thinking"));
}

#[test]
fn every_kind_of_mistake_is_reported_with_its_line_and_column() {
    let diagnostics = problems(
        r#"[input]
line_end = "ctrl+e"
word_left = "ctrl+E"
word_right = "x"
left = ["ctrl+e", "ctrl+f", 3]
bogus = "ctrl+b"
submit = 5
newline = "ctrl+nope"

[nowhere]
up = "ctrl+p"

[app]
interrupt = "alt+a"
page_tool_output = ["alt+a", "alt+A"]

[draft]
amend = { }
"#,
    );

    insta::assert_snapshot!(diagnostics, @r#"
    /home/me/.config/velox/keybinds.toml:3:13: `ctrl+E`: `E` is an uppercase letter: write `shift+e`
    /home/me/.config/velox/keybinds.toml:4:14: `x` types text, so it cannot be bound in [input]: add ctrl or alt
    /home/me/.config/velox/keybinds.toml:5:9: `ctrl+e` is already bound to `line_end` in [input]
    /home/me/.config/velox/keybinds.toml:5:29: expected a key such as "ctrl+e"
    /home/me/.config/velox/keybinds.toml:6:1: unknown action `bogus` in [input]: the actions are submit, newline, left, right, up, down, word_left, word_right, line_start, line_end, delete_back, delete_forward, delete_word_back, delete_to_line_start, delete_to_line_end
    /home/me/.config/velox/keybinds.toml:7:10: expected a key such as "ctrl+e", or a list of keys
    /home/me/.config/velox/keybinds.toml:8:11: `ctrl+nope`: unknown key `nope`: write one character, a name such as `enter` or `pageup`, or f1 to f12
    /home/me/.config/velox/keybinds.toml:10:2: unknown focus `nowhere`: the focuses are completion, draft, input, app, conversation, model_picker, picker, confirm, questionnaire, dialog
    /home/me/.config/velox/keybinds.toml:15:21: `alt+a` is already bound to `interrupt` in [app]
    /home/me/.config/velox/keybinds.toml:15:30: `alt+A`: `A` is an uppercase letter: write `shift+a`
    /home/me/.config/velox/keybinds.toml:18:9: expected a key such as "ctrl+e", or a list of keys
    "#);
}

#[test]
fn a_key_that_types_text_cannot_be_bound_on_the_main_draft() {
    let diagnostics = problems(
        r#"[input]
left = ["x", "shift+x", "space", "!", "shift+1"]
right = ["ctrl+x", "shift+tab", "ctrl+space"]
"#,
    );

    insta::assert_snapshot!(diagnostics, @r#"
    /home/me/.config/velox/keybinds.toml:2:9: `x` types text, so it cannot be bound in [input]: add ctrl or alt
    /home/me/.config/velox/keybinds.toml:2:14: `shift+x` types text, so it cannot be bound in [input]: add ctrl or alt
    /home/me/.config/velox/keybinds.toml:2:25: `space` types text, so it cannot be bound in [input]: add ctrl or alt
    /home/me/.config/velox/keybinds.toml:2:34: `!` types text, so it cannot be bound in [input]: add ctrl or alt
    /home/me/.config/velox/keybinds.toml:2:39: `shift+1` types text, so it cannot be bound in [input]: add ctrl or alt
    "#);
}

#[test]
fn a_key_that_types_text_can_be_bound_in_a_confirmation_or_a_questionnaire_and_nowhere_else() {
    let keymap = keymap(
        r#"
        [confirm]
        yes = ["o", "shift+j"]

        [questionnaire]
        toggle = "x"
        "#,
    );
    let diagnostics = problems(
        r#"[picker]
choose = "x"

[dialog]
cancel = "q"
"#,
    );

    assert_eq!(bound(&keymap, Focus::Confirm, "o"), Some("yes"));
    assert_eq!(bound(&keymap, Focus::Confirm, "shift+j"), Some("yes"));
    assert_eq!(bound(&keymap, Focus::Questionnaire, "x"), Some("toggle"));
    assert_eq!(bound(&keymap, Focus::Questionnaire, "space"), None);
    insta::assert_snapshot!(diagnostics, @"
    /home/me/.config/velox/keybinds.toml:2:10: `x` types text, so it cannot be bound in [picker]: add ctrl or alt
    /home/me/.config/velox/keybinds.toml:5:10: `q` types text, so it cannot be bound in [dialog]: add ctrl or alt
    ");
}

#[test]
fn a_questionnaire_moves_switches_tabs_chooses_and_ticks_by_default() {
    let keymap = Keymap::default();
    let defaults = [
        ("up", "up"),
        ("ctrl+p", "up"),
        ("down", "down"),
        ("ctrl+n", "down"),
        ("tab", "next_tab"),
        ("right", "next_tab"),
        ("shift+tab", "prev_tab"),
        ("left", "prev_tab"),
        ("enter", "choose"),
        ("space", "toggle"),
        ("n", "note"),
    ];

    for (written, id) in defaults {
        assert_eq!(
            bound(&keymap, Focus::Questionnaire, written),
            Some(id),
            "{written}"
        );
    }
    // The digits are fixed, and no action's.
    assert_eq!(bound(&keymap, Focus::Questionnaire, "1"), None);
}

#[test]
fn a_questionnaire_key_can_be_rebound_and_turned_off() {
    let keymap = keymap(
        r#"
        [questionnaire]
        next_tab = "ctrl+right"
        toggle = []
        note = "ctrl+o"
        "#,
    );

    assert_eq!(
        bound(&keymap, Focus::Questionnaire, "ctrl+right"),
        Some("next_tab")
    );
    assert_eq!(bound(&keymap, Focus::Questionnaire, "tab"), None);
    assert_eq!(bound(&keymap, Focus::Questionnaire, "space"), None);
    assert_eq!(keymap.label(QuestionnaireAction::Toggle), None);
    assert_eq!(bound(&keymap, Focus::Questionnaire, "ctrl+o"), Some("note"));
    assert_eq!(bound(&keymap, Focus::Questionnaire, "n"), None);
    assert_eq!(
        keymap.label(QuestionnaireAction::Note).as_deref(),
        Some("Ctrl+O")
    );
}

#[test]
fn a_confirmation_is_answered_by_either_case_of_y_and_n_by_default() {
    let keymap = Keymap::default();

    assert_eq!(bound(&keymap, Focus::Confirm, "y"), Some("yes"));
    assert_eq!(bound(&keymap, Focus::Confirm, "shift+y"), Some("yes"));
    assert_eq!(bound(&keymap, Focus::Confirm, "n"), Some("no"));
    assert_eq!(bound(&keymap, Focus::Confirm, "shift+n"), Some("no"));
}

#[test]
fn a_hint_names_the_first_key_an_action_has_and_nothing_when_it_has_none() {
    let keymap = keymap(
        r#"
        [dialog]
        cancel = ["ctrl+q", "escape"]

        [picker]
        up = []
        down = "ctrl+j"
        "#,
    );

    assert_eq!(
        keymap.label(DialogAction::Cancel).as_deref(),
        Some("Ctrl+Q")
    );
    assert_eq!(keymap.label(PickerAction::Up), None);
    assert_eq!(
        keymap
            .label_pair(PickerAction::Up, PickerAction::Down)
            .as_deref(),
        Some("Ctrl+J")
    );
}

#[test]
fn two_keys_read_together_run_together_only_when_they_are_arrows() {
    let keymap = keymap(
        r#"
        [picker]
        down = "ctrl+j"
        "#,
    );

    assert_eq!(
        Keymap::default()
            .label_pair(PickerAction::Up, PickerAction::Down)
            .as_deref(),
        Some("↑↓")
    );
    assert_eq!(
        keymap
            .label_pair(PickerAction::Up, PickerAction::Down)
            .as_deref(),
        Some("↑/Ctrl+J")
    );
    assert_eq!(
        Keymap::default()
            .label_pair(ConfirmAction::Yes, ConfirmAction::No)
            .as_deref(),
        Some("y/n")
    );
}

#[test]
fn malformed_toml_is_reported_where_it_breaks() {
    let diagnostics = problems("[input\nleft = \"ctrl+b\"\n");

    assert!(
        diagnostics.starts_with("/home/me/.config/velox/keybinds.toml:1:"),
        "{diagnostics}"
    );
}

#[test]
fn an_action_given_to_two_focuses_by_one_name_is_two_actions() {
    let keymap = keymap(
        r#"
        [completion]
        up = "ctrl+p"

        [input]
        up = "ctrl+k"
        "#,
    );

    assert_eq!(bound(&keymap, Focus::Completion, "ctrl+p"), Some("up"));
    assert_eq!(bound(&keymap, Focus::Input, "ctrl+k"), Some("up"));
    assert_eq!(bound(&keymap, Focus::Input, "ctrl+p"), None);
}

/// A key that the defaults give to several actions of a chain, and the actions that have it.
type SharedKey = (&'static str, &'static [(Focus, &'static str)]);

/// The holders of a key on the main draft that the defaults designedly share.
const DECLINE_PAIRS: [SharedKey; 4] = [
    (
        "escape",
        &[
            (Focus::Completion, "dismiss"),
            (Focus::Draft, "amend"),
            (Focus::App, "interrupt"),
        ],
    ),
    (
        "up",
        &[
            (Focus::Completion, "up"),
            (Focus::Draft, "history_prev"),
            (Focus::Input, "up"),
        ],
    ),
    (
        "down",
        &[
            (Focus::Completion, "down"),
            (Focus::Draft, "history_next"),
            (Focus::Input, "down"),
        ],
    ),
    (
        "enter",
        &[
            (Focus::Completion, "accept_command_name"),
            (Focus::Input, "submit"),
        ],
    ),
];

/// The holder of a key in a picker that the defaults designedly share with the conversation
/// behind it: an empty filter has nothing to clear, so Ctrl+U scrolls.
const PICKER_PAIRS: [SharedKey; 1] = [(
    "ctrl+u",
    &[
        (Focus::Picker, "clear_filter"),
        (Focus::Conversation, "scroll_up"),
    ],
)];

/// The holders of a key while an answer to a questionnaire is written that the defaults
/// designedly share: the text's actions always act, so the arrows move in the text, and Enter
/// answers, until up and down decline at the edges of the text.
const WRITING_PAIRS: [SharedKey; 5] = [
    ("up", &[(Focus::Input, "up"), (Focus::Questionnaire, "up")]),
    (
        "down",
        &[(Focus::Input, "down"), (Focus::Questionnaire, "down")],
    ),
    (
        "left",
        &[(Focus::Input, "left"), (Focus::Questionnaire, "prev_tab")],
    ),
    (
        "right",
        &[(Focus::Input, "right"), (Focus::Questionnaire, "next_tab")],
    ),
    (
        "enter",
        &[(Focus::Input, "submit"), (Focus::Questionnaire, "choose")],
    ),
];

/// Every chain a key is routed through, each with the shared keys it designedly has.
fn chains() -> [(Vec<Focus>, &'static [SharedKey]); 9] {
    [
        (main_draft(true).to_vec(), &DECLINE_PAIRS),
        (question(Focus::Picker).to_vec(), &PICKER_PAIRS),
        (
            specialised_picker(Focus::ModelPicker).to_vec(),
            &PICKER_PAIRS,
        ),
        (question(Focus::Confirm).to_vec(), &[]),
        (question(Focus::Input).to_vec(), &[]),
        (question(Focus::Questionnaire).to_vec(), &[]),
        (WRITING_AN_ANSWER.to_vec(), &WRITING_PAIRS),
        (WRITING_A_NOTE.to_vec(), &[]),
        (WAITING.to_vec(), &[]),
    ]
}

/// The actions of `chain` that have `written` among their defaults, innermost Focus first.
fn holders(chain: &[Focus], written: &str) -> Vec<Entry> {
    chain
        .iter()
        .flat_map(|focus| {
            action::catalog()
                .filter(move |entry| entry.action.focus() == *focus)
                .filter(|entry| entry.defaults.contains(&written))
        })
        .collect()
}

#[test]
fn no_default_key_is_shared_along_a_chain_except_by_the_designed_decline_pairs() {
    let mut keys: Vec<&str> = action::catalog()
        .flat_map(|entry| entry.defaults.iter().copied())
        .collect();
    keys.sort_unstable();
    keys.dedup();

    for (chain, designed_pairs) in chains() {
        for written in &keys {
            let found: Vec<(Focus, &str)> = holders(&chain, written)
                .iter()
                .map(|entry| (entry.action.focus(), entry.id))
                .collect();
            match designed_pairs.iter().find(|(shared, _)| shared == written) {
                Some((_, designed)) => assert_eq!(found, *designed, "{written} in {chain:?}"),
                None => assert!(found.len() <= 1, "{written} is bound in {found:?}"),
            }
        }
    }
}

#[test]
fn no_default_key_is_given_to_two_actions_of_one_focus() {
    for focus in Focus::ALL {
        let mut seen = Vec::new();
        for entry in action::catalog().filter(|entry| entry.action.focus() == focus) {
            for written in entry.defaults {
                assert!(!seen.contains(written), "{written} twice in [{focus}]");
                seen.push(written);
            }
        }
    }
}

#[test]
fn every_default_is_a_key_that_parses_and_is_no_text() {
    for Entry { id, defaults, .. } in action::catalog() {
        for written in defaults {
            let parsed: Result<Key, _> = written.parse();
            assert!(parsed.is_ok(), "{id}: {written}");
            assert_eq!(
                parsed.unwrap().to_string(),
                *written,
                "{id} is written canonically"
            );
        }
    }
}

fn all_chains() -> Vec<Vec<Focus>> {
    let mut all: Vec<Vec<Focus>> = chains().into_iter().map(|(chain, _)| chain).collect();
    all.push(main_draft(false).to_vec());
    all
}

fn pool() -> Vec<&'static str> {
    let mut pool: Vec<&str> = action::catalog()
        .flat_map(|entry| entry.defaults.iter().copied())
        .collect();
    pool.extend([
        "ctrl+x",
        "alt+x",
        "ctrl+enter",
        "f5",
        "super+c",
        "ctrl+shift+p",
    ]);
    pool
}

proptest! {
    /// Whatever declines: a key is offered to the actions bound to it, innermost Focus first,
    /// up to the first that acts, and goes untaken when none does.
    #[test]
    fn a_key_falls_outward_through_the_actions_that_decline(
        written in prop::sample::select(pool()),
        chain in prop::sample::select(all_chains()),
        declining in prop::collection::vec(any::<bool>(), action::catalog().count()),
    ) {
        let declines = |action: KeyAction| {
            declining[action::catalog().position(|entry| entry.action == action).unwrap()]
        };
        let bound: Vec<KeyAction> = holders(&chain, written).iter().map(|entry| entry.action).collect();
        let first_to_act = bound.iter().position(|action| !declines(*action));
        let expected_offers = &bound[..first_to_act.map_or(bound.len(), |index| index + 1)];

        let mut offered = Vec::new();
        let taken = Keymap::default().route(&chain, key(written), |action| {
            offered.push(action);
            if declines(action) { Reaction::Declines } else { Reaction::Acts(()) }
        });

        prop_assert_eq!(offered, expected_offers);
        prop_assert_eq!(taken.is_some(), first_to_act.is_some());
    }
}
