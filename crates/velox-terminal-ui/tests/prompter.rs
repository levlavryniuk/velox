//! The prompter: the dialogs of the setup wizard, drawn on a virtual terminal.

#![cfg(test)]

#[path = "common/keys.rs"]
mod keys;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc::{self, UnboundedSender};
use velox_engine::{AuthError, Cancel, CredentialStore, Registry, Selection, Setup, Ui};
use velox_protocol::{Answer, AuthMethod, Dialog, ProviderErrorKind, ThinkingLevel};
use velox_terminal_ui::{BundledTheme, DIALOG_KINDS, Keymap, Prompter, Theme};
use velox_test_fakes::{AUTH_URL, Emulator, Harness, IDP, LOGIN_ID, credential_for, login_plugin};

use keys::{Keys, SIZE, calm};

/// The user's side of a prompter: the keyboard and the screen.
struct User {
    keys: UnboundedSender<Event>,
    screen: Emulator,
    opened: Arc<Mutex<Vec<String>>>,
}

fn setup_prompter() -> (Prompter<Keys, Emulator>, User) {
    setup_prompter_with(Keymap::default())
}

fn setup_prompter_with(keymap: Keymap) -> (Prompter<Keys, Emulator>, User) {
    let (keys, receiver) = mpsc::unbounded_channel();
    let keyboard = Keys::new(receiver);
    let opened = Arc::clone(&keyboard.opened);
    let screen = Emulator::new(SIZE.height, SIZE.width);
    let prompter = Prompter::with(keyboard, screen.clone(), SIZE, keymap);
    (
        prompter,
        User {
            keys,
            screen,
            opened,
        },
    )
}

/// The keymap `keybinds` describes.
fn keymap(keybinds: &str) -> Keymap {
    Keymap::parse(keybinds, std::path::Path::new("keybinds.toml")).unwrap()
}

