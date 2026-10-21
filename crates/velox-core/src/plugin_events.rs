//! Delivering plugin events: what happened in a session, told to the plugins that subscribed.
//!
//! Each subscribed plugin has its own queue and a task that hands it the events one at a time, in
//! the order they happened. Publishing never waits, so a plugin that is slow or stuck falls
//! behind and nothing else does.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use velox_plugin::Plugin;
use velox_protocol::{EventKind, PluginEvent};

/// The queues of the plugins subscribed to plugin events. Dropping it lets each plugin's task
/// finish the events it has and end.
#[derive(Default)]
pub(crate) struct PluginEvents {
    subscribers: Vec<Subscriber>,
}

struct Subscriber {
    kinds: Vec<EventKind>,
    queue: UnboundedSender<Delivery>,
}

/// What a plugin's task takes off its queue.
enum Delivery {
    Event(PluginEvent),
    /// Answered once everything before it was handled.
    Flush(oneshot::Sender<()>),
}

impl PluginEvents {
    /// Delivers the events of `kinds` to `plugin` from now on. Must be called inside a tokio
    /// runtime.
    pub(crate) fn subscribe(&mut self, plugin: Arc<dyn Plugin>, kinds: Vec<EventKind>) {
        if kinds.is_empty() {
            return;
        }
        let (queue, mut events) = unbounded_channel();
        tokio::spawn(async move {
            while let Some(delivery) = events.recv().await {
                match delivery {
                    Delivery::Event(event) => {
                        let plugin = Arc::clone(&plugin);
                        // A panic in a plugin's handler loses that event, not the ones after it.
                        tokio::spawn(async move { plugin.event(event).await })
                            .await
                            .ok();
                    }
                    Delivery::Flush(done) => {
                        done.send(()).ok();
                    }
                }
            }
        });
        self.subscribers.push(Subscriber { kinds, queue });
    }

    /// Queues `event` for every plugin subscribed to its kind.
    pub(crate) fn publish(&self, event: &PluginEvent) {
        let kind = event.kind();
        for subscriber in &self.subscribers {
            if subscriber.kinds.contains(&kind) {
                // The task ends only when its queue is dropped, so this cannot fail.
                subscriber.queue.send(Delivery::Event(event.clone())).ok();
            }
        }
    }

    /// Waits until every plugin has handled what it was told so far, or `grace` has passed. For
    /// a plugin that is about to be told the next session started, so that it hears the end of
    /// the last one first even when the plugin is the same one.
    pub(crate) async fn flush(&self, grace: Duration) {
        let handled = self.subscribers.iter().filter_map(|subscriber| {
            let (done, handled) = oneshot::channel();
            subscriber.queue.send(Delivery::Flush(done)).ok()?;
            Some(handled)
        });
        tokio::time::timeout(grace, join_all(handled.collect::<Vec<_>>()))
            .await
            .ok();
    }
}
