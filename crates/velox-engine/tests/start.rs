//! Starting the Core: plugin loading, model selection, and what fails loudly.

#![cfg(test)]

use velox_engine::{Config, Core, Registry, Session, StartError};
use velox_protocol::ThinkingLevel;
use velox_test_fakes::{
    environment, fake_plugin, fake_plugin_named, no_credentials, plugin_requiring_config,
    plugin_with_unreachable_catalog, tools_plugin,
};

const MODEL: &str = "model = \"fake/fake-1\"\n";

fn config(source: &str) -> Config {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config::load(&path).unwrap()
}

async fn start(source: &str, registry: Registry) -> Result<Core, StartError> {
    Core::start(
        config(source),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
}

fn fake_registry() -> Registry {
    Registry::new().with("fake", fake_plugin().0)
}

#[tokio::test]
async fn starts_with_the_configured_model() {
    let core = start(
        &format!("{MODEL}[[plugin]]\nid = \"fake\"\n"),
        fake_registry(),
    )
    .await
    .unwrap();
    assert_eq!(core.warnings(), Vec::<String>::new());
}

#[tokio::test]
async fn a_warning_about_the_config_is_one_of_the_core() {
    let favourite = "[[favourite]]\nmodel = \"fake/fake-1\"\n";
    let source = format!("{MODEL}{favourite}{favourite}[[plugin]]\nid = \"fake\"\n");
    let core = start(&source, fake_registry()).await.unwrap();
    assert!(
        core.warnings()[0].contains("listed twice"),
        "{:?}",
        core.warnings()
    );
}

#[tokio::test]
async fn the_configured_thinking_level_is_where_the_model_starts() {
    let source = "model = \"fake/fake-2\"\nthinking = \"high\"\n[[plugin]]\nid = \"fake\"\n";
    let core = start(source, fake_registry()).await.unwrap();
    assert_eq!(core.selection().level, ThinkingLevel::High);
}

#[tokio::test]
async fn no_model_is_an_error() {
    let error = start("[[plugin]]\nid = \"fake\"\n", fake_registry())
        .await
        .err()
        .unwrap();
    assert!(matches!(error, StartError::NoModel), "{error}");
}

const UNKNOWN_MODEL: &str =
    "unknown model `fake/nope`: no loaded provider offers it; `vx models` lists what you can use";

#[tokio::test]
async fn a_provider_no_plugin_has_is_an_error_at_start() {
    let source = "model = \"ghost/nope\"\n[[plugin]]\nid = \"fake\"\n";
    let error = start(source, fake_registry()).await.err().unwrap();
    assert_eq!(
        error.to_string(),
        "unknown model `ghost/nope`: no loaded provider offers it; `vx models` lists what you can use"
    );
}

#[tokio::test]
async fn a_model_its_provider_does_not_list_is_found_out_once_the_provider_has_listed() {
    let source = "model = \"fake/nope\"\n[[plugin]]\nid = \"fake\"\n";
    let core = start(source, fake_registry()).await.unwrap();

    let error = core.await_model().await.unwrap_err();

    assert_eq!(error.to_string(), UNKNOWN_MODEL);
}

#[tokio::test]
async fn an_entry_that_is_not_a_first_party_plugin_is_an_error() {
    let source = format!("{MODEL}[[plugin]]\nid = \"ghost\"\n");
    let error = start(&source, fake_registry()).await.err().unwrap();
    assert!(matches!(error, StartError::UnknownPlugin { .. }), "{error}");
}

#[tokio::test]
async fn a_disabled_entry_is_not_loaded() {
    let source =
        format!("{MODEL}[[plugin]]\nid = \"ghost\"\nenabled = false\n[[plugin]]\nid = \"fake\"\n");
    start(&source, fake_registry()).await.unwrap();
}

#[tokio::test]
async fn an_entry_listed_twice_is_an_error() {
    let source = format!("{MODEL}[[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"fake\"\n");
    let error = start(&source, fake_registry()).await.err().unwrap();
    assert!(
        matches!(error, StartError::DuplicatePlugin { .. }),
        "{error}"
    );
}

#[tokio::test]
async fn a_plugin_reporting_another_id_is_an_error() {
    let source = format!("{MODEL}[[plugin]]\nid = \"alias\"\n");
    let registry = Registry::new().with("alias", fake_plugin().0);
    let error = start(&source, registry).await.err().unwrap();
    assert!(
        matches!(error, StartError::PluginIdMismatch { .. }),
        "{error}"
    );
}

#[tokio::test]
async fn an_invalid_plugin_config_fails_that_plugins_load() {
    let plugin = plugin_requiring_config("strict");
    let source = format!("{MODEL}[[plugin]]\nid = \"strict\"\n[plugin.config]\nextra = 1\n");
    let error = start(&source, Registry::new().with("strict", plugin))
        .await
        .err()
        .unwrap();
    let StartError::PluginLoad { id, source } = error else {
        panic!("expected PluginLoad");
    };
    assert_eq!(id, "strict");
    assert!(source.message.contains("unknown field `extra`"), "{source}");
}

#[tokio::test]
async fn a_later_plugin_contributing_the_same_provider_is_dropped_with_a_warning() {
    let rival = fake_plugin_named("rival").0;
    let registry = fake_registry().with("rival", rival);
    let source = format!("{MODEL}[[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"rival\"\n");
    let core = start(&source, registry).await.unwrap();
    assert_eq!(
        core.warnings(),
        ["plugin `rival`: provider `fake` dropped, plugin `fake` already contributes it"]
    );
}

#[tokio::test]
async fn a_selected_provider_that_cannot_list_models_fails_waiting_for_the_model() {
    let plugin = plugin_with_unreachable_catalog("broken");
    let source = format!("{MODEL}[[plugin]]\nid = \"broken\"\n");
    let core = start(&source, Registry::new().with("broken", plugin))
        .await
        .unwrap();

    let error = core.await_model().await.unwrap_err();

    assert_eq!(
        error.to_string(),
        "provider `fake` could not list its models: catalog unreachable"
    );
}

#[tokio::test]
async fn a_tool_name_offered_twice_keeps_the_first_plugin_and_warns() {
    let source = format!(
        "{MODEL}[[plugin]]\nid = \"first\"\n[[plugin]]\nid = \"second\"\n[[plugin]]\nid = \"fake\"\n"
    );
    let registry = fake_registry()
        .with("first", tools_plugin("first").0)
        .with("second", tools_plugin("second").0);

    let core = start(&source, registry).await.unwrap();

    let warnings = core.warnings();
    assert_eq!(warnings.len(), 8, "{warnings:?}");
    assert_eq!(
        warnings.first().map(String::as_str),
        Some("plugin `second`: tool `echo` dropped, plugin `first` already contributes it")
    );
}
