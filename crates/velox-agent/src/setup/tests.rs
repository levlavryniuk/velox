//! The wizard's flow, driven by a script of what the user does, against real and fake plugins.

use std::path::{Path, PathBuf};

use serde_json::json;
use velox_engine::{Config, CredentialStore, Endpoint, Preset, PresetKind, Registry, Setup};
use velox_protocol::{Credential, Dialog, ThinkingLevel};
use velox_terminal_ui::DIALOG_KINDS;
use velox_test_fakes::{IDP, LOGIN_ID, login_plugin};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{configure, current_config};
use crate::ask::Stop;
use crate::ask::script::{Do, User};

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

    fn theme_path(&self) -> PathBuf {
        self.dir.path().join("config/theme.toml")
    }

    /// Runs the wizard over the plugins `offered` names, which the registry has, with nowhere to
    /// save a theme.
    async fn run(&self, user: &mut User, offered: &[Preset]) -> Result<String, Stop> {
        self.run_saving_the_theme_in(user, offered, None).await
    }

    /// [`run`](Self::run) that saves the theme in `theme`, when there is a file for it.
    async fn run_saving_the_theme_in(
        &self,
        user: &mut User,
        offered: &[Preset],
        theme: Option<&Path>,
    ) -> Result<String, Stop> {
        let registry = Registry::new().with(LOGIN_ID, login_plugin()).with(
            velox_plugin_openai_compat::ID,
            velox_plugin_openai_compat::plugin(),
        );
        let config = current_config(&self.config_path()).unwrap();
        let (setup, mut ui) = Setup::new(registry, self.credentials(), &DIALOG_KINDS);
        configure(
            &self.config_path(),
            &config,
            &setup,
            &mut ui,
            user,
            offered,
            theme,
        )
        .await?;
        Ok(std::fs::read_to_string(self.config_path()).unwrap())
    }
}

const IDP_PLUGIN: Preset = Preset {
    plugin: LOGIN_ID,
    label: "Idp",
    kind: PresetKind::Plugin,
};
/// A plugin that wants config, which the wizard has the user fill in from its schema.
const COMPAT_PLUGIN: Preset = Preset {
    plugin: velox_plugin_openai_compat::ID,
    label: "Compatible",
    kind: PresetKind::Plugin,
};
const OTHER_ENDPOINT: Preset = Preset {
    plugin: velox_plugin_openai_compat::ID,
    label: "Other endpoint",
    kind: PresetKind::Custom,
};

const API_KEY: usize = 1;

/// The Extras by id, with the question about each, in the order the wizard asks them after the
/// model.
const ASKED_EXTRAS: [(&str, &str); 5] = [
    ("peers", "Peer change notices (Extra)"),
    ("web", "Web access (Extra)"),
    ("questionnaire", "Questionnaires (Extra)"),
    ("subagents", "Subagents (Extra)"),
    ("approval", "Approvals (Extra)"),
];

/// `answers`, then the answers that leave every Extra as it is: the first option, which is what
/// it is now.
fn with_extras_unchanged(answers: impl IntoIterator<Item = Do>) -> Vec<Do> {
    answers
        .into_iter()
        .chain(ASKED_EXTRAS.iter().map(|_| Do::Select(0)))
        .collect()
}

