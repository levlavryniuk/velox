//! What asks a print-mode run to stop: the signals, and, for a subagent, the end of the velox
//! that started it.

use std::io;
use std::os::unix::process::parent_id;
use std::time::Duration;

use tokio::signal::unix::{Signal, SignalKind, signal};

/// SIGINT (Ctrl+C) and SIGTERM, which both ask the run to abort.
pub(crate) struct Interrupts {
    interrupt: Signal,
    terminate: Signal,
}

impl Interrupts {
    /// Starts listening. From here on the signals no longer kill the process by themselves.
    pub(crate) fn listen() -> io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    /// Resolves each time one of the signals arrives.
    pub(crate) async fn next(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}

/// How often a subagent checks that the velox that started it is still there.
const PARENT_CHECK: Duration = Duration::from_secs(1);

/// Resolves once the process that started this one is gone, when this one is a subagent: it must
/// not outlive the velox that started it and keep spending. Never resolves otherwise.
pub(crate) async fn orphaned() {
    if !velox_plugin_subagents::is_nested() {
        return std::future::pending().await;
    }
    // An orphan is handed to another parent, so its parent's id changes.
    let parent = parent_id();
    while parent_id() == parent {
        tokio::time::sleep(PARENT_CHECK).await;
    }
}
