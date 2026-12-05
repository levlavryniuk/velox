//! Running one plugin over both transports, so a first-party plugin's tests prove the protocol
//! carries everything the plugin does.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use velox_engine::{Launch, SubprocessPlugin};
use velox_sdk::Plugin;

/// How the Core reaches a plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// The plugin is called directly.
    InProcess,
    /// The plugin runs as its own process, spoken to over stdio.
    Subprocess,
}

impl Transport {
    /// The plugin as this transport delivers it: `in_process` itself, or the executable
    /// `program` started as a subprocess, which should be the same plugin.
    ///
    /// # Panics
    ///
    /// Panics when the process cannot be started, or when called outside a tokio runtime; this
    /// is test support.
    #[expect(
        clippy::expect_used,
        reason = "test support: a plugin that cannot start should fail the test loudly"
    )]
    #[must_use]
    pub fn load(self, in_process: Arc<dyn Plugin>, program: impl AsRef<Path>) -> Arc<dyn Plugin> {
        match self {
            Self::InProcess => in_process,
            Self::Subprocess => Arc::new(
                SubprocessPlugin::spawn("under-test", &Launch::new(program.as_ref()))
                    .expect("start the plugin subprocess"),
            ),
        }
    }
}

/// The path of the example binary `name` of the package under test, which cargo builds into
/// `target/<profile>/examples/`.
///
/// # Panics
///
/// Panics when the binary is not there; this is test support.
#[expect(
    clippy::expect_used,
    reason = "test support: a missing binary should fail the test loudly"
)]
#[must_use]
pub fn example_binary(name: &str) -> PathBuf {
    // The test binary sits somewhere under target/<profile>/: in deps/ with cargo's older layout,
    // in build/<package>/<hash>/out/ with the newer one.
    let test_binary = std::env::current_exe().expect("find the test binary");
    let examples = test_binary
        .ancestors()
        .map(|dir| dir.join("examples"))
        .find(|examples| examples.is_dir())
        .expect("find the examples directory");
    let path = examples.join(name);
    assert!(
        path.is_file(),
        "{} is missing; build it with `cargo build --examples`",
        path.display()
    );
    path
}

/// Defines tests that run over both transports. Each `async fn name(transport) { .. }` becomes
/// the tests `name::in_process` and `name::subprocess`; the body receives the
/// [`Transport`](crate::Transport) and loads its plugin through it.
#[macro_export]
macro_rules! over_both_transports {
    ($(async fn $name:ident($transport:ident) $body:block)+) => {
        $(
            mod $name {
                use super::*;

                async fn scenario($transport: $crate::Transport) $body

                #[tokio::test]
                async fn in_process() {
                    scenario($crate::Transport::InProcess).await;
                }

                #[tokio::test]
                async fn subprocess() {
                    scenario($crate::Transport::Subprocess).await;
                }
            }
        )+
    };
}
