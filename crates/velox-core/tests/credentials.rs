//! Credentials: the store, what providers are sent, and renewal.

#![cfg(test)]

use std::os::unix::fs::PermissionsExt as _;

use velox_core::{
    Config, Core, CredentialError, CredentialStore, Event, Registry, RunError, RunOutcome, Session,
    StartError,
};
use velox_protocol::{Credential, ProviderError, ProviderErrorKind};
use velox_test_fakes::{
    Harness, RENEWED_API_KEY, UNRENEWABLE_API_KEY, collect, environment, keyed_fake_plugin,
    no_credentials,
};

fn key(key: &str) -> Credential {
    Credential::api_key(key)
}

fn rejected() -> ProviderError {
    ProviderError::new(ProviderErrorKind::Auth, "bad key")
}

mod the_store {
    use super::*;

    #[test]
    fn is_written_readable_by_its_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("credentials.json");
        let store = CredentialStore::new(&path);

        store.put("openrouter", key("sk-1")).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn stays_owner_only_when_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        let store = CredentialStore::new(&path);
        store.put("a", key("1")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        store.put("b", key("2")).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn keeps_one_credential_per_provider() {
        let dir = tempfile::tempdir().unwrap();
        let store = CredentialStore::new(dir.path().join("credentials.json"));

        store.put("a", key("1")).unwrap();
        store.put("b", key("2")).unwrap();
        store.put("a", key("3")).unwrap();

        assert_eq!(store.get("a").unwrap(), Some(key("3")));
        assert_eq!(store.get("b").unwrap(), Some(key("2")));
        assert_eq!(store.get("c").unwrap(), None);
    }

    #[test]
    fn reads_a_hand_written_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        std::fs::write(&path, r#"{"openrouter": {"api_key": "sk-1"}}"#).unwrap();

        let stored = CredentialStore::new(path).get("openrouter").unwrap();

        assert_eq!(stored.unwrap().as_api_key(), Some("sk-1"));
    }

    #[test]
    fn refuses_a_file_that_is_not_a_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        std::fs::write(&path, "[1, 2]").unwrap();

        let error = CredentialStore::new(path).get("a").unwrap_err();

        assert!(matches!(error, CredentialError::Corrupt { .. }), "{error}");
    }
}

#[tokio::test]
async fn a_provider_that_needs_a_key_cannot_start_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n",
    )
    .unwrap();
    let config = Config::load(&path).unwrap();
    let registry = Registry::new().with("fake", keyed_fake_plugin().0);

    let error = Core::start(
        config,
        registry,
        environment(),
        Session::ephemeral(),
        no_credentials(),
    )
    .await
    .err()
    .unwrap();

    assert!(
        matches!(
            error,
            StartError::Credentials(CredentialError::Missing { .. })
        ),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "no credential for fake: run `velox login fake`, or /login in the TUI"
    );
}

#[tokio::test]
async fn the_stored_credential_goes_to_the_provider_with_every_request() {
    let mut harness = Harness::keyed(key("sk-1")).await;

    for _ in 0..2 {
        let events = harness.submit("hi").unwrap();
        let pending = harness.provider.next_request().await.unwrap();
        assert_eq!(pending.credential(), Some(&key("sk-1")));
        pending.finish();
        collect(events).await;
    }
}

#[tokio::test]
async fn a_credential_about_to_expire_is_renewed_before_it_is_used() {
    let mut expired = key("old");
    expired.expires_at = Some(1);
    let mut harness = Harness::keyed(expired).await;

    let events = harness.submit("hi").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    assert_eq!(pending.credential(), Some(&key(RENEWED_API_KEY)));
    assert_eq!(harness.stored_credential(), Some(key(RENEWED_API_KEY)));
    pending.finish();
    collect(events).await;
}

#[tokio::test(start_paused = true)]
async fn a_rejected_credential_is_renewed_once_and_the_request_tried_again_at_once() {
    let mut harness = Harness::keyed(key("old")).await;
    let started = tokio::time::Instant::now();

    let events = harness.submit("hi").unwrap();
    harness
        .provider
        .next_request()
        .await
        .unwrap()
        .fail(rejected());
    let pending = harness.provider.next_request().await.unwrap();
    assert_eq!(pending.credential(), Some(&key(RENEWED_API_KEY)));
    pending.finish();
    collect(events).await;

    assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    assert_eq!(harness.stored_credential(), Some(key(RENEWED_API_KEY)));
}

#[tokio::test(start_paused = true)]
async fn a_credential_rejected_after_renewal_ends_the_run() {
    let mut harness = Harness::keyed(key("old")).await;

    let events = harness.submit("hi").unwrap();
    for _ in 0..2 {
        harness
            .provider
            .next_request()
            .await
            .unwrap()
            .fail(rejected());
    }
    let events = collect(events).await;

    assert_eq!(harness.provider.recorded().await.len(), 2);
    let Some(Event::RunEnd(RunOutcome::Failed(RunError::Credential(reason)))) = events.last()
    else {
        panic!("the run did not fail on its credential: {events:?}");
    };
    assert!(reason.contains(&rejected().to_string()), "{reason}");
    assert!(reason.contains("`velox login fake`"), "{reason}");
}

#[tokio::test(start_paused = true)]
async fn a_credential_that_cannot_be_renewed_ends_the_run_saying_both_things() {
    let mut harness = Harness::keyed(key(UNRENEWABLE_API_KEY)).await;

    let events = harness.submit("hi").unwrap();
    harness
        .provider
        .next_request()
        .await
        .unwrap()
        .fail(rejected());
    let events = collect(events).await;

    assert_eq!(harness.provider.recorded().await.len(), 1);
    let Some(Event::RunEnd(RunOutcome::Failed(RunError::Credential(message)))) = events.last()
    else {
        panic!("expected a credential failure, got {events:?}");
    };
    assert!(message.contains("bad key"), "{message}");
    assert!(
        message.contains("could not renew the credential for fake"),
        "{message}"
    );
}
