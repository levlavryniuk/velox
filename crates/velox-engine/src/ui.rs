//! What plugins ask of the user and show them, handed to the Front-end.
//!
//! Plugins reach the user only through the Front-end: it takes the [`Ui`] with
//! [`Core::take_ui`](crate::Core::take_ui), saying which kinds of dialog it draws, and answers
//! each [`DialogRequest`]. Everything that needs no answer (a notification, a status, a widget)
//! arrives as an event to show.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::{oneshot, watch};
use velox_protocol::{
    Answer, Dialog, DialogKind, DialogOutcome, LoginNotice, NotifyLevel, StyledLine,
};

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
    /// A question of a kind the Front-end does not draw, which has been answered as never
    /// shown; for a Front-end that tells the user what they missed.
    Unshown {
        /// The plugin that asked.
        plugin: String,
        /// The question.
        dialog: Dialog,
    },
}

/// A dialog a plugin is waiting on. Answer it, or let it go: dropping it tells the plugin the
/// dialog was never shown, or that it was cancelled once it is [on screen](Self::mark_shown).
#[derive(Debug)]
pub struct DialogRequest {
    /// The plugin that asks.
    pub plugin: String,
    /// The question.
    pub dialog: Dialog,
    /// How long the user gets once the dialog is shown, if the plugin set a limit. The
    /// Front-end ends the dialog with [`time_out`](Self::time_out) when it runs out.
    pub timeout: Option<Duration>,
    /// Where the outcome goes; taken when the dialog ends.
    reply: Option<oneshot::Sender<DialogOutcome>>,
    /// Whether the user has seen the dialog, which makes letting it go a cancel.
    shown: bool,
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
            reply: Some(reply),
            shown: false,
        };
        (request, outcome)
    }

    /// Notes that the dialog is on screen: from now on, dropping it cancels it.
    pub fn mark_shown(&mut self) {
        self.shown = true;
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
        self.reply.as_ref().is_none_or(oneshot::Sender::is_closed)
    }

    fn finish(mut self, outcome: DialogOutcome) {
        if let Some(reply) = self.reply.take() {
            // A plugin that stopped waiting has no use for the outcome.
            reply.send(outcome).ok();
        }
    }
}

impl Drop for DialogRequest {
    fn drop(&mut self) {
        if let Some(reply) = self.reply.take() {
            let outcome = if self.shown {
                DialogOutcome::Cancelled
            } else {
                DialogOutcome::NotShown
            };
            reply.send(outcome).ok();
        }
    }
}

/// The events plugins send the user, in the order they were sent, for a Front-end that draws
/// some kinds of dialog.
///
/// A dialog of a kind the Front-end does not draw is answered
/// [`NotShown`](DialogOutcome::NotShown) here and arrives as [`UiEvent::Unshown`] instead, so a
/// Front-end only ever gets the dialogs it draws. Dropping the `Ui` ends the Front-end's part:
/// the dialogs still waiting their turn are not shown either, and the tools that ask the user
/// are no longer offered.
#[derive(Debug)]
pub struct Ui {
    events: UnboundedReceiver<UiEvent>,
    /// The kinds of dialog the Front-end draws.
    draws: Vec<DialogKind>,
    /// Who answers for as long as this `Ui` is held.
    answerer: Answerer,
}

impl Default for Ui {
    /// A `Ui` nothing is ever sent to, for a Front-end that did not get the Core's.
    fn default() -> Self {
        Self::new(unbounded_channel().1, &[], Answerer::default())
    }
}

impl Ui {
    /// The `Ui` that receives `events` for a Front-end that draws the dialogs of kinds `draws`,
    /// which `answerer` names as the one who answers until the `Ui` is dropped.
    pub(crate) fn new(
        events: UnboundedReceiver<UiEvent>,
        draws: &[DialogKind],
        answerer: Answerer,
    ) -> Self {
        answerer.attach(draws);
        Self {
            events,
            draws: draws.to_vec(),
            answerer,
        }
    }

    /// The next thing a plugin wants shown or asked. Waits for ever once the Core is gone, so a
    /// Front-end can wait on this next to everything else without it ever ending.
    pub async fn next(&mut self) -> UiEvent {
        match self.events.recv().await {
            Some(event) => self.drawable(event),
            None => std::future::pending().await,
        }
    }

    /// The next thing a plugin wants shown or asked, if one is already waiting.
    pub fn try_next(&mut self) -> Option<UiEvent> {
        let event = self.events.try_recv().ok()?;
        Some(self.drawable(event))
    }

    /// `event`, or, for a dialog of a kind the Front-end does not draw, the news that it was
    /// not shown: dropping its request answers it so.
    fn drawable(&self, event: UiEvent) -> UiEvent {
        let UiEvent::Ask(request) = event else {
            return event;
        };
        if self.draws.contains(&request.dialog.kind()) {
            return UiEvent::Ask(request);
        }
        UiEvent::Unshown {
            plugin: request.plugin.clone(),
            dialog: request.dialog.clone(),
        }
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.answerer.detach();
    }
}

/// Who answers dialogs right now: the kinds of dialog drawn by the Front-end that holds the
/// [`Ui`], or nobody, before one takes it and after it lets it go.
#[derive(Debug, Clone, Default)]
pub(crate) struct Answerer {
    draws: Arc<Mutex<Option<Vec<DialogKind>>>>,
}

impl Answerer {
    /// Whether someone draws dialogs of `kind`.
    pub(crate) fn draws(&self, kind: DialogKind) -> bool {
        self.current()
            .as_ref()
            .is_some_and(|draws| draws.contains(&kind))
    }

    /// Names the Front-end that draws the dialogs of kinds `draws` as the one who answers.
    fn attach(&self, draws: &[DialogKind]) {
        *self.current() = Some(draws.to_vec());
    }

    /// Leaves nobody to answer.
    fn detach(&self) {
        *self.current() = None;
    }

    fn current(&self) -> MutexGuard<'_, Option<Vec<DialogKind>>> {
        self.draws.lock().unwrap_or_else(PoisonError::into_inner)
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
