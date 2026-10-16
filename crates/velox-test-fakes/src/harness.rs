//! The test Front-end: drives a real Core against the fake provider.

use std::path::Path;

use tempfile::TempDir;
use velox_core::{Config, Core, Event, Events, Registry, SubmitError};

use crate::provider::{FakeProviderHandle, fake_plugin};

const CONFIG: &str = r#"
model = "fake/fake-1"

[[plugin]]
id = "fake"
"#;

/// A Core wired to the fake provider, with its config in a tempdir.
pub struct Harness {
    dir: TempDir,
    /// Drives the fake provider.
    pub provider: FakeProviderHandle,
    core: Core,
}

impl Harness {
    /// Writes a config into a fresh tempdir and starts a Core from it.
    ///
    /// # Panics
    ///
    /// Panics when the tempdir or the Core cannot be set up; this is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a broken harness should fail the test loudly"
    )]
    pub async fn new() -> Self {
        let dir = TempDir::new().expect("create tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, CONFIG).expect("write config");
        let config = Config::load(&path).expect("load config");
        let (plugin, provider) = fake_plugin();
        let core = Core::start(config, Registry::new().with("fake", plugin))
            .await
            .expect("start core");
        Self {
            dir,
            provider,
            core,
        }
    }

    /// The tempdir holding this harness's config.
    #[must_use]
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Submits input to the Core.
    ///
    /// # Errors
    ///
    /// Returns [`SubmitError::Busy`] while a run is in progress.
    pub fn submit(&self, text: &str) -> Result<Events, SubmitError> {
        self.core.submit(text)
    }
}

/// Collects a run's events up to and including `RunEnd`.
pub async fn collect(mut events: Events) -> Vec<Event> {
    let mut collected = Vec::new();
    while let Some(event) = events.recv().await {
        collected.push(event);
    }
    collected
}