/// The titles of the dialogs `asked`, then the questions about the Extras.
fn then_extra_questions(asked: &[&'static str]) -> Vec<&'static str> {
    let questions = ASKED_EXTRAS.iter().map(|(_, question)| *question);
    asked.iter().copied().chain(questions).collect()
}

#[tokio::test]
async fn a_first_run_logs_in_and_writes_a_whole_config() {
    let machine = Machine::new();
    let mut user = User::new(with_extras_unchanged([
        Do::Select(0),
        Do::Select(API_KEY),
        Do::Secret("sk-123"),
        Do::Model("idp/idp-1", ThinkingLevel::Off),
    ]));

    let written = machine.run(&mut user, &[IDP_PLUGIN]).await.unwrap();

    insta::assert_snapshot!(written);
    assert_eq!(
        user.titles(),
        then_extra_questions(&["Provider", "Log in to idp with", "Enter idp API key"]),
        "plugin dialogs and the wizard's own are asked in turn"
    );
    assert_eq!(
        machine.credentials().get(IDP).unwrap(),
        Some(Credential::api_key("sk-123"))
    );
    assert!(Config::load(&machine.config_path()).is_ok(), "{written}");
}

/// Runs the wizard three times on one machine, answering the question about the Extra `id`
/// to turn it on, then to keep it on, then to turn it off, and checks its entry each time. The
/// other Extras are left as they are.
async fn an_extra_is_opt_in_and_a_rerun_can_keep_or_disable_it(id: &str) {
    let machine = Machine::new();
    machine
        .credentials()
        .put(IDP, Credential::api_key("sk-old"))
        .await
        .unwrap();
    for (choice, enabled) in [(1, true), (0, true), (1, false)] {
        let mut script = vec![
            Do::Select(0),
            Do::Confirm(false),
            Do::Model("idp/idp-1", ThinkingLevel::Off),
        ];
        script.extend(
            ASKED_EXTRAS
                .iter()
                .map(|(extra, _)| Do::Select(if *extra == id { choice } else { 0 })),
        );
        let mut user = User::new(script);

        machine.run(&mut user, &[IDP_PLUGIN]).await.unwrap();

        let config = Config::load(&machine.config_path()).unwrap();
        for (extra, _) in ASKED_EXTRAS {
            let entry = config.plugins.iter().find(|entry| entry.id == extra);
            let expected = extra == id && enabled;
            assert_eq!(entry.map(|entry| entry.enabled), Some(expected), "{extra}");
        }
    }
}

#[tokio::test]
async fn peers_is_opt_in_and_a_rerun_can_keep_or_disable_it() {
    an_extra_is_opt_in_and_a_rerun_can_keep_or_disable_it("peers").await;
}

#[tokio::test]
async fn web_is_opt_in_and_a_rerun_can_keep_or_disable_it() {
    an_extra_is_opt_in_and_a_rerun_can_keep_or_disable_it("web").await;
}

#[tokio::test]
async fn questionnaire_is_opt_in_and_a_rerun_can_keep_or_disable_it() {
    an_extra_is_opt_in_and_a_rerun_can_keep_or_disable_it("questionnaire").await;
}

#[tokio::test]
async fn subagents_is_opt_in_and_a_rerun_can_keep_or_disable_it() {
    an_extra_is_opt_in_and_a_rerun_can_keep_or_disable_it("subagents").await;
}

#[tokio::test]
async fn approval_is_opt_in_and_a_rerun_can_keep_or_disable_it() {
    an_extra_is_opt_in_and_a_rerun_can_keep_or_disable_it("approval").await;
}

#[tokio::test]
async fn the_web_question_says_where_queries_go_without_naming_a_service() {
    let machine = Machine::new();
    let mut user = User::new(answers_up_to_the_theme());

    machine.run(&mut user, &[IDP_PLUGIN]).await.unwrap();

    let note = user
        .said
        .iter()
        .find(|said| said.contains("web"))
        .expect("the web question comes with a note");
    assert!(
        note.contains("Search queries and page URLs go to free third-party web services"),
        "{note}"
    );
    let words: Vec<String> = note
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_owned)
        .collect();
    for vendor in ["keenable", "exa", "parallel"] {
        assert!(!words.iter().any(|word| word == vendor), "{note}");
    }
    let Some(Dialog::Select { options, .. }) = user
        .asked
        .iter()
        .find(|dialog| dialog.title() == "Web access (Extra)")
    else {
        panic!("the web question is asked");
    };
    assert_eq!(options, &["Off (default)", "On"]);
}

/// What a first run with the login plugin answers, up to the question about the theme.
fn answers_up_to_the_theme() -> Vec<Do> {
    with_extras_unchanged([
        Do::Select(0),
        Do::Select(API_KEY),
        Do::Secret("sk-123"),
        Do::Model("idp/idp-1", ThinkingLevel::Off),
    ])
}

#[tokio::test]
async fn the_theme_is_the_last_question_and_is_saved_in_the_theme_file() {
    let machine = Machine::new();
    let mut script = answers_up_to_the_theme();
    script.push(Do::Theme("catppuccin-latte"));
    let mut user = User::new(script);

    let written = machine
        .run_saving_the_theme_in(&mut user, &[IDP_PLUGIN], Some(&machine.theme_path()))
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(machine.theme_path()).unwrap(),
        "extends = \"catppuccin-latte\"\n"
    );
    assert_eq!(
        user.said.last().map(String::as_str),
        Some("Theme: Catppuccin Latte")
    );
    assert!(Config::load(&machine.config_path()).is_ok(), "{written}");
}

