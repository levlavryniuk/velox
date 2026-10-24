//! Linked plugins in the Core: a crate on disk is built where it lives when velox starts and
//! when it reloads, and a build that fails changes nothing.

#![cfg(test)]

use std::path::Path;

use tempfile::TempDir;
use velox_core::{Config, Core, Registry, ReloadError, Session, StartError};
use velox_test_fakes::{
    FakeProviderHandle, collect, environment, fake_plugin, no_credentials, write_raw_plugin,
};

/// A config with the fake provider and the plugin `lint`, linked from `source`.
fn config(dir: &Path, source: &Path) -> Config {
    let path = dir.join("config.toml");
    let text = format!(
        "model = \"fake/fake-1\"\n\n[[plugin]]\nid = \"fake\"\n\n\
         [[plugin]]\nid = \"lint\"\nsource = {{ path = {source:?} }}\n"
    );
    std::fs::write(&path, text).unwrap();
    Config::load(&path).unwrap()
}

/// A Core with the plugin `lint`, linked from a crate in `dir` that has the tool `check`.
async fn start(dir: &TempDir) -> (Core, FakeProviderHandle) {
    write_raw_plugin(&dir.path().join("lint"), "lint", "lint", "check");
    let (fake, provider) = fake_plugin();
    let registry = Registry::new()
        .with("fake", fake)
        .installed_in(dir.path().join("plugins"));
    let core = Core::start(
        config(dir.path(), &dir.path().join("lint")),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .unwrap();
    (core, provider)
}

/// The names of the tools the next request offers.
async fn tools_of_next_run(core: &Core, provider: &mut FakeProviderHandle) -> Vec<String> {
    let events = core.submit("hi").unwrap();
    let pending = provider.next_request().await.unwrap();
    let tools = pending
        .request()
        .tools
        .iter()
        .map(|tool| tool.name.clone())
        .collect();
    pending.finish();
    collect(events).await;
    tools
}

#[tokio::test]
async fn a_crate_is_built_where_it_lives_and_its_tools_are_offered() {
    let dir = TempDir::new().unwrap();

    let (core, mut provider) = start(&dir).await;

    assert_eq!(tools_of_next_run(&core, &mut provider).await, ["check"]);
}

#[tokio::test]
async fn a_reload_builds_the_edited_source_and_starts_the_new_plugin() {
    let dir = TempDir::new().unwrap();
    let (core, mut provider) = start(&dir).await;

    write_raw_plugin(&dir.path().join("lint"), "lint", "lint", "fix");
    let source = dir.path().join("lint");
    core.reload(config(dir.path(), &source)).await.unwrap();

    assert_eq!(tools_of_next_run(&core, &mut provider).await, ["fix"]);
}

#[tokio::test]
async fn a_build_that_fails_surfaces_as_a_load_error_and_keeps_the_previous_binary() {
    let dir = TempDir::new().unwrap();
    let (core, mut provider) = start(&dir).await;
    let source = dir.path().join("lint");
    let built = built_executables(dir.path());
    assert_eq!(built.len(), 1, "{built:?}");
    let before = std::fs::read(&built[0]).unwrap();

    std::fs::write(source.join("src/main.rs"), "fn main() { not rust }").unwrap();
    let error = core.reload(config(dir.path(), &source)).await.unwrap_err();

    let ReloadError::Failed(StartError::PluginBuild { id, .. }) = &error else {
        panic!("not a build error: {error}");
    };
    assert_eq!(id, "lint");
    let message = error.to_string();
    assert!(message.contains("could not build"), "{message}");
    assert_eq!(std::fs::read(&built[0]).unwrap(), before);
    assert_eq!(
        tools_of_next_run(&core, &mut provider).await,
        ["check"],
        "the plugin that was running still is"
    );
}

#[tokio::test]
async fn a_crate_that_cannot_be_built_stops_velox_from_starting() {
    let dir = TempDir::new().unwrap();
    let source = dir.path().join("lint");
    write_raw_plugin(&source, "lint", "lint", "check");
    std::fs::write(source.join("src/main.rs"), "fn main() { not rust }").unwrap();
    let (fake, _provider) = fake_plugin();
    let registry = Registry::new()
        .with("fake", fake)
        .installed_in(dir.path().join("plugins"));

    let error = Core::start(
        config(dir.path(), &source),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .err()
    .unwrap();

    assert!(matches!(error, StartError::PluginBuild { .. }), "{error}");
}

#[tokio::test]
async fn a_linked_plugin_needs_a_directory_to_build_in() {
    let dir = TempDir::new().unwrap();
    write_raw_plugin(&dir.path().join("lint"), "lint", "lint", "check");

    let error = Core::start(
        config(dir.path(), &dir.path().join("lint")),
        Registry::new().with("fake", fake_plugin().0),
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .err()
    .unwrap();

    assert!(matches!(error, StartError::NoPluginsDir { .. }), "{error}");
}

/// The executables in the shared target directory under `dir`.
fn built_executables(dir: &Path) -> Vec<std::path::PathBuf> {
    let debug = dir.join("plugins/.target/debug");
    std::fs::read_dir(debug)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().is_some_and(|name| name == "lint"))
        .collect()
}
