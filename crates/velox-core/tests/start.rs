//! Starting the Core: plugin loading, model selection, and what fails loudly.

#![cfg(test)]

use std::future::Future;

use serde::Deserialize;
use velox_core::{Config, Core, Registry, StartError};
use velox_sdk::PluginBuilder;
use velox_test_fakes::{fake_plugin, fake_provider};

const MODEL: &str = "model = \"fake/fake-1\"\n";

fn config(source: &str) -> Config {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config::load(&path).unwrap()
}

async fn start(source: &str, registry: Registry) -> Result<Core, StartError> {
    Core::start(config(source), registry).await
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
async fn no_model_is_an_error() {
    let error = start("[[plugin]]\nid = \"fake\"\n", fake_registry())
        .await
        .err()
        .unwrap();
    assert!(matches!(error, StartError::NoModel), "{error}");
}

#[tokio::test]
async fn a_model_no_provider_offers_is_an_error() {
    let source = "model = \"fake/nope\"\n[[plugin]]\nid = \"fake\"\n";
    let error = start(source, fake_registry()).await.err().unwrap();
    assert_eq!(
        error.to_string(),
        "unknown model `fake/nope`: no loaded provider offers it"
    );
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
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Strict {
        #[serde(rename = "needed")]
        _needed: String,
    }
    let plugin = PluginBuilder::<Strict>::with_config("strict")
        .provider(fake_provider().0)
        .build();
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
    let rival = PluginBuilder::new("rival")
        .provider(fake_provider().0)
        .build();
    let registry = fake_registry().with("rival", rival);
    let source = format!("{MODEL}[[plugin]]\nid = \"fake\"\n[[plugin]]\nid = \"rival\"\n");
    let core = start(&source, registry).await.unwrap();
    assert_eq!(
        core.warnings(),
        ["plugin `rival`: provider `fake` dropped, plugin `fake` already contributes it"]
    );
}

#[tokio::test]
async fn a_selected_provider_that_cannot_list_models_fails_the_start_with_that_error() {
    struct Broken;
    impl velox_sdk::Provider for Broken {
        fn id(&self) -> &'static str {
            "fake"
        }
        fn models(
            &self,
            _cx: &velox_sdk::ProviderCx,
        ) -> impl Future<Output = Result<Vec<velox_sdk::Model>, velox_sdk::ProviderError>> + Send
        {
            std::future::ready(Err(velox_sdk::ProviderError::new(
                velox_sdk::ProviderErrorKind::Network,
                "catalog unreachable",
            )))
        }
        fn stream(
            &self,
            _request: velox_sdk::Request,
            _cx: &velox_sdk::ProviderCx,
            _sink: velox_sdk::EventSink,
        ) -> impl Future<Output = Result<(), velox_sdk::ProviderError>> + Send {
            std::future::ready(Ok(()))
        }
    }
    let plugin = PluginBuilder::new("broken").provider(Broken).build();
    let source = format!("{MODEL}[[plugin]]\nid = \"broken\"\n");

    let error = start(&source, Registry::new().with("broken", plugin))
        .await
        .err()
        .unwrap();

    assert_eq!(
        error.to_string(),
        "provider `fake` could not list its models: catalog unreachable"
    );
}
