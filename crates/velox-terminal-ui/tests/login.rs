//! `/login` and `/logout` in the interactive Front-end: provider and method pickers, what a
//! provider shows and asks while the user signs in, and what is left on screen after.

#![cfg(test)]

mod common;

use crossterm::event::KeyCode;
use velox_engine::{Preset, PresetKind};
use velox_protocol::Credential;
use velox_terminal_ui::Options;
use velox_test_fakes::{AUTH_URL, Harness, IDP, IDP_MODEL, LOGIN_ID, credential_for, login_plugin};

use common::{Shot, Type, Wait, command, enter, key, options, play, quit, silent};

async fn harness() -> Harness {
    Harness::with_plugins(vec![(LOGIN_ID, login_plugin())]).await
}

#[tokio::test]
async fn an_oauth_login_shows_the_page_opens_it_and_asks_for_the_code() {
    let mut harness = harness().await;
    let mut steps = command("/login");
    steps.extend([
        Shot("providers"),
        enter(),
        Wait(100),
        Shot("methods"),
        enter(),
        Wait(300),
    ]);
    steps.extend([Shot("code"), Type("abc"), enter(), Wait(300), Shot("done")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    insta::assert_snapshot!("login_providers", pictures.of("providers"));
    insta::assert_snapshot!("login_methods", pictures.of("methods"));
    insta::assert_snapshot!("login_code", pictures.of("code"));
    insta::assert_snapshot!("login_done", pictures.of("done"));
    assert_eq!(pictures.of("browser"), AUTH_URL);
    assert_eq!(
        harness.stored_credential_of(IDP),
        Some(credential_for("abc"))
    );
}

#[tokio::test]
async fn an_api_key_is_typed_as_dots_and_stored() {
    let mut harness = harness().await;
    let mut steps = command("/login");
    steps.extend([enter(), Wait(100), key(KeyCode::Down), enter(), Wait(300)]);
    steps.extend([
        Type("sk-secret"),
        Shot("typing"),
        enter(),
        Wait(300),
        Shot("done"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let typing = pictures.of("typing");
    insta::assert_snapshot!("login_secret", typing);
    assert!(!typing.contains("sk-secret"), "{typing}");
    assert!(
        pictures.of("done").contains("Logged in to idp"),
        "{}",
        pictures.of("done")
    );
    assert_eq!(
        harness.stored_credential_of(IDP),
        Some(Credential::api_key("sk-secret"))
    );
}

#[tokio::test]
async fn escape_in_a_prompt_gives_up_the_login() {
    let mut harness = harness().await;
    let mut steps = command("/login");
    steps.extend([
        enter(),
        Wait(100),
        enter(),
        Wait(300),
        key(KeyCode::Esc),
        Wait(300),
        Shot("gave_up"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let gave_up = pictures.of("gave_up");
    assert!(gave_up.contains("Login cancelled"), "{gave_up}");
    assert!(!gave_up.contains("Code from the page"), "{gave_up}");
    assert_eq!(harness.stored_credential_of(IDP), None);
}

#[tokio::test]
async fn logout_offers_the_providers_with_a_credential_and_forgets_the_one_chosen() {
    let mut harness = harness().await;
    let mut steps = command("/logout");
    steps.extend([Shot("nobody")]);
    steps.extend(command("/login"));
    steps.extend([
        enter(),
        Wait(100),
        key(KeyCode::Down),
        enter(),
        Wait(300),
        Type("sk-1"),
        enter(),
        Wait(300),
    ]);
    steps.extend(command("/logout"));
    steps.extend([Shot("providers"), enter(), Wait(200), Shot("done")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("nobody")
            .contains("you are not logged in to any provider"),
        "{}",
        pictures.of("nobody")
    );
    insta::assert_snapshot!("logout_providers", pictures.of("providers"));
    assert!(
        pictures.of("done").contains("Logged out of idp"),
        "{}",
        pictures.of("done")
    );
    assert_eq!(harness.stored_credential_of(IDP), None);
}

/// A config with a comment of the user's, which loads the fake provider and nothing else.
const CONFIG: &str = "# my config\nmodel = \"fake/fake-1\"\n\n[[plugin]]\nid = \"fake\"\n";

const IDP_PRESET: Preset = Preset {
    plugin: LOGIN_ID,
    label: "Idp (test)",
    kind: PresetKind::Plugin,
};

/// Options whose config file is in `dir` and holds [`CONFIG`], offering `presets`.
fn options_with(dir: &tempfile::TempDir, presets: Vec<Preset>) -> Options {
    let path = dir.path().join("config.toml");
    std::fs::write(&path, CONFIG).unwrap();
    Options {
        config_path: Some(path),
        presets,
        ..options()
    }
}

#[tokio::test]
async fn a_preset_is_set_up_in_the_config_then_logged_in_to_and_its_models_listed() {
    let mut harness = harness().await;
    let dir = tempfile::tempdir().unwrap();
    let options = options_with(&dir, vec![IDP_PRESET]);
    // The harness starts with everything on; this config has the provider only.
    let mut steps = command("/reload");
    steps.extend(command("/login"));
    steps.extend([
        Shot("presets"),
        enter(),
        Wait(400),
        Shot("methods"),
        key(KeyCode::Down),
        enter(),
        Wait(300),
        Type("sk-1"),
        enter(),
        Wait(300),
        Shot("done"),
    ]);
    steps.extend(command("/model"));
    steps.extend([Shot("models")]);
    steps.extend([key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    insta::assert_snapshot!("login_presets", pictures.of("presets"));
    assert!(
        pictures.of("methods").contains("Log in to idp with"),
        "{}",
        pictures.of("methods")
    );
    assert!(
        pictures.of("done").contains("Logged in to idp"),
        "{}",
        pictures.of("done")
    );
    assert!(
        pictures
            .of("models")
            .contains(&format!("{IDP}/{IDP_MODEL}")),
        "{}",
        pictures.of("models")
    );
    assert_eq!(
        harness.stored_credential_of(IDP),
        Some(Credential::api_key("sk-1"))
    );
    insta::assert_snapshot!(
        "login_presets_config",
        std::fs::read_to_string(dir.path().join("config.toml")).unwrap()
    );
}

#[tokio::test]
async fn a_provider_the_config_has_is_listed_once_and_not_as_a_preset() {
    let mut harness = harness().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        format!(
            "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"{LOGIN_ID}\"\n"
        ),
    )
    .unwrap();
    let options = Options {
        config_path: Some(path),
        presets: vec![IDP_PRESET],
        ..options()
    };
    let mut steps = command("/login");
    steps.extend([Shot("providers"), key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    let providers = pictures.of("providers");
    assert!(providers.contains("idp"), "{providers}");
    assert!(!providers.contains("Idp (test)"), "{providers}");
}

#[tokio::test]
async fn a_config_that_will_not_load_with_the_provider_is_left_as_it_was() {
    let mut harness = harness().await;
    let dir = tempfile::tempdir().unwrap();
    let options = options_with(
        &dir,
        vec![Preset {
            plugin: "no-such-plugin",
            label: "Ghost",
            kind: PresetKind::Plugin,
        }],
    );
    let mut steps = command("/reload");
    steps.extend(command("/login"));
    steps.extend([enter(), Wait(300), Shot("failed")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    assert!(
        pictures.of("failed").contains("not set up"),
        "{}",
        pictures.of("failed")
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
        CONFIG
    );
}

#[tokio::test]
async fn an_endpoint_the_user_names_is_added_to_the_plugins_providers() {
    let mut harness = harness().await;
    let dir = tempfile::tempdir().unwrap();
    let options = options_with(
        &dir,
        vec![Preset {
            plugin: LOGIN_ID,
            label: "Other endpoint",
            kind: PresetKind::Custom,
        }],
    );
    let mut steps = command("/reload");
    steps.extend(command("/login"));
    steps.extend([
        enter(),
        Wait(200),
        Shot("name"),
        Type("mine"),
        enter(),
        Wait(200),
        Shot("address"),
        Type("http://localhost:8000/v1"),
        enter(),
        Wait(400),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    assert!(
        pictures.of("name").contains("Name of the provider"),
        "{}",
        pictures.of("name")
    );
    assert!(
        pictures.of("address").contains("Base URL"),
        "{}",
        pictures.of("address")
    );
    insta::assert_snapshot!(
        "login_custom_endpoint_config",
        std::fs::read_to_string(dir.path().join("config.toml")).unwrap()
    );
}

#[tokio::test]
async fn naming_a_provider_the_config_has_already_is_refused_and_says_so() {
    let mut harness = harness().await;
    let dir = tempfile::tempdir().unwrap();
    let options = options_with(
        &dir,
        vec![Preset {
            plugin: LOGIN_ID,
            label: "Other endpoint",
            kind: PresetKind::Custom,
        }],
    );
    let mut steps = command("/reload");
    steps.extend(command("/login"));
    steps.extend([
        enter(),
        Wait(200),
        Type("mine"),
        enter(),
        Wait(200),
        Type("http://localhost:8000/v1"),
        enter(),
        Wait(400),
    ]);
    // The same name again.
    steps.extend(command("/login"));
    steps.extend([
        key(KeyCode::Down),
        key(KeyCode::Down),
        enter(),
        Wait(200),
        Type("mine"),
        enter(),
        Wait(200),
        Type("http://localhost:9/v1"),
        enter(),
        Wait(400),
        Shot("again"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    assert!(
        pictures.of("again").contains("has a provider called mine"),
        "{}",
        pictures.of("again")
    );
}
