//! What can be done to a run in progress: steer it, abort it, take its place, or queue the run
//! that follows it.
//!
//! A run is steered by queueing messages, which the run drains at its boundaries, and aborted
//! by cancelling a token, which the run checks at its checkpoints and hands to the provider and
//! the tools it is waiting on. A plugin chains runs by queueing their input; the one that ends
//! hands the place it held to the next, so the Core is never idle in between.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use crate::error::SteerError;
use crate::event::Emitter;
use crate::submission::{Choice, Incoming};
use tokio::sync::Notify;
use velox_plugin::Cancel;
use velox_protocol::TextWithImages;

/// How long a provider or a tool gets to return once it is told to stop. One that does not is
/// abandoned, so a plugin that ignores the cancellation cannot hold an abort up.
pub(crate) const CANCEL_GRACE: Duration = Duration::from_secs(5);

/// The run in progress, if any, and the runs waiting for it to end: the single place that
/// decides whether the Core is busy.
#[derive(Default)]
pub(crate) struct Control {
    slot: Mutex<Slot>,
    /// Woken whenever the run in progress ends.
    ended: Notify,
    /// Counts the amends so far, so a message sent before one can be told from one sent after.
    amends: AtomicU64,
}

#[derive(Default)]
struct Slot {
    current: Option<RunHandle>,
    /// The input of the runs plugins queued, in the order they will run.
    next: VecDeque<Incoming>,
}

impl Slot {
    /// Takes the place for a run, or `None` when it is taken.
    fn begin(&mut self) -> Option<RunHandle> {
        if self.current.is_some() {
            return None;
        }
        let run = RunHandle::default();
        self.current = Some(run.clone());
        Some(run)
    }
}

impl Control {
    /// How many amends have started. A message a plugin sent in an earlier epoch is discarded,
    /// like the steers and queued runs an amend discards.
    pub(crate) fn epoch(&self) -> u64 {
        self.amends.load(Ordering::SeqCst)
    }

    /// Resolves once the run in progress has ended, and only for an end that comes after this
    /// is called: enable it before looking and await it after, so an end in between is not
    /// missed.
    pub(crate) fn ended(&self) -> tokio::sync::futures::Notified<'_> {
        self.ended.notified()
    }

    /// Starts a run, or `None` when one is already in progress.
    pub(crate) fn begin(&self) -> Option<RunHandle> {
        lock(&self.slot).begin()
    }

    /// Starts the run for `input` and returns its handle when none is in progress; otherwise
    /// queues `input` to run once the ones before it have.
    pub(crate) fn begin_or_queue(&self, incoming: Incoming) -> Option<(RunHandle, Incoming)> {
        let mut slot = lock(&self.slot);
        if let Some(run) = slot.begin() {
            return Some((run, incoming));
        }
        slot.next.push_back(incoming);
        None
    }

    /// Starts a run in place of the one in progress: aborts it, waits until it has unwound, and
    /// starts. The steers the old run had not taken are discarded with it, and so are the runs
    /// plugins had queued.
    pub(crate) async fn take_over(&self) -> RunHandle {
        self.amends.fetch_add(1, Ordering::SeqCst);
        loop {
            // Listen before looking, so an end that comes in between is not missed.
            let ended = self.ended.notified();
            tokio::pin!(ended);
            ended.as_mut().enable();
            let running = {
                let mut slot = lock(&self.slot);
                slot.next.clear();
                match slot.begin() {
                    Some(run) => return run,
                    None => slot.current.clone(),
                }
            };
            if let Some(running) = running {
                running.abort();
            }
            ended.await;
        }
    }

    /// The run in progress.
    pub(crate) fn current(&self) -> Option<RunHandle> {
        lock(&self.slot).current.clone()
    }

    /// Ends the run in progress, discarding the steers it did not take. When a plugin queued a
    /// run, that one takes the place at once and is returned with its input.
    pub(crate) fn end(&self) -> Option<(RunHandle, Incoming)> {
        let next = {
            let mut slot = lock(&self.slot);
            slot.current.take();
            slot.next
                .pop_front()
                .and_then(|incoming| slot.begin().map(|run| (run, incoming)))
        };
        self.ended.notify_waiters();
        next
    }
}

/// One run's steer queue and abort token, shared by the run and whoever steers or aborts it.
#[derive(Clone, Default)]
pub(crate) struct RunHandle(Arc<Shared>);

#[derive(Default)]
struct Shared {
    cancel: Cancel,
    steers: Mutex<Steers>,
    /// Where the run reports to, once it has started.
    emitter: OnceLock<Emitter>,
}

#[derive(Default)]
struct Steers {
    queue: VecDeque<Steer>,
    /// The run took its last steers and is ending: it takes no more.
    closed: bool,
}

/// A steer, and the model choice it was submitted with.
struct Steer {
    message: TextWithImages,
    choice: Option<Choice>,
}