#[tokio::test]
async fn a_rerun_chooses_a_theme_without_losing_the_users_overrides_and_comments() {
    let machine = Machine::new();
    let source = "extends = \"nord\" # cool\n\n[colors]\naccent = \"#ff0000\"\n";
    std::fs::create_dir_all(machine.theme_path().parent().unwrap()).unwrap();
    std::fs::write(machine.theme_path(), source).unwrap();
    let mut script = answers_up_to_the_theme();
    script.push(Do::Theme("one-dark"));
    let mut user = User::new(script);

    machine
        .run_saving_the_theme_in(&mut user, &[IDP_PLUGIN], Some(&machine.theme_path()))
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(machine.theme_path()).unwrap(),
        source.replace("\"nord\"", "\"one-dark\"")
    );
}

#[tokio::test]
async fn giving_up_on_the_theme_leaves_no_theme_file_and_still_writes_the_config() {
    let machine = Machine::new();
    let mut script = answers_up_to_the_theme();
    script.push(Do::Cancel);
    let mut user = User::new(script);

    let written = machine
        .run_saving_the_theme_in(&mut user, &[IDP_PLUGIN], Some(&machine.theme_path()))
        .await
        .unwrap();

    assert!(!machine.theme_path().exists());
    assert!(Config::load(&machine.config_path()).is_ok(), "{written}");
}

#[tokio::test]
async fn a_theme_file_that_is_not_valid_is_left_alone_and_the_setup_goes_on_without_asking() {
    let machine = Machine::new();
    let broken = "[colors]\naccent = \"#12\"\n";
    std::fs::create_dir_all(machine.theme_path().parent().unwrap()).unwrap();
    std::fs::write(machine.theme_path(), broken).unwrap();
    let mut user = User::new(answers_up_to_the_theme());

    let written = machine
        .run_saving_the_theme_in(&mut user, &[IDP_PLUGIN], Some(&machine.theme_path()))
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(machine.theme_path()).unwrap(),
        broken
    );
    let said = user.said.join("\n");
    assert!(said.contains("Not asking for a theme"), "{said}");
    assert!(said.contains("theme.toml:2:10"), "{said}");
    assert!(Config::load(&machine.config_path()).is_ok(), "{written}");
}

#[tokio::test]
async fn a_theme_that_could_not_be_saved_is_said_and_asked_again() {
    use std::os::unix::fs::PermissionsExt;

    let machine = Machine::new();
    let directory = machine.dir.path().join("dotfiles");
    let theme = directory.join("theme.toml");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(&theme, "extends = \"nord\"\n").unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();
    let mut script = answers_up_to_the_theme();
    script.extend([Do::Theme("one-dark"), Do::Cancel]);
    let mut user = User::new(script);

    let written = machine
        .run_saving_the_theme_in(&mut user, &[IDP_PLUGIN], Some(&theme))
        .await
        .unwrap();

    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let said = user.said.join("\n");
    assert!(
        said.contains("the theme was not saved: could not write"),
        "{said}"
    );
    assert!(said.contains("Pick again"), "{said}");
    assert_eq!(
        std::fs::read_to_string(&theme).unwrap(),
        "extends = \"nord\"\n"
    );
    assert!(Config::load(&machine.config_path()).is_ok(), "{written}");
}

/// A server that serves `ids` as its models at `/v1/models`, where `authorization` is `Some`
/// only for a request that carries that header.
async fn models_endpoint(ids: &[&str], authorization: Option<&str>) -> MockServer {
    let server = MockServer::start().await;
    let data: Vec<_> = ids.iter().map(|id| json!({ "id": id })).collect();
    let mut mock = Mock::given(method("GET")).and(path("/v1/models"));
    if let Some(authorization) = authorization {
        mock = mock.and(header("authorization", authorization));
    }
    mock.respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data })))
        .mount(&server)
        .await;
    server
}

