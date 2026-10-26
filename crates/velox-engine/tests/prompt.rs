//! The system prompt: Core base, then plugin sections in config order, rebuilt for every run.

#![cfg(test)]

use std::fmt::Write;

use velox_engine::{Config, Core, Event, Registry, Session};
use velox_test_fakes::{
    FakeProviderHandle, collect, counting_prompt_plugin, describe, environment,
    failing_prompt_plugin, fake_plugin, no_credentials, prompt_plugin, tools_plugin,
};

fn config(plugins: &[(&str, bool)]) -> Config {
    let mut source = String::from("model = \"fake/fake-1\"\n");
    for (id, enabled) in plugins {
        writeln!(source, "[[plugin]]\nid = \"{id}\"\nenabled = {enabled}").unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config::load(&path).unwrap()
}

/// A Core with the fake provider first, then `plugins` in the order given.
async fn start(plugins: &[(&str, bool)], registry: Registry) -> (Core, FakeProviderHandle) {
    let (fake, provider) = fake_plugin();
    let mut all = vec![("fake", true)];
    all.extend_from_slice(plugins);
    let registry = registry.with("fake", fake);
    let core = Core::start(
        config(&all),
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .unwrap();
    (core, provider)
}

/// Answers the run's one request and returns the system prompt it carried, plus the events.
async fn system_prompt_of_next_run(
    core: &Core,
    provider: &mut FakeProviderHandle,
) -> (String, Vec<Event>) {
    let events = core.submit("hi").unwrap();
    let pending = provider.next_request().await.unwrap();
    let system = pending.request().system.clone();
    pending.finish();
    (system, collect(events).await)
}

#[tokio::test]
async fn the_base_prompt_names_the_cwd_and_the_date() {
    let (core, mut provider) = start(&[], Registry::new()).await;

    let (system, _) = system_prompt_of_next_run(&core, &mut provider).await;

    assert!(system.starts_with("You are velox"), "{system}");
    assert!(system.contains("Current working directory: /work/project"));
    assert!(system.ends_with("Current date: 2026-10-17"));
}

#[tokio::test]
async fn sections_follow_the_base_in_config_order_not_registry_order() {
    let registry = Registry::new()
        .with("second", prompt_plugin("second", "SECOND"))
        .with("first", prompt_plugin("first", "FIRST"));
    let (core, mut provider) = start(&[("first", true), ("second", true)], registry).await;

    let (system, _) = system_prompt_of_next_run(&core, &mut provider).await;

    let (base, sections) = system.split_once("Current date: 2026-10-17").unwrap();
    assert!(base.starts_with("You are velox"));
    assert_eq!(sections, "\n\nFIRST\n\nSECOND");
}

#[tokio::test]
async fn disabling_a_plugin_removes_its_section() {
    let registry = Registry::new()
        .with("first", prompt_plugin("first", "FIRST"))
        .with("second", prompt_plugin("second", "SECOND"));
    let (core, mut provider) = start(&[("first", true), ("second", false)], registry).await;

    let (system, _) = system_prompt_of_next_run(&core, &mut provider).await;

    assert!(system.ends_with("\n\nFIRST"), "{system}");
    assert!(!system.contains("SECOND"));
}

#[tokio::test]
async fn the_hook_is_asked_again_at_every_run_start() {
    let registry = Registry::new().with("counter", counting_prompt_plugin("counter"));
    let (core, mut provider) = start(&[("counter", true)], registry).await;

    let (first, _) = system_prompt_of_next_run(&core, &mut provider).await;
    let (second, _) = system_prompt_of_next_run(&core, &mut provider).await;

    assert!(first.ends_with("\n\nrun 1"), "{first}");
    assert!(second.ends_with("\n\nrun 2"), "{second}");
}

#[tokio::test]
async fn one_prompt_serves_every_request_of_a_run() {
    let registry = Registry::new()
        .with("counter", counting_prompt_plugin("counter"))
        .with("tools", tools_plugin("tools").0);
    let (core, mut provider) = start(&[("counter", true), ("tools", true)], registry).await;

    let events = core.submit("hi").unwrap();
    let first = provider.next_request().await.unwrap();
    first.tool_call("c1", "echo", serde_json::json!({"text": "x"}));
    first.finish_tool_use();
    let second = provider.next_request().await.unwrap();
    second.finish();
    collect(events).await;

    assert_eq!(first.request().system, second.request().system);
}

#[tokio::test]
async fn a_failing_hook_leaves_its_sections_out_and_warns_without_stopping_the_run() {
    let registry = Registry::new()
        .with("broken", failing_prompt_plugin("broken"))
        .with("ok", prompt_plugin("ok", "OK"));
    let (core, mut provider) = start(&[("broken", true), ("ok", true)], registry).await;

    let (system, events) = system_prompt_of_next_run(&core, &mut provider).await;

    assert!(system.ends_with("\n\nOK"), "{system}");
    assert_eq!(
        events.iter().map(describe).collect::<Vec<_>>(),
        [
            "run_start",
            "warning plugin `broken`: system_prompt hook failed, its sections are left out of this run: no prompt today",
            "user",
            "assistant",
            "run_end completed",
        ]
    );
}
