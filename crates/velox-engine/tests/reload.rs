//! `/reload`: the handshakes run again from a new config, and a config that fails changes nothing.

#![cfg(test)]

use velox_engine::{Cancel, Config, ReloadError, StartError, Submission};
use velox_test_fakes::{Harness, collect, commands_plugin, fake_selection};

fn config(source: &str) -> Config {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config::load(&path).unwrap()
}

const FAKE_ONLY: &str = "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n";

/// The names of the tools the next request offers.
async fn tools_of_next_run(harness: &mut Harness) -> Vec<String> {
    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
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
async fn what_the_new_config_leaves_out_is_gone_from_the_next_run() {
    let mut harness = Harness::new().await;
    assert!(
        tools_of_next_run(&mut harness)
            .await
            .contains(&"slow".to_owned())
    );

    let warnings = harness.core().reload(config(FAKE_ONLY)).await.unwrap();

    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(tools_of_next_run(&mut harness).await, Vec::<String>::new());
}

#[tokio::test]
async fn what_the_new_config_adds_appears() {
    let (plugin, log) = commands_plugin("cmds");
    let harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let without = "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n";
    harness.core().reload(config(without)).await.unwrap();
    assert!(
        harness
            .core()
            .run_command("echo", "", &Cancel::new())
            .await
            .is_err(),
        "the command went with its plugin"
    );

    let with = format!("{without}[[plugin]]\nid = \"cmds\"\n");
    harness.core().reload(config(&with)).await.unwrap();
    harness
        .core()
        .run_command("echo", "back", &Cancel::new())
        .await
        .unwrap();

    assert_eq!(log.entries(), ["cmds echo back"]);
}

#[tokio::test]
async fn a_plugin_that_fails_its_handshake_keeps_the_old_plugins_running() {
    let mut harness = Harness::new().await;
    let broken = format!("{FAKE_ONLY}[[plugin]]\nid = \"ghost\"\n");

    let error = harness.core().reload(config(&broken)).await.unwrap_err();

    assert!(
        matches!(error, ReloadError::Failed(StartError::UnknownPlugin { .. })),
        "{error}"
    );
    assert!(
        tools_of_next_run(&mut harness)
            .await
            .contains(&"slow".to_owned()),
        "the tools of the old config are still there"
    );
}

#[tokio::test]
async fn a_config_that_no_longer_offers_the_active_model_is_refused() {
    let harness = Harness::new().await;
    let no_provider = "model = \"fake/fake-1\"\n";

    let error = harness
        .core()
        .reload(config(no_provider))
        .await
        .unwrap_err();

    assert!(
        matches!(error, ReloadError::Failed(StartError::UnknownModel { .. })),
        "{error}"
    );
    assert_eq!(harness.core().model().unwrap().id, "fake-1");
}

#[tokio::test]
async fn the_active_model_and_level_survive() {
    let mut harness = Harness::new().await;
    let events = harness
        .submit(Submission::new("hi").with_selection(fake_selection(
            "fake-2",
            velox_protocol::ThinkingLevel::High,
        )))
        .unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    pending.finish();
    collect(events).await;

    harness.core().reload(config(FAKE_ONLY)).await.unwrap();

    let selection = harness.core().selection();
    assert_eq!(selection.model.to_string(), "fake/fake-2");
    assert_eq!(selection.level, velox_protocol::ThinkingLevel::High);
}

#[tokio::test]
async fn nothing_reloads_under_a_run() {
    let mut harness = Harness::new().await;
    let events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    let error = harness.core().reload(config(FAKE_ONLY)).await.unwrap_err();
    pending.finish();
    collect(events).await;

    assert!(matches!(error, ReloadError::Busy), "{error}");
}
