//! The agent notices plugins left that no run has taken yet.
//!
//! They wait in a queue of the Core's own rather than a run's: they are left whether or not a
//! run is in progress, and the one that is or comes next takes them.

use std::sync::{Mutex, PoisonError};

use velox_protocol::Message;

/// The notices left and not yet taken, oldest first.
#[derive(Default)]
pub(crate) struct Notices {
    queue: Mutex<Vec<Message>>,
}

impl Notices {
    /// Queues a notice from `plugin` for the next boundary that takes notices.
    pub(crate) fn leave(&self, plugin: &str, text: String) {
        self.queue().push(Message::AgentNotice {
            plugin: plugin.to_owned(),
            text,
        });
    }

    /// Takes every notice left so far, in the order they were left.
    pub(crate) fn take(&self) -> Vec<Message> {
        std::mem::take(&mut *self.queue())
    }

    /// Puts undelivered notices ahead of anything left while the Core was saving them.
    pub(crate) fn restore(&self, pending: impl IntoIterator<Item = Message>) {
        let mut queue = self.queue();
        let mut restored: Vec<_> = pending.into_iter().collect();
        restored.append(&mut queue);
        *queue = restored;
    }

    /// Drops the notices no run has taken: a session starts, and they were about the one before.
    pub(crate) fn drop_all(&self) {
        self.queue().clear();
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Vec<Message>> {
        // A list that is only pushed to, taken whole or cleared, so valid whatever a panicking
        // holder was doing.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(plugin: &str, text: &str) -> Message {
        Message::AgentNotice {
            plugin: plugin.to_owned(),
            text: text.to_owned(),
        }
    }

    #[test]
    fn notices_are_taken_in_the_order_they_were_left_and_once() {
        let notices = Notices::default();
        notices.leave("peers", "one".to_owned());
        notices.leave("lint", "two".to_owned());

        assert_eq!(
            notices.take(),
            [notice("peers", "one"), notice("lint", "two")]
        );
        assert_eq!(notices.take(), []);
    }

    #[test]
    fn an_undelivered_remainder_is_restored_ahead_of_new_notices() {
        let notices = Notices::default();
        notices.leave("peers", "saved".to_owned());
        notices.leave("peers", "not saved".to_owned());
        let mut pending = notices.take().into_iter();
        assert_eq!(pending.next(), Some(notice("peers", "saved")));
        notices.leave("lint", "newer".to_owned());

        notices.restore(pending);

        assert_eq!(
            notices.take(),
            [notice("peers", "not saved"), notice("lint", "newer")]
        );
    }

    #[test]
    fn dropped_notices_are_not_taken() {
        let notices = Notices::default();
        notices.leave("peers", "stale".to_owned());

        notices.drop_all();

        assert_eq!(notices.take(), []);
    }
}
