//! Credentials: the store, what providers are sent, and renewal.

#![cfg(test)]

use std::os::unix::fs::PermissionsExt as _;

use velox_engine::{
    Config, Core, CredentialError, CredentialStore, Event, Registry, RunError, RunOutcome, Session,
    StartError,
};
use velox_protocol::{Credential, ProviderError, ProviderErrorKind};
use velox_test_fakes::{
    FakeProviderHandle, Harness, RENEWED_API_KEY, RefreshGate, UNRENEWABLE_API_KEY, collect,
    environment, gated_refresh_fake_plugin, keyed_fake_plugin, no_credentials,
};

fn key(key: &str) -> Credential {
    Credential::api_key(key)
}

fn rejected() -> ProviderError {
    ProviderError::new(ProviderErrorKind::Auth, "bad key")
}

mod the_store {
    use super::*;

    #[tokio::test]
    async fn is_written_readable_by_its_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("credentials.json");
        let store = CredentialStore::new(&path);

        store.put("openrouter", key("sk-1")).await.unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test]
    async fn stays_owner_only_when_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        let store = CredentialStore::new(&path);
        store.put("a", key("1")).await.unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        store.put("b", key("2")).await.unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test]
    async fn keeps_one_credential_per_provider() {
        let dir = tempfile::tempdir().unwrap();
        let store = CredentialStore::new(dir.path().join("credentials.json"));

        store.put("a", key("1")).await.unwrap();
        store.put("b", key("2")).await.unwrap();
        store.put("a", key("3")).await.unwrap();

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

    /// Each writer is a store of its own on the same file, so they contend for the lock as two
    /// velox processes do.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn loses_no_credential_to_writers_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        let writers = ["a", "b", "c", "d"].map(|writer| {
            let store = CredentialStore::new(&path);
            tokio::spawn(async move {
                for n in 0..25 {
                    let provider = format!("{writer}{n}");
                    store.put(&provider, key(&provider)).await.unwrap();
                    if n % 5 == 0 {
                        store.remove(&provider).await.unwrap();
                    }
                }
            })
        });
        for writer in writers {
            writer.await.unwrap();
        }

        let store = CredentialStore::new(&path);
        for writer in ["a", "b", "c", "d"] {
            for n in 0..25 {
                let provider = format!("{writer}{n}");
                let expected = (n % 5 != 0).then(|| key(&provider));
                assert_eq!(store.get(&provider).unwrap(), expected, "{provider}");
            }
        }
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
        "no credential for fake: run `vx login fake`, or /login in the TUI"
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
    assert!(reason.contains("`vx login fake`"), "{reason}");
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

/// A Core whose provider does not answer a renewal until the gate is opened.
struct Gated {
    core: Core,
    provider: FakeProviderHandle,
    gate: RefreshGate,
    store: CredentialStore,
    _dir: tempfile::TempDir,
}

impl Gated {
    /// Started with `stored`, which is not about to expire, as the credential.
    async fn start(stored: Credential) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n",
        )
        .unwrap();
        let store = CredentialStore::new(dir.path().join("credentials.json"));
        store.put("fake", stored).await.unwrap();
        let (plugin, provider, gate) = gated_refresh_fake_plugin();
        let core = Core::start(
            Config::load(&path).unwrap(),
            Registry::new().with("fake", plugin),
            environment(),
            Session::ephemeral(),
            store.clone(),
        )
        .await
        .unwrap();
        core.await_model().await.unwrap();
        Self {
            core,
            provider,
            gate,
            store,
            _dir: dir,
        }
    }

    /// The credential the store holds once a renewal that outlived its run has landed.
    async fn renewed_credential(&self) -> Option<Credential> {
        for _ in 0..100 {
            let stored = self.store.get("fake").unwrap();
            if stored.as_ref().and_then(Credential::as_api_key) != Some("old") {
                return stored;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        self.store.get("fake").unwrap()
    }
}

fn expired() -> Credential {
    let mut credential = key("old");
    credential.expires_at = Some(1);
    credential
}

mod a_renewal_on_the_run_path {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn is_not_waited_for_when_the_run_is_aborted_before_the_first_request() {
        let mut gated = Gated::start(key("old")).await;
        gated.store.put("fake", expired()).await.unwrap();
        let events = gated.core.submit("hi").unwrap();
        gated.gate.asked().await;
        let aborted_at = Instant::now();

        gated.core.abort();
        let events = collect(events).await;

        assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Aborted)));
        assert_eq!(aborted_at.elapsed(), Duration::ZERO);
        assert_eq!(gated.provider.recorded().await, []);
    }

    #[tokio::test(start_paused = true)]
    async fn still_lands_after_the_run_it_was_made_for_was_aborted() {
        let mut gated = Gated::start(key("old")).await;
        gated.store.put("fake", expired()).await.unwrap();
        let events = gated.core.submit("hi").unwrap();
        gated.gate.asked().await;
        gated.core.abort();
        collect(events).await;

        gated.gate.open();

        assert_eq!(gated.renewed_credential().await, Some(key(RENEWED_API_KEY)));
    }

    #[tokio::test(start_paused = true)]
    async fn keeps_a_login_made_while_it_was_under_way() {
        let mut gated = Gated::start(key("old")).await;
        gated.store.put("fake", expired()).await.unwrap();
        let events = gated.core.submit("hi").unwrap();
        gated.gate.asked().await;
        let store = gated.store.clone();
        let login = tokio::spawn(async move { store.put("other", key("sk-other")).await });

        gated.gate.open();
        login.await.unwrap().unwrap();
        gated.provider.next_request().await.unwrap().finish();
        collect(events).await;

        assert_eq!(gated.store.get("fake").unwrap(), Some(key(RENEWED_API_KEY)));
        assert_eq!(gated.store.get("other").unwrap(), Some(key("sk-other")));
    }

    #[tokio::test(start_paused = true)]
    async fn is_not_waited_for_when_the_run_is_aborted_after_a_rejection() {
        let mut gated = Gated::start(key("old")).await;
        let events = gated.core.submit("hi").unwrap();
        gated
            .provider
            .next_request()
            .await
            .unwrap()
            .fail(rejected());
        gated.gate.asked().await;
        let aborted_at = Instant::now();

        gated.core.abort();
        let events = collect(events).await;
        gated.gate.open();

        assert_eq!(events.last(), Some(&Event::RunEnd(RunOutcome::Aborted)));
        assert_eq!(aborted_at.elapsed(), Duration::ZERO);
        assert_eq!(gated.provider.recorded().await.len(), 1);
        assert_eq!(
            gated.renewed_credential().await,
            Some(key(RENEWED_API_KEY)),
            "the renewal the provider already began is not lost"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn that_never_answers_is_abandoned_and_tried_again_by_the_next_request() {
        let mut gated = Gated::start(key("old")).await;
        gated.store.put("fake", expired()).await.unwrap();

        let events = collect(gated.core.submit("hi").unwrap()).await;

        let Some(Event::RunEnd(RunOutcome::Failed(RunError::Credential(reason)))) = events.last()
        else {
            panic!("the run did not fail on its credential: {events:?}");
        };
        assert!(reason.contains("no answer within"), "{reason}");
        assert_eq!(gated.store.get("fake").unwrap(), Some(expired()));

        gated.gate.open();
        let events = gated.core.submit("again").unwrap();
        let pending = gated.provider.next_request().await.unwrap();
        assert_eq!(pending.credential(), Some(&key(RENEWED_API_KEY)));
        pending.finish();
        collect(events).await;
        assert_eq!(gated.store.get("fake").unwrap(), Some(key(RENEWED_API_KEY)));
    }
}