/// The steers a run takes at one boundary: they all reach the same next turn.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Batch {
    /// The messages, each with its own images, in the order they arrived.
    pub(crate) messages: Vec<TextWithImages>,
    /// What the latest message that carried a choice asked for, which governs the whole batch.
    /// A message without one has no opinion and leaves an earlier one's standing.
    pub(crate) choice: Option<Choice>,
}

impl Batch {
    pub(crate) fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

/// Why a call that was never started is skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skip {
    Aborted,
    Steered,
}

impl Skip {
    /// The error result the skipped call gets.
    pub(crate) fn result(self) -> &'static str {
        match self {
            Self::Aborted => "aborted",
            Self::Steered => "skipped: user steered",
        }
    }
}

impl RunHandle {
    /// Says where the run reports to, so what is done to it from outside can report too.
    pub(crate) fn attach(&self, emitter: Emitter) {
        self.0.emitter.set(emitter).ok();
    }

    /// Where the run reports to; `None` until the run has started.
    pub(crate) fn emitter(&self) -> Option<&Emitter> {
        self.0.emitter.get()
    }

    /// Queues `message` for the run to take at its next boundary, asking it to continue with
    /// `choice` from then on.
    pub(crate) fn steer(
        &self,
        message: TextWithImages,
        choice: Option<Choice>,
    ) -> Result<(), SteerError> {
        let mut steers = lock(&self.0.steers);
        if steers.closed {
            return Err(SteerError::NotRunning);
        }
        steers.queue.push_back(Steer { message, choice });
        Ok(())
    }

    /// Whether the run still takes steers: it has not been aborted and is not past its last
    /// look at the queue.
    pub(crate) fn takes_steers(&self) -> bool {
        !lock(&self.0.steers).closed
    }

    /// Takes every queued steer, in arrival order. With `closing`, a run that finds none is
    /// over: nothing can be queued after, so no steer is lost to a run that has stopped
    /// looking.
    pub(crate) fn take_steers(&self, closing: bool) -> Batch {
        let mut steers = lock(&self.0.steers);
        let mut batch = Batch::default();
        for steer in steers.queue.drain(..) {
            batch.messages.push(steer.message);
            batch.choice = steer.choice.or(batch.choice);
        }
        steers.closed |= closing && batch.is_empty();
        batch
    }

    /// Asks the run to stop. Steers it has not taken are discarded, and it takes no more.
    pub(crate) fn abort(&self) {
        let mut steers = lock(&self.0.steers);
        steers.queue.clear();
        steers.closed = true;
        self.0.cancel.cancel();
    }

    /// The token cancelled by [`abort`](Self::abort), for what the run is waiting on.
    pub(crate) fn cancel(&self) -> &Cancel {
        &self.0.cancel
    }

    pub(crate) fn is_aborted(&self) -> bool {
        self.0.cancel.is_cancelled()
    }

    /// Why the groups of tool calls not yet started should be skipped: an abort, else a steer.
    pub(crate) fn skip_reason(&self) -> Option<Skip> {
        if self.is_aborted() {
            Some(Skip::Aborted)
        } else if lock(&self.0.steers).queue.is_empty() {
            None
        } else {
            Some(Skip::Steered)
        }
    }
}

