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

/// The path of the example binary `name` of the package under test, which cargo builds next to
/// its tests.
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
    // target/<profile>/deps/<test binary> sits next to target/<profile>/examples/.
    let test_binary = std::env::current_exe().expect("find the test binary");
    let profile_dir = test_binary
        .parent()
        .and_then(Path::parent)
        .expect("find the target directory");
    let path = profile_dir.join("examples").join(name);
    assert!(
        path.exists(),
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
