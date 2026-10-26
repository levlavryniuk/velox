//! What plugins ask of the user and show them, handed to the Front-end.
//!
//! Plugins reach the user only through the Front-end: it takes the [`Ui`] with
//! [`Core::take_ui`](crate::Core::take_ui) and answers each [`DialogRequest`]. Everything that
//! needs no answer (a notification, a status, a widget) arrives as an event to show.

use std::future::Future;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::{oneshot, watch};
use velox_protocol::{Answer, Dialog, DialogOutcome, LoginNotice, NotifyLevel, StyledLine};

/// Something a plugin wants the user to see or answer.
#[derive(Debug)]
pub enum UiEvent {
    /// Tell the user something, as a line in the conversation.
    Notify {
        /// The plugin that said it.
        plugin: String,
        /// How much it matters.
        level: NotifyLevel,
        /// What to say.
        text: String,
    },
    /// Show `text` in the footer under `key`, or take what was there away when it is `None`. A
    /// plugin's statuses are its own: another plugin's `key` is a different status.
    Status {
        /// The plugin whose status it is.
        plugin: String,
        /// Which of the plugin's statuses.
        key: String,
        /// What to show.
        text: Option<String>,
    },
    /// Show `lines` above the editor under `key`, or take what was there away when there are
    /// none.
    Widget {
        /// The plugin whose widget it is.
        plugin: String,
        /// Which of the plugin's widgets.
        key: String,
        /// What to show.
        lines: Vec<StyledLine>,
    },
    /// A provider tells the user how a login is going.
    Login {
        /// The plugin whose provider it is.
        plugin: String,
        /// What to tell them.
        notice: LoginNotice,
    },
    /// A question to put to the user.
    Ask(DialogRequest),
}

/// A dialog a plugin is waiting on. Answer it, or let it go: dropping it cancels it.
#[derive(Debug)]
pub struct DialogRequest {
    /// The plugin that asks.
    pub plugin: String,
    /// The question.
    pub dialog: Dialog,
    /// How long the user gets once the dialog is shown, if the plugin set a limit. The
    /// Front-end ends the dialog with [`time_out`](Self::time_out) when it runs out.
    pub timeout: Option<Duration>,
    reply: oneshot::Sender<DialogOutcome>,
}

impl DialogRequest {
    pub(crate) fn new(
        plugin: &str,
        dialog: Dialog,
        timeout: Option<Duration>,
    ) -> (Self, oneshot::Receiver<DialogOutcome>) {
        let (reply, outcome) = oneshot::channel();
        let request = Self {
            plugin: plugin.to_owned(),
            dialog,
            timeout,
            reply,
        };
        (request, outcome)
    }

    /// The user answered.
    pub fn answer(self, value: Answer) {
        self.finish(DialogOutcome::Answered { value });
    }

    /// The user dismissed the dialog.
    pub fn cancel(self) {
        self.finish(DialogOutcome::Cancelled);
    }

    /// The timeout ran out before the user answered.
    pub fn time_out(self) {
        self.finish(DialogOutcome::TimedOut);
    }

    /// Whether the plugin has stopped waiting, because the call that asked was cancelled: there
    /// is nobody left to answer.
    #[must_use]
    pub fn is_abandoned(&self) -> bool {
        self.reply.is_closed()
    }

    fn finish(self, outcome: DialogOutcome) {
        // A plugin that stopped waiting has no use for the outcome.
        self.reply.send(outcome).ok();
    }
}

/// The events plugins send the user, in the order they were sent.
#[derive(Debug)]
pub struct Ui {
    events: UnboundedReceiver<UiEvent>,
}

impl Default for Ui {
    /// A `Ui` nothing is ever sent to, for a Front-end that did not get the Core's.
    fn default() -> Self {
        Self::new(unbounded_channel().1)
    }
}

impl Ui {
    pub(crate) fn new(events: UnboundedReceiver<UiEvent>) -> Self {
        Self { events }
    }

    /// The next thing a plugin wants shown or asked. Waits for ever once the Core is gone, so a
    /// Front-end can wait on this next to everything else without it ever ending.
    pub async fn next(&mut self) -> UiEvent {
        match self.events.recv().await {
            Some(event) => event,
            None => std::future::pending().await,
        }
    }

    /// The next thing a plugin wants shown or asked, if one is already waiting.
    pub fn try_next(&mut self) -> Option<UiEvent> {
        self.events.try_recv().ok()
    }
}

/// How many dialogs one plugin has open, which stops the clock on its hooks: the time the user
/// takes to answer is not the plugin's.
#[derive(Clone)]
pub(crate) struct OpenDialogs {
    count: watch::Sender<usize>,
}

impl Default for OpenDialogs {
    fn default() -> Self {
        Self {
            count: watch::channel(0).0,
        }
    }
}

/// A dialog that is open until the guard drops.
pub(crate) struct OpenDialog(watch::Sender<usize>);

impl Drop for OpenDialog {
    fn drop(&mut self) {
        self.0.send_modify(|open| *open -= 1);
    }
}

impl OpenDialogs {
    /// Notes that a dialog is open, until the guard drops.
    pub(crate) fn open(&self) -> OpenDialog {
        self.count.send_modify(|open| *open += 1);
        OpenDialog(self.count.clone())
    }

    /// Waits for `work` for `limit` of time in which no dialog is open. `None` when that ran out.
    pub(crate) async fn within<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = T>,
    ) -> Option<T> {
        let mut count = self.count.subscribe();
        let mut left = limit;
        tokio::pin!(work);
        loop {
            if *count.borrow_and_update() > 0 {
                tokio::select! {
                    done = &mut work => return Some(done),
                    _ = count.wait_for(|open| *open == 0) => continue,
                }
            }
            let waiting_since = tokio::time::Instant::now();
            tokio::select! {
                done = &mut work => return Some(done),
                () = tokio::time::sleep(left) => return None,
                _ = count.wait_for(|open| *open > 0) => {
                    left = left.saturating_sub(waiting_since.elapsed());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    async fn after(seconds: u64) -> &'static str {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        "done"
    }

    #[tokio::test(start_paused = true)]
    async fn work_that_outlasts_the_limit_is_given_up_on() {
        let dialogs = OpenDialogs::default();

        assert_eq!(dialogs.within(LIMIT, after(11)).await, None);
        assert_eq!(dialogs.within(LIMIT, after(9)).await, Some("done"));
    }

    #[tokio::test(start_paused = true)]
    async fn time_spent_in_a_dialog_is_not_counted() {
        let dialogs = OpenDialogs::default();
        let user = async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            let _dialog = dialogs.open();
            tokio::time::sleep(Duration::from_secs(100)).await;
        };

        // 6s before the dialog, 100s in it, 3s after: 9s of the plugin's own.
        let (done, ()) = tokio::join!(dialogs.within(LIMIT, after(109)), user);

        assert_eq!(done, Some("done"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_clock_resumes_when_the_dialog_closes() {
        let dialogs = OpenDialogs::default();
        let user = async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            let _dialog = dialogs.open();
            tokio::time::sleep(Duration::from_secs(100)).await;
        };

        // 6s before the dialog and 100s in it; 5s more is 11s of the plugin's own.
        let (done, ()) = tokio::join!(dialogs.within(LIMIT, after(111)), user);

        assert_eq!(done, None);
    }
}
