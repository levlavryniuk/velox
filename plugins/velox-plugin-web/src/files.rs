//! The plugin needs the `files` plugin: its `read` is how the model pages through a stored page.

use std::sync::atomic::{AtomicBool, Ordering};

use velox_sdk::{EventCx, EventKind, HostInfo, NotifyLevel, Observer, PluginEvent};

/// What the user and the model are told when `files` is not loaded.
pub(crate) const REQUIRED: &str = "Web access needs the `files` plugin, which is not loaded: the model pages through a stored page with its `read` tool. Add `files` to the config.";

pub(crate) fn is_loaded(info: &HostInfo) -> bool {
    info.plugins.iter().any(|id| id == "files")
}

/// Tells the user, once, when a session starts without `files`.
#[derive(Default)]
pub(crate) struct TellsOnce {
    told: AtomicBool,
}

impl Observer for TellsOnce {
    const EVENTS: &'static [EventKind] = &[EventKind::SessionStart];

    async fn observe(&self, _event: &PluginEvent, cx: &EventCx) {
        let Ok(info) = cx.core().info().await else {
            return;
        };
        if is_loaded(&info) || self.told.swap(true, Ordering::Relaxed) {
            return;
        }
        cx.core()
            .notify_user(NotifyLevel::Warning, REQUIRED)
            .await
            .ok();
    }
}
