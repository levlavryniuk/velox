//! Setup: meeting a provider's plugin before there is a Core, logging in to it and listing what
//! it offers.

#![cfg(test)]

use serde_json::json;
use velox_engine::{Cancel, CredentialStore, Launch, Registry, Setup, StartError, Ui};
use velox_protocol::{AuthMethod, Credential, DialogKind};
use velox_test_fakes::{
    IDP, IDP_MODEL, LOGIN_ID, Respond, ScriptedUi, example_binary, fake_plugin, login_plugin,
    plugin_requiring_config,
};

fn setup(dir: &tempfile::TempDir) -> (Setup, Ui) {
    let registry = Registry::new()
        .with(LOGIN_ID, login_plugin())
        .with("strict", plugin_requiring_config("strict"))
        .with("fake", fake_plugin().0);
    Setup::new(
        registry,
        CredentialStore::new(dir.path().join("credentials.json")),
        &DialogKind::ALL,
    )
}

fn api_key() -> AuthMethod {
    AuthMethod::ApiKey {
        env_vars: vec!["IDP_API_KEY".to_owned()],
    }
}

#[tokio::test]
async fn a_plugin_that_needs_config_says_what_it_wants() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _ui) = setup(&dir);

    let Err(StartError::PluginLoad { source, .. }) = setup.load("strict", json!({})).await else {
        panic!("the plugin should have refused an empty section");
    };
    let schema = source
        .config_schema
        .expect("the refusal carries the schema");

    assert_eq!(schema["properties"]["needed"]["type"], "string", "{schema}");
    assert!(setup.load("strict", json!({"needed": "x"})).await.is_ok());
}

#[tokio::test]
async fn a_plugin_that_is_not_first_party_is_an_error() {
    let dir = tempfile::tempdir().unwrap();

    let (setup, _ui) = setup(&dir);
    let error = setup.load("ghost", json!({})).await.err().unwrap();

    assert!(matches!(error, StartError::UnknownPlugin { .. }), "{error}");
}

#[tokio::test]
async fn a_provider_offers_no_models_until_the_user_has_logged_in() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, ui) = setup(&dir);
    let plugin = setup.load(LOGIN_ID, json!({})).await.unwrap();
    let mut user = ScriptedUi::new(ui, [Respond::Secret("sk-123".to_owned())]);

    let before = setup.logins(&plugin).unwrap();
    assert_eq!(
        before
            .iter()
            .map(|login| (login.provider.as_str(), login.logged_in))
            .collect::<Vec<_>>(),
        [(IDP, false)]
    );
    assert_eq!(setup.models(&plugin).await.choices.len(), 0);

    user.serve(setup.login(&plugin, IDP, &api_key(), &Cancel::new()))
        .await
        .unwrap();

    assert!(setup.logins(&plugin).unwrap()[0].logged_in);
    let models = setup.models(&plugin).await;
    let offered: Vec<_> = models
        .choices
        .iter()
        .map(|choice| choice.reference.to_string())
        .collect();
    assert_eq!(offered, [format!("{IDP}/{IDP_MODEL}")]);
    assert_eq!(
        CredentialStore::new(dir.path().join("credentials.json"))
            .get(IDP)
            .unwrap(),
        Some(Credential::api_key("sk-123"))
    );
}

#[tokio::test]
async fn a_provider_that_needs_no_credential_offers_its_models_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _ui) = setup(&dir);
    let plugin = setup.load("fake", json!({})).await.unwrap();

    assert_eq!(setup.logins(&plugin).unwrap().len(), 0);
    assert_eq!(setup.models(&plugin).await.choices.len(), 2);
}

#[tokio::test]
async fn logging_in_to_a_provider_the_plugin_lacks_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _ui) = setup(&dir);
    let plugin = setup.load(LOGIN_ID, json!({})).await.unwrap();

    let error = setup
        .login(&plugin, "nope", &api_key(), &Cancel::new())
        .await
        .unwrap_err();

    assert_eq!(error.to_string(), "unknown provider `nope`");
}

#[tokio::test]
async fn an_executable_is_met_by_the_id_it_reports_and_then_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _ui) = setup(&dir);

    let manifest = setup
        .probe(&Launch::new(example_binary("fake-plugin")), json!({}))
        .await
        .unwrap();

    assert_eq!(manifest.id, "fake");
    assert_eq!(manifest.providers.len(), 1);
}

#[tokio::test]
async fn an_executable_that_speaks_another_protocol_major_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _ui) = setup(&dir);

    let error = setup
        .probe(
            &Launch::new(example_binary("rogue-plugin")),
            json!({"mode": "old_protocol"}),
        )
        .await
        .unwrap_err();

    assert!(error.to_string().contains("vx plugin update"), "{error}");
}

#[tokio::test]
async fn an_executable_that_is_not_there_cannot_be_met() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _ui) = setup(&dir);

    let error = setup
        .probe(&Launch::new(dir.path().join("missing")), json!({}))
        .await
        .unwrap_err();

    assert!(matches!(error, StartError::PluginSpawn { .. }), "{error}");
}
