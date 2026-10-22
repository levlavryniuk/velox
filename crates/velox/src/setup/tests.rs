//! The wizard's flow, driven by a script of what the user does, against real and fake plugins.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;

use velox_core::{
    Cancel, Config, CredentialStore, ModelChoice, Registry, Selection, Setup, Ui, UiEvent,
};
use velox_protocol::{Answer, Credential, Dialog, ThinkingLevel};
use velox_test_fakes::{IDP, LOGIN_ID, login_plugin};

use super::wizard::{Interface, Stop};
use super::{configure, current_config};
use crate::plugins::ProviderPlugin;

/// One thing the user does, in the order the wizard asks.
#[derive(Debug)]
enum Do {
    Select(usize),
    Confirm(bool),
    Input(&'static str),
    Secret(&'static str),
    Model(&'static str, ThinkingLevel),
    Cancel,
}

/// The user, as a script. A question nobody scripted fails the test.
struct User {
    script: VecDeque<Do>,
    asked: Vec<Dialog>,
    said: Vec<String>,
}

impl User {
    fn new(script: impl IntoIterator<Item = Do>) -> Self {
        Self {
            script: script.into_iter().collect(),
            asked: Vec::new(),
            said: Vec::new(),
        }
    }

    fn next(&mut self, wanted: &str) -> Do {
        let Some(next) = self.script.pop_front() else {
            panic!("nobody scripted an answer to: {wanted}");
        };
        next
    }

    fn reply(&mut self, dialog: &Dialog) -> Option<Answer> {
        self.asked.push(dialog.clone());
        match (dialog, self.next(dialog.title())) {
            (Dialog::Select { .. }, Do::Select(index)) => Some(Answer::Selected(index)),
            (Dialog::Confirm { .. }, Do::Confirm(yes)) => Some(Answer::Confirmed(yes)),
            (Dialog::Input { .. }, Do::Input(text)) | (Dialog::Secret { .. }, Do::Secret(text)) => {
                Some(Answer::Entered(text.to_owned()))
            }
            (_, Do::Cancel) => None,
            (dialog, other) => panic!("{other:?} does not answer {dialog:?}"),
        }
    }

    fn titles(&self) -> Vec<&str> {
        self.asked.iter().map(Dialog::title).collect()
    }
}

impl Interface for User {
    fn ask(&mut self, dialog: &Dialog) -> impl Future<Output = io::Result<Option<Answer>>> {
        std::future::ready(Ok(self.reply(dialog)))
    }

    fn choose_model(
        &mut self,
        choices: Vec<ModelChoice>,
        _current: Option<Selection>,
    ) -> impl Future<Output = io::Result<Option<Selection>>> {
        let chosen = match self.next("a model") {
            Do::Model(model, level) => {
                let offered: Vec<_> = choices
                    .iter()
                    .map(|choice| choice.reference.to_string())
                    .collect();
                let Some(chosen) = choices
                    .iter()
                    .find(|choice| choice.reference.to_string() == model)
                else {
                    panic!("{model} is not among {offered:?}");
                };
                Some(Selection {
                    model: chosen.reference.clone(),
                    level,
                })
            }
            Do::Cancel => None,
            other @ (Do::Select(_) | Do::Confirm(_) | Do::Input(_) | Do::Secret(_)) => {
                panic!("{other:?} does not choose a model")
            }
        };
        std::future::ready(Ok(chosen))
    }

    async fn serve<R>(
        &mut self,
        ui: &mut Ui,
        _cancel: &Cancel,
        work: impl Future<Output = R>,
    ) -> io::Result<R> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                done = &mut work => return Ok(done),
                event = ui.next() => match event {
                    UiEvent::Ask(request) => match self.reply(&request.dialog) {
                        Some(answer) => request.answer(answer),
                        None => request.cancel(),
                    },
                    UiEvent::Login { notice, .. } => self.said.push(format!("{notice:?}")),
                    UiEvent::Notify { text, .. } => self.said.push(text),
                    UiEvent::Status { .. } | UiEvent::Widget { .. } => {}
                },
            }
        }
    }