impl User {
    fn press(&self, code: KeyCode) {
        self.send(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn press_with(&self, code: KeyCode, modifiers: KeyModifiers) {
        self.send(KeyEvent::new(code, modifiers));
    }

    /// The key `code` lifted, which a terminal that reports releases sends after the press.
    fn release(&self, code: KeyCode) {
        self.send(KeyEvent::new_with_kind(
            code,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
    }

    fn send(&self, key: KeyEvent) {
        self.keys.send(Event::Key(key)).unwrap();
    }

    fn type_in(&self, text: &str) {
        self.keys.send(Event::Paste(text.to_owned())).unwrap();
    }

    fn picture(&self) -> String {
        calm(&self.screen.transcript())
    }
}

fn provider_dialog() -> Dialog {
    Dialog::Select {
        title: "Provider".to_owned(),
        options: ["anthropic", "openai", "openai-compat"]
            .map(str::to_owned)
            .to_vec(),
    }
}

#[tokio::test]
async fn a_choice_is_made_with_the_arrows_and_remembered_above_the_next_question() {
    let (mut prompter, user) = setup_prompter();
    user.press(KeyCode::Down);
    user.press(KeyCode::Enter);

    let answer = prompter.ask(&provider_dialog()).await.unwrap();

    assert_eq!(answer, Some(Answer::Select { index: 1 }));
    insta::assert_snapshot!(user.picture());
}

/// The theme `source` is, the text of a theme file, on a terminal that declares true colour.
fn theme(source: &str) -> Theme {
    Theme::parse(
        source,
        std::path::Path::new("theme.toml"),
        Some("truecolor"),
    )
    .unwrap()
}

#[tokio::test]
async fn a_theme_is_chosen_from_the_list_that_starts_on_the_one_in_use() {
    let (mut prompter, user) = setup_prompter();
    user.type_in("alucard");
    user.press(KeyCode::Enter);

    let chosen = prompter
        .choose_theme(&theme("extends = \"nord\""))
        .await
        .unwrap();

    assert_eq!(chosen.map(BundledTheme::id), Some("dracula-light"));
    assert_eq!(user.picture(), "", "nothing is left on the screen");
}

#[tokio::test]
async fn the_theme_list_opens_on_the_theme_in_use_and_escape_gives_up_on_it() {
    let (mut prompter, user) = setup_prompter();
    user.press(KeyCode::Down);
    user.press(KeyCode::Esc);
    user.press(KeyCode::Enter);

    let given_up = prompter
        .choose_theme(&theme("extends = \"catppuccin-latte\""))
        .await
        .unwrap();
    let kept = prompter
        .choose_theme(&theme("extends = \"catppuccin-latte\""))
        .await
        .unwrap();

    assert!(given_up.is_none());
    assert_eq!(kept.map(BundledTheme::id), Some("catppuccin-latte"));
}

#[tokio::test]
async fn escape_gives_up_on_a_question() {
    let (mut prompter, user) = setup_prompter();
    user.press(KeyCode::Esc);

    let answer = prompter.ask(&provider_dialog()).await.unwrap();

    assert_eq!(answer, None);
    assert_eq!(user.picture(), "", "an unanswered question leaves no trace");
}

#[tokio::test]
async fn a_secret_is_masked_while_typed_and_never_repeated() {
    let (mut prompter, user) = setup_prompter();
    user.type_in("sk-secret");
    let dialog = Dialog::Secret {
        title: "API key".to_owned(),
    };
    let key = prompter.ask(&dialog);
    let looking = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let during = user.picture();
        user.press(KeyCode::Enter);
        during
    };

    let (answer, during) = tokio::join!(key, looking);

    assert_eq!(
        answer.unwrap(),
        Some(Answer::Secret {
            text: "sk-secret".to_owned()
        })
    );
    assert!(during.contains("•••••••••"), "{during}");
    assert!(!during.contains("sk-secret"), "{during}");
    assert!(!user.picture().contains("sk-secret"), "{}", user.picture());
}

#[tokio::test]
async fn a_confirm_answers_yes_on_y() {
    let (mut prompter, user) = setup_prompter();
    user.type_in("");
    user.keys
        .send(Event::Key(KeyEvent::new(
            KeyCode::Char('y'),
            KeyModifiers::NONE,
        )))
        .unwrap();
    let dialog = Dialog::Confirm {
        title: "Log in again?".to_owned(),
        message: None,
    };

    let answer = prompter.ask(&dialog).await.unwrap();

    assert_eq!(answer, Some(Answer::Confirm { confirmed: true }));
    assert!(
        user.picture().contains("Log in again?: yes"),
        "{}",
        user.picture()
    );
}

#[tokio::test]
async fn the_model_picker_goes_on_to_the_levels_of_a_model_that_reasons() {
    let harness = Harness::new().await;
    let (mut prompter, user) = setup_prompter();
    let choices = harness.core().models();
    assert_eq!(
        choices.len(),
        2,
        "the harness offers fake-1, then fake-2 that reasons"
    );
    let looking = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        user.press(KeyCode::Down);
        tokio::time::sleep(Duration::from_millis(50)).await;
        user.press(KeyCode::Enter);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let levels = user.picture();
        user.press(KeyCode::Down);
        user.press(KeyCode::Enter);
        levels
    };

    let (chosen, levels) = tokio::join!(prompter.choose_model(choices, None), looking);

    let chosen = chosen.unwrap().unwrap();
    assert_eq!(chosen.model.to_string(), "fake/fake-2");
    assert_eq!(chosen.level, ThinkingLevel::High);
    insta::assert_snapshot!("the_levels_of_the_model", levels);
}

#[tokio::test]
async fn a_model_that_does_not_reason_runs_at_the_only_level_it_has() {
    let harness = Harness::new().await;
    let (mut prompter, user) = setup_prompter();
    user.press(KeyCode::Enter);

    let chosen = prompter
        .choose_model(harness.core().models(), None)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(chosen.model.to_string(), "fake/fake-1");
    assert_eq!(chosen.level, ThinkingLevel::Off);
}

#[tokio::test]
async fn the_picker_starts_on_the_current_model_and_its_level() {
    let harness = Harness::new().await;
    let (mut prompter, user) = setup_prompter();
    let current = Selection {
        model: "fake/fake-2".parse().unwrap(),
        level: ThinkingLevel::High,
    };
    user.press(KeyCode::Enter);
    user.press(KeyCode::Enter);

    let chosen = prompter
        .choose_model(harness.core().models(), Some(current.clone()))
        .await
        .unwrap();

    assert_eq!(chosen, Some(current));
}

/// A setup host that has the login plugin, and where its credentials are kept.
fn login_setup() -> (Setup, Ui, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::new().with(LOGIN_ID, login_plugin());
    let store = CredentialStore::new(dir.path().join("credentials.json"));
    let (setup, ui) = Setup::new(registry, store, &DIALOG_KINDS);
    (setup, ui, dir)
}

#[tokio::test]
async fn a_login_shows_the_page_opens_it_and_asks_for_the_code() {
    let (setup, mut ui, dir) = login_setup();
    let plugin = setup.load(LOGIN_ID, serde_json::json!({})).await.unwrap();
    let (mut prompter, user) = setup_prompter();
    let cancel = Cancel::new();
    let login = setup.login(&plugin, IDP, &AuthMethod::OAuth, &cancel);
    let finishing = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let asking = user.picture();
        user.type_in("abc");
        user.press(KeyCode::Enter);
        asking
    };

    let (result, asking) = tokio::join!(prompter.serve(&mut ui, &cancel, login), finishing);

    result.unwrap().unwrap();
    insta::assert_snapshot!("the_code_is_asked_for", asking);
    insta::assert_snapshot!("the_login_afterwards", user.picture());
    assert_eq!(*user.opened.lock().unwrap(), [AUTH_URL]);
    let stored = CredentialStore::new(dir.path().join("credentials.json")).get(IDP);
    assert_eq!(stored.unwrap(), Some(credential_for("abc")));
}

#[tokio::test]
async fn escape_at_the_code_gives_up_the_login() {
    let (setup, mut ui, _dir) = login_setup();
    let plugin = setup.load(LOGIN_ID, serde_json::json!({})).await.unwrap();
    let (mut prompter, user) = setup_prompter();
    let cancel = Cancel::new();
    let login = setup.login(&plugin, IDP, &AuthMethod::OAuth, &cancel);
    let giving_up = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        user.press(KeyCode::Esc);
    };