/// Text that lives as long as the process, for a script that wants what only a test knows.
fn leaked(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// What was written, with the address of the mock `server` made the same in every snapshot.
fn anonymised(written: &str, server: &MockServer) -> String {
    written.replace(&server.uri(), "http://[address]")
}

#[tokio::test]
async fn a_plugin_that_needs_config_has_it_asked_for_from_its_schema() {
    let machine = Machine::new();
    let server = models_endpoint(&["llama3.2", "qwen3"], None).await;
    let mut user = User::new(with_extras_unchanged([
        Do::Select(0),
        Do::Input("ollama"),
        Do::Input(leaked(format!("{}/v1", server.uri()))),
        Do::Confirm(false),
        Do::Confirm(false),
        Do::Model("ollama/llama3.2", ThinkingLevel::Off),
    ]));

    let written = machine.run(&mut user, &[COMPAT_PLUGIN]).await.unwrap();

    insta::assert_snapshot!(anonymised(&written, &server));
    assert_eq!(
        user.titles(),
        then_extra_questions(&[
            "Provider",
            "providers[1].id",
            "providers[1].base_url",
            "providers[1].requires_api_key",
            "Add another to providers?",
        ]),
        "the models are not asked for: the endpoint lists them"
    );
    assert!(Config::load(&machine.config_path()).is_ok());
}

#[tokio::test]
async fn an_endpoint_the_user_names_is_asked_only_for_its_name_and_address_and_wants_a_key() {
    let machine = Machine::new();
    let server = models_endpoint(&["big"], Some("Bearer sk-mine")).await;
    let mut user = User::new(with_extras_unchanged([
        Do::Select(0),
        Do::Input(" mine "),
        Do::Input(leaked(format!("{}/v1", server.uri()))),
        Do::Secret("sk-mine"),
        Do::Model("mine/big", ThinkingLevel::Off),
    ]));

    let written = machine.run(&mut user, &[OTHER_ENDPOINT]).await.unwrap();

    insta::assert_snapshot!(anonymised(&written, &server));
    assert_eq!(
        user.titles(),
        then_extra_questions(&[
            "Provider",
            "Name of the provider",
            "Base URL of its OpenAI-compatible API",
            "Enter mine API key",
        ])
    );
}

#[tokio::test]
async fn a_well_known_endpoint_is_logged_in_to_and_its_models_listed_without_asking_for_config() {
    let machine = Machine::new();
    let server = models_endpoint(&["vendor/big", "vendor/small"], Some("Bearer sk-or")).await;
    let router = Preset {
        plugin: velox_plugin_openai_compat::ID,
        label: "Router",
        kind: PresetKind::Endpoint(Endpoint {
            id: "router",
            base_url: leaked(format!("{}/v1", server.uri())),
            requires_api_key: true,
        }),
    };
    let mut user = User::new(with_extras_unchanged([
        Do::Select(0),
        Do::Secret("sk-or"),
        Do::Model("router/vendor/big", ThinkingLevel::Off),
    ]));

    let written = machine.run(&mut user, &[router]).await.unwrap();

    insta::assert_snapshot!(anonymised(&written, &server));
    assert_eq!(
        user.titles(),
        then_extra_questions(&["Provider", "Enter router API key",])
    );
    assert!(Config::load(&machine.config_path()).is_ok(), "{written}");
}

#[tokio::test]
async fn a_well_known_endpoint_joins_the_providers_the_user_already_has() {
    let machine = Machine::new();
    machine.write_config(
        r#"[[plugin]]
id = "openai-compat"

[[plugin.config.providers]]
id = "mine"
base_url = "http://localhost:1/v1"
requires_api_key = true
models = ["local-model"]
"#,
    );
    machine
        .credentials()
        .put("mine", Credential::api_key("sk-mine"))
        .await
        .unwrap();
    let server = models_endpoint(&["vendor/big"], None).await;
    let router = Preset {
        plugin: velox_plugin_openai_compat::ID,
        label: "Router",
        kind: PresetKind::Endpoint(Endpoint {
            id: "router",
            base_url: leaked(format!("{}/v1", server.uri())),
            requires_api_key: false,
        }),
    };
    let mut user = User::new(with_extras_unchanged([
        Do::Select(0),
        Do::Model("router/vendor/big", ThinkingLevel::Off),
    ]));

    let written = machine.run(&mut user, &[router]).await.unwrap();

    insta::assert_snapshot!(anonymised(&written, &server));
    assert_eq!(
        user.titles(),
        then_extra_questions(&["Provider",]),
        "the provider the user already logged in to is not asked about again"
    );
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
        .await
        .unwrap();
    // The provider in use is first in the list, and logging in again is not asked for.
    let mut user = User::new(with_extras_unchanged([
        Do::Select(0),
        Do::Confirm(false),
        Do::Model("idp/idp-1", ThinkingLevel::Off),
    ]));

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
    let mut user = User::new(with_extras_unchanged([
        Do::Select(0),
        Do::Select(API_KEY),
        Do::Cancel,
        Do::Confirm(true),
        Do::Secret("sk-second"),
        Do::Model("idp/idp-1", ThinkingLevel::Off),
    ]));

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
async fn the_schema_walk_asks_for_each_required_property_and_asks_again_for_a_bad_number() {
    // Walked directly: no first-party plugin needs a number, a flag or a choice.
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

    let section = crate::ask::schema::fill(&schema, &mut user).await.unwrap();

    assert_eq!(
        section,
        serde_json::json!({"port": 8080, "tls": true, "mode": "safe"})
    );
    assert_eq!(user.said, ["port needs a whole number"]);
}
