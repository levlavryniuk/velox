//! Models are listed in the background: the Core starts at once, from the last list a provider
//! gave, and a run waits for the list only when it has nothing to go on.

#![cfg(test)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use tokio::time::timeout;
use velox_engine::{Config, Core, Environment, Event, Registry, RunOutcome, Session, UiEvent};
use velox_plugin::Plugin;
use velox_protocol::{DialogKind, Model, NotifyLevel};
use velox_test_fakes::{
    FakeProviderHandle, collect, environment, fake_plugin, gated_fake_plugin, no_credentials,
    plugin_with_unreachable_catalog,
};

/// How long a test waits for something that must happen.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long a test waits to see that something does not happen.
const A_WHILE: Duration = Duration::from_millis(100);

fn config(model: &str) -> Config {
    let source = format!("model = \"fake/{model}\"\n[[plugin]]\nid = \"fake\"\n");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config::load(&path).unwrap()
}

async fn start(model: &str, plugin: Arc<dyn Plugin>, cache: &Path) -> Core {
    let environment = Environment {
        cache_dir: Some(cache.to_owned()),
        ..environment()
    };
    let registry = Registry::new().with("fake", plugin);
    timeout(
        PATIENCE,
        Core::start(
            config(model),
            registry,
            environment,
            Session::ephemeral(),
            no_credentials(),
        ),
    )
    .await
    .expect("start does not wait for the provider's models")
    .unwrap()
}

/// A launch that lists at once, which leaves the models in the cache.
async fn a_launch_that_fills_the_cache(cache: &Path) {
    let core = start("fake-1", fake_plugin().0, cache).await;
    core.await_model().await.unwrap();
}

fn cached(cache: &Path) -> Vec<Model> {
    let file = cache.join("models").join("fake.json");
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

async fn next_request(provider: &mut FakeProviderHandle) -> velox_test_fakes::PendingRequest {
    timeout(PATIENCE, provider.next_request())
        .await
        .expect("a request arrives")
        .unwrap()
}

#[tokio::test]
async fn the_core_starts_while_a_provider_is_still_listing() {
    let cache = TempDir::new().unwrap();
    let (plugin, _provider, _gate) = gated_fake_plugin();

    let core = start("fake-1", plugin, cache.path()).await;

    assert!(core.model().is_none());
    assert_eq!(core.selection().model.to_string(), "fake/fake-1");
    assert_eq!(core.models().len(), 0);
}

#[tokio::test]
async fn a_prompt_with_nothing_cached_waits_for_the_listing() {
    let cache = TempDir::new().unwrap();
    let (plugin, mut provider, gate) = gated_fake_plugin();
    let core = start("fake-1", plugin, cache.path()).await;

    let events = core.submit("hi").unwrap();
    assert!(
        timeout(A_WHILE, provider.next_request()).await.is_err(),
        "the request went out before the model was known"
    );
    gate.open();

    let request = next_request(&mut provider).await;
    assert_eq!(request.request().model, "fake-1");
    request.finish();
    let events = collect(events).await;
    assert!(matches!(
        events.last(),
        Some(Event::RunEnd(RunOutcome::Completed))
    ));
    assert_eq!(core.model().unwrap().id, "fake-1");
}

#[tokio::test]
async fn an_abort_ends_the_wait_for_the_listing() {
    let cache = TempDir::new().unwrap();
    let (plugin, _provider, _gate) = gated_fake_plugin();
    let core = start("fake-1", plugin, cache.path()).await;
    let events = core.submit("hi").unwrap();

    core.abort();

    let events = timeout(PATIENCE, collect(events)).await.unwrap();
    assert!(matches!(
        events.last(),
        Some(Event::RunEnd(RunOutcome::Aborted))
    ));
}

#[tokio::test]
async fn a_listing_is_kept_for_the_next_launch() {
    let cache = TempDir::new().unwrap();

    a_launch_that_fills_the_cache(cache.path()).await;

    let ids: Vec<_> = cached(cache.path()).into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["fake-1", "fake-2"]);
}

#[tokio::test]
async fn a_warm_cache_gives_the_model_and_the_run_does_not_wait_for_the_listing() {
    let cache = TempDir::new().unwrap();
    a_launch_that_fills_the_cache(cache.path()).await;
    let (plugin, mut provider, _closed_gate) = gated_fake_plugin();

    let core = start("fake-2", plugin, cache.path()).await;

    assert_eq!(core.model().unwrap().id, "fake-2");
    assert_eq!(core.models().len(), 2);
    let events = core.submit("hi").unwrap();
    let request = next_request(&mut provider).await;
    request.finish();
    collect(events).await;
}

#[tokio::test]
async fn a_cache_without_the_selected_model_waits_for_the_listing_to_look_again() {
    let cache = TempDir::new().unwrap();
    a_launch_that_fills_the_cache(cache.path()).await;
    let only_first: Vec<_> = cached(cache.path()).into_iter().take(1).collect();
    std::fs::write(
        cache.path().join("models").join("fake.json"),
        serde_json::to_vec(&only_first).unwrap(),
    )
    .unwrap();
    let (plugin, _provider, gate) = gated_fake_plugin();
    let core = start("fake-2", plugin, cache.path()).await;
    assert!(core.model().is_none());

    gate.open();

    timeout(PATIENCE, core.await_model())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(core.model().unwrap().id, "fake-2");
}

#[tokio::test]
async fn a_listing_that_fails_is_reported_and_the_cached_models_stay_offered() {
    let cache = TempDir::new().unwrap();
    a_launch_that_fills_the_cache(cache.path()).await;

    let core = start(
        "fake-1",
        plugin_with_unreachable_catalog("fake"),
        cache.path(),
    )
    .await;

    let mut ui = core.take_ui(&DialogKind::ALL).unwrap();
    let UiEvent::Notify { level, text, .. } = timeout(PATIENCE, ui.next()).await.unwrap() else {
        panic!("expected a notice");
    };
    assert_eq!(level, NotifyLevel::Warning);
    assert_eq!(
        text,
        "provider `fake`: could not list models: catalog unreachable"
    );
    assert_eq!(core.models().len(), 2);
}