    fn note(&mut self, text: &str) -> io::Result<()> {
        self.said.push(text.to_owned());
        Ok(())
    }
}

/// A machine: a config file that may or may not exist yet, and a credential store.
struct Machine {
    dir: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("config/config.toml")
    }

    fn credentials(&self) -> CredentialStore {
        CredentialStore::new(self.dir.path().join("credentials.json"))
    }

    fn write_config(&self, source: &str) {
        let path = self.config_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }

    /// Runs the wizard over the plugins `offered` names, which the registry has.
    async fn run(&self, user: &mut User, offered: &[ProviderPlugin]) -> Result<String, Stop> {
        let registry = Registry::new().with(LOGIN_ID, login_plugin()).with(
            velox_plugin_openai_compat::ID,
            velox_plugin_openai_compat::plugin(),
        );
        let config = current_config(&self.config_path()).unwrap();
        let (setup, mut ui) = Setup::new(registry, self.credentials());
        configure(&self.config_path(), &config, &setup, &mut ui, user, offered).await?;
        Ok(std::fs::read_to_string(self.config_path()).unwrap())
    }
}

const IDP_PLUGIN: ProviderPlugin = ProviderPlugin {
    id: LOGIN_ID,
    label: "Idp",
};
const COMPAT_PLUGIN: ProviderPlugin = ProviderPlugin {
    id: velox_plugin_openai_compat::ID,
    label: "Compatible",
};

const API_KEY: usize = 1;

#[tokio::test]
async fn a_first_run_logs_in_and_writes_a_whole_config() {
    let machine = Machine::new();
    let mut user = User::new([
        Do::Select(0),
        Do::Select(API_KEY),
        Do::Secret("sk-123"),
        Do::Model("idp/idp-1", ThinkingLevel::Off),
    ]);

    let written = machine.run(&mut user, &[IDP_PLUGIN]).await.unwrap();

    insta::assert_snapshot!(written);
    assert_eq!(
        user.titles(),
        ["Provider", "Log in to idp with", "Enter idp API key"],
        "plugin dialogs and the wizard's own are asked in turn"
    );
    assert_eq!(
        machine.credentials().get(IDP).unwrap(),
        Some(Credential::api_key("sk-123"))
    );
    assert!(Config::load(&machine.config_path()).is_ok(), "{written}");
}

#[tokio::test]
async fn a_plugin_that_needs_config_has_it_asked_for_from_its_schema() {
    let machine = Machine::new();
    let mut user = User::new([
        Do::Select(0),
        Do::Input("ollama"),
        Do::Input("http://localhost:11434/v1"),
        Do::Input("llama3.2, qwen3"),
        Do::Confirm(false),
        Do::Model("ollama/llama3.2", ThinkingLevel::Off),
    ]);

    let written = machine.run(&mut user, &[COMPAT_PLUGIN]).await.unwrap();

    insta::assert_snapshot!(written);
    assert_eq!(
        user.titles(),
        [
            "Provider",
            "providers[1].id",
            "providers[1].base_url",
            "providers[1].models (comma-separated)",
            "Add another to providers?"
        ]
    );
    assert!(Config::load(&machine.config_path()).is_ok());
}