/// Awaits `work`; once `cancel` fires it gets [`CANCEL_GRACE`] to finish, and `None` means it
/// was abandoned.
pub(crate) async fn within_grace<T>(cancel: &Cancel, work: impl Future<Output = T>) -> Option<T> {
    tokio::pin!(work);
    tokio::select! {
        biased;
        done = &mut work => Some(done),
        () = cancel.cancelled() => tokio::time::timeout(CANCEL_GRACE, work).await.ok(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // The guarded data is a flag and a queue, valid whatever a panicking holder was doing.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use velox_protocol::InputSource;

    use super::*;
    use crate::config::ModelRef;

    #[test]
    fn only_one_run_exists_at_a_time() {
        let control = Control::default();
        let _first = control.begin().unwrap();
        assert!(control.begin().is_none());
        control.end();
        assert!(control.begin().is_some());
    }

    fn input(text: &str) -> Incoming {
        Incoming {
            message: text.into(),
            source: InputSource::Plugin,
            choice: None,
        }
    }

    fn choice(model: &str) -> Choice {
        Choice {
            model: ModelRef {
                provider: "fake".to_owned(),
                model: model.to_owned(),
            },
            level: None,
        }
    }

    #[test]
    fn a_queued_run_takes_the_place_of_the_one_that_ends_so_the_core_is_never_idle() {
        let control = Control::default();
        let _first = control.begin().unwrap();
        assert!(control.begin_or_queue(input("one")).is_none());
        assert!(control.begin_or_queue(input("two")).is_none());

        let (_, next) = control.end().unwrap();

        assert_eq!(next, input("one"));
        assert!(control.begin().is_none(), "the next run holds the place");
        let (_, after) = control.end().unwrap();
        assert_eq!(after, input("two"));
        assert!(control.end().is_none());
        assert!(control.begin().is_some(), "now it is idle");
    }

    #[test]
    fn input_queued_while_idle_starts_a_run_at_once() {
        let control = Control::default();

        let (_, started) = control.begin_or_queue(input("go")).unwrap();

        assert_eq!(started, input("go"));
        assert!(control.current().is_some());
    }

    #[tokio::test]
    async fn taking_over_starts_a_new_amend_epoch_and_an_aborted_run_takes_no_steers() {
        let control = Control::default();
        let before = control.epoch();
        let run = control.take_over().await;
        assert!(run.takes_steers());

        run.abort();

        assert_eq!(control.epoch(), before + 1);
        assert!(!run.takes_steers());
    }

    #[tokio::test]
    async fn taking_over_discards_the_runs_that_were_queued() {
        let control = Arc::new(Control::default());
        let running = control.begin().unwrap();
        assert!(control.begin_or_queue(input("queued")).is_none());
        let unwinding = {
            let control = Arc::clone(&control);
            tokio::spawn(async move {
                running.cancel().cancelled().await;
                assert!(control.end().is_none(), "no queued run takes the place");
            })
        };

        control.take_over().await;

        unwinding.await.unwrap();
    }

    #[tokio::test]
    async fn taking_over_aborts_the_run_in_progress_and_waits_for_it_to_end() {
        let control = Arc::new(Control::default());
        let old = control.begin().unwrap();
        old.steer("lost".into(), None).unwrap();
        let unwinding = {
            let control = Arc::clone(&control);
            let old = old.clone();
            tokio::spawn(async move {
                old.cancel().cancelled().await;
                tokio::task::yield_now().await;
                control.end();
            })
        };

        let new = control.take_over().await;

        assert!(old.is_aborted(), "the old run was told to stop");
        assert!(new.take_steers(false).is_empty());
        assert!(
            control.begin().is_none(),
            "the new run is the one in progress"
        );
        unwinding.await.unwrap();
    }

    #[tokio::test]
    async fn taking_over_an_idle_core_just_starts() {
        let control = Control::default();

        let _run = control.take_over().await;

        assert!(control.current().is_some());
    }

    fn texts(batch: Batch) -> Vec<String> {
        batch
            .messages
            .into_iter()
            .map(|message| message.text)
            .collect()
    }

    #[test]
    fn steers_are_taken_in_arrival_order_and_once() {
        let run = RunHandle::default();
        run.steer("one".into(), None).unwrap();
        run.steer("two".into(), None).unwrap();
        assert_eq!(texts(run.take_steers(false)), ["one", "two"]);
        assert!(run.take_steers(false).is_empty());
    }

    #[test]
    fn the_latest_choice_governs_the_batch_and_a_message_without_one_leaves_it_standing() {
        let run = RunHandle::default();
        run.steer("one".into(), Some(choice("b"))).unwrap();
        run.steer("two".into(), Some(choice("c"))).unwrap();
        run.steer("three".into(), None).unwrap();

        let batch = run.take_steers(false);

        assert_eq!(batch.choice, Some(choice("c")));
        assert_eq!(texts(batch), ["one", "two", "three"]);
        assert_eq!(
            run.take_steers(false).choice,
            None,
            "the next batch is fresh"
        );
    }

    #[test]
    fn a_run_that_found_nothing_to_take_when_closing_takes_no_more() {
        let run = RunHandle::default();
        run.steer("early".into(), None).unwrap();
        assert_eq!(
            texts(run.take_steers(true)),
            ["early"],
            "it still had one to take"
        );
        assert!(run.steer("next".into(), None).is_ok(), "so it is not over");
        assert_eq!(texts(run.take_steers(true)), ["next"]);
        assert!(run.take_steers(true).is_empty());
        assert!(matches!(
            run.steer("late".into(), None),
            Err(SteerError::NotRunning)
        ));
    }

    #[test]
    fn an_abort_outranks_a_steer_and_discards_the_queue() {
        let run = RunHandle::default();
        assert_eq!(run.skip_reason(), None);
        run.steer("hey".into(), None).unwrap();
        assert_eq!(run.skip_reason(), Some(Skip::Steered));
        run.abort();
        assert_eq!(run.skip_reason(), Some(Skip::Aborted));
        assert!(run.take_steers(false).is_empty());
        assert!(matches!(
            run.steer("late".into(), None),
            Err(SteerError::NotRunning)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn work_that_ignores_the_cancellation_is_abandoned_after_the_grace() {
        let cancel = Cancel::new();
        cancel.cancel();
        let stubborn = within_grace(&cancel, std::future::pending::<()>());
        assert_eq!(stubborn.await, None);

        let quick = within_grace(&cancel, async { 7 });
        assert_eq!(quick.await, Some(7));
    }
}