    let (result, ()) = tokio::join!(prompter.serve(&mut ui, &cancel, login), giving_up);
    let result = result.unwrap();

    let Err(AuthError::Failed(cause)) = result else {
        panic!("the login should have been given up: {result:?}");
    };
    assert_eq!(cause.kind, ProviderErrorKind::Cancelled);
}

#[tokio::test]
async fn interrupted_waits_for_escape_and_ignores_other_keys() {
    let (mut prompter, user) = setup_prompter();
    user.type_in("noise");
    user.press(KeyCode::Enter);
    user.press(KeyCode::Esc);

    prompter.interrupted().await.unwrap();
}

#[tokio::test]
async fn a_prompter_follows_a_rebound_key_and_says_so_in_its_hint() {
    let (mut prompter, user) = setup_prompter_with(keymap("[picker]\nchoose = \"ctrl+j\"\n"));
    user.press(KeyCode::Down);
    user.press(KeyCode::Enter);
    let dialog = provider_dialog();
    let asking = prompter.ask(&dialog);
    let looking = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let during = user.picture();
        user.press_with(KeyCode::Char('j'), KeyModifiers::CONTROL);
        during
    };

    let (answer, during) = tokio::join!(asking, looking);

    assert_eq!(answer.unwrap(), Some(Answer::Select { index: 1 }));
    assert!(during.contains("ctrl+j choose"), "{during}");
    assert!(!during.contains("enter choose"), "{during}");
}

#[tokio::test]
async fn a_prompter_leaves_a_turned_off_key_out_of_its_hint_and_does_not_act_on_it() {
    let (mut prompter, user) = setup_prompter_with(keymap("[dialog]\ncancel = []\n"));
    user.press(KeyCode::Esc);
    user.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    user.press(KeyCode::Enter);
    let dialog = provider_dialog();
    let asking = prompter.ask(&dialog);
    let looking = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        user.picture()
    };

    let (answer, during) = tokio::join!(asking, looking);

    assert_eq!(
        answer.unwrap(),
        Some(Answer::Select { index: 0 }),
        "neither gave up"
    );
    assert!(!during.contains("cancel"), "{during}");
}

#[tokio::test]
async fn a_prompter_answers_a_confirmation_with_the_keys_of_the_confirm_focus() {
    let (mut prompter, user) = setup_prompter_with(keymap("[confirm]\nyes = \"o\"\nno = \"x\"\n"));
    user.press(KeyCode::Char('y'));
    user.press(KeyCode::Char('x'));
    let dialog = Dialog::Confirm {
        title: "Log in again?".to_owned(),
        message: None,
    };

    let answer = prompter.ask(&dialog).await.unwrap();

    assert_eq!(
        answer,
        Some(Answer::Confirm { confirmed: false }),
        "y was not an answer"
    );
}

#[tokio::test]
async fn a_prompter_ignores_the_release_of_a_key() {
    let (mut prompter, user) = setup_prompter();
    user.release(KeyCode::Enter);
    user.press(KeyCode::Down);
    user.press(KeyCode::Enter);

    let answer = prompter.ask(&provider_dialog()).await.unwrap();

    assert_eq!(answer, Some(Answer::Select { index: 1 }));
}

#[tokio::test]
async fn a_wait_with_no_question_gives_up_on_the_dialogs_cancel_key_and_no_other() {
    let (mut prompter, user) = setup_prompter_with(keymap("[dialog]\ncancel = \"ctrl+q\"\n"));
    user.press(KeyCode::Esc);
    user.release(KeyCode::Esc);

    let waiting = tokio::time::timeout(Duration::from_millis(100), prompter.interrupted()).await;
    assert!(waiting.is_err(), "escape no longer gives up");

    user.press_with(KeyCode::Char('q'), KeyModifiers::CONTROL);
    prompter.interrupted().await.unwrap();
}