#[tokio::test]
async fn a_rerun_starts_from_the_current_choices_and_keeps_what_the_user_wrote() {
    let machine = Machine::new();
    machine.write_config(
        r#"# mine
model = "idp/old"   # was good
thinking = "low"

[retry]
attempts = 7

[[plugin]]
id = "files"

[[plugin]]
id = "shell"
enabled = false   # no shell for me

[[plugin]]
id = "linter"
source = { crate = "velox-plugin-lint", version = "0.2" }

[[plugin]]
id = "login"
hook_timeout = "3s"
"#,
    );
    machine
        .credentials()
        .put(IDP, Credential::api_key("sk-old"))
        .unwrap();
    // The provider in use is first in the list, and logging in again is not asked for.
    let mut user = User::new([
        Do::Select(0),
        Do::Confirm(false),
        Do::Model("idp/idp-1", ThinkingLevel::Off),
    ]);

    let written = machine
        .run(&mut user, &[COMPAT_PLUGIN, IDP_PLUGIN])
        .await
        .unwrap();

    insta::assert_snapshot!(written);
    let Some(Dialog::Select { options, .. }) = user.asked.first() else {
        panic!("the provider is asked first");
    };
    assert_eq!(options, &["Idp (current)", "Compatible"]);
    assert_eq!(
        machine.credentials().get(IDP).unwrap(),
        Some(Credential::api_key("sk-old")),
        "the credential that was there is kept"
    );
}

#[tokio::test]
async fn a_login_that_fails_is_offered_again() {
    let machine = Machine::new();
    let mut user = User::new([
        Do::Select(0),
        Do::Select(API_KEY),
        Do::Cancel,
        Do::Confirm(true),
        Do::Secret("sk-second"),
        Do::Model("idp/idp-1", ThinkingLevel::Off),
    ]);

    machine.run(&mut user, &[IDP_PLUGIN]).await.unwrap();

    assert!(
        user.said
            .iter()
            .any(|said| said.starts_with("Login failed")),
        "{:?}",
        user.said
    );
    assert_eq!(
        machine.credentials().get(IDP).unwrap(),
        Some(Credential::api_key("sk-second"))
    );
}

#[tokio::test]
async fn giving_up_on_a_login_leaves_nothing_to_choose_a_model_from() {
    let machine = Machine::new();
    let mut user = User::new([
        Do::Select(0),
        Do::Select(API_KEY),
        Do::Cancel,
        Do::Confirm(false),
    ]);

    let stop = machine.run(&mut user, &[IDP_PLUGIN]).await.unwrap_err();

    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert!(!machine.config_path().exists(), "nothing is written");
}

#[tokio::test]
async fn cancelling_a_question_ends_the_wizard_and_writes_nothing() {
    let machine = Machine::new();
    let mut user = User::new([Do::Cancel]);

    let stop = machine.run(&mut user, &[IDP_PLUGIN]).await.unwrap_err();

    assert_eq!(stop, Stop::Cancelled);
    assert!(!machine.config_path().exists());
}

#[tokio::test]
async fn config_the_plugin_refuses_is_reported_and_never_overwritten() {
    let machine = Machine::new();
    let source = "[[plugin]]\nid = \"openai-compat\"\n[plugin.config]\nproviders = []\nbogus = 1\n";
    machine.write_config(source);
    let mut user = User::new([Do::Select(0)]);

    let stop = machine.run(&mut user, &[COMPAT_PLUGIN]).await.unwrap_err();

    let Stop::Failed(message) = stop else {
        panic!("expected a failure");
    };
    assert!(message.contains("openai-compat"), "{message}");
    assert_eq!(
        std::fs::read_to_string(machine.config_path()).unwrap(),
        source
    );
}

#[tokio::test]
async fn a_number_that_is_not_one_is_asked_again() {
    // `providers` of a plugin whose schema wants a number is the compat `context_window`, which
    // is optional; the schema walk is exercised directly on a schema that needs one.
    let schema = serde_json::json!({
        "type": "object",
        "required": ["port", "tls", "mode"],
        "properties": {
            "port": { "type": "integer", "description": "The port." },
            "tls": { "type": "boolean" },
            "mode": { "enum": ["fast", "safe"] },
            "ignored": { "type": "string" }
        }
    });
    let mut user = User::new([
        Do::Input("eighty"),
        Do::Input("8080"),
        Do::Confirm(true),
        Do::Select(1),
    ]);

    let section = super::schema::fill(&schema, &mut user).await.unwrap();

    assert_eq!(
        section,
        serde_json::json!({"port": 8080, "tls": true, "mode": "safe"})
    );
    assert_eq!(user.said, ["port needs a whole number"]);
}
