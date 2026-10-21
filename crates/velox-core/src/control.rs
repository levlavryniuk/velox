//! What a Front-end can do to a run in progress: steer it, abort it, or take its place.
//!
//! A run is steered by queueing messages, which the run drains at its boundaries, and aborted
//! by cancelling a token, which the run checks at its checkpoints and hands to the provider and
//! the tools it is waiting on.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use velox_plugin::Cancel;

use crate::error::SteerError;
use crate::event::Emitter;

/// How long a provider or a tool gets to return once it is told to stop. One that does not is
/// abandoned, so a plugin that ignores the cancellation cannot hold an abort up.
pub(crate) const CANCEL_GRACE: Duration = Duration::from_secs(5);

/// The run in progress, if any: the single place that decides whether the Core is busy.
#[derive(Default)]
pub(crate) struct Control {
    current: Mutex<Option<RunHandle>>,
    /// Woken whenever the run in progress ends.
    ended: Notify,
}

impl Control {
    /// Starts a run, or `None` when one is already in progress.
    pub(crate) fn begin(&self) -> Option<RunHandle> {
        let mut current = lock(&self.current);
        if current.is_some() {
            return None;
        }
        let run = RunHandle::default();
        *current = Some(run.clone());
        Some(run)
    }

    /// Starts a run in place of the one in progress: aborts it, waits until it has unwound, and
    /// starts. The steers the old run had not taken are discarded with it.
    pub(crate) async fn take_over(&self) -> RunHandle {
        loop {
            // Listen before looking, so an end that comes in between is not missed.
            let ended = self.ended.notified();
            tokio::pin!(ended);
            ended.as_mut().enable();
            if let Some(run) = self.begin() {
                return run;
            }
            if let Some(running) = self.current() {
                running.abort();
            }
            ended.await;
        }
    }

    /// The run in progress.
    pub(crate) fn current(&self) -> Option<RunHandle> {
        lock(&self.current).clone()
    }

    /// Ends the run in progress, discarding the steers it did not take.
    pub(crate) fn end(&self) {
        lock(&self.current).take();
        self.ended.notify_waiters();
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
    queue: VecDeque<String>,
    /// The run took its last steers and is ending: it takes no more.
    closed: bool,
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

    /// Queues `text` for the run to take at its next boundary.
    pub(crate) fn steer(&self, text: String) -> Result<(), SteerError> {
        let mut steers = lock(&self.0.steers);
        if steers.closed {
            return Err(SteerError::NotRunning);
        }
        steers.queue.push_back(text);
        Ok(())
    }

    /// Takes every queued steer, in arrival order. With `closing`, a run that finds none is
    /// over: nothing can be queued after, so no steer is lost to a run that has stopped
    /// looking.
    pub(crate) fn take_steers(&self, closing: bool) -> Vec<String> {
        let mut steers = lock(&self.0.steers);
        let taken: Vec<String> = steers.queue.drain(..).collect();
        steers.closed |= closing && taken.is_empty();
        taken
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
    use super::*;

    #[test]
    fn only_one_run_exists_at_a_time() {
        let control = Control::default();
        let _first = control.begin().unwrap();
        assert!(control.begin().is_none());
        control.end();
        assert!(control.begin().is_some());
    }

    #[tokio::test]
    async fn taking_over_aborts_the_run_in_progress_and_waits_for_it_to_end() {
        let control = Arc::new(Control::default());
        let old = control.begin().unwrap();
        old.steer("lost".to_owned()).unwrap();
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
        assert_eq!(new.take_steers(false), Vec::<String>::new());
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

    #[test]
    fn steers_are_taken_in_arrival_order_and_once() {
        let run = RunHandle::default();
        run.steer("one".to_owned()).unwrap();
        run.steer("two".to_owned()).unwrap();
        assert_eq!(run.take_steers(false), ["one", "two"]);
        assert_eq!(run.take_steers(false), Vec::<String>::new());
    }

    #[test]
    fn a_run_that_found_nothing_to_take_when_closing_takes_no_more() {
        let run = RunHandle::default();
        run.steer("early".to_owned()).unwrap();
        assert_eq!(run.take_steers(true), ["early"], "it still had one to take");
        assert!(run.steer("next".to_owned()).is_ok(), "so it is not over");
        assert_eq!(run.take_steers(true), ["next"]);
        assert_eq!(run.take_steers(true), Vec::<String>::new());
        assert!(matches!(
            run.steer("late".to_owned()),
            Err(SteerError::NotRunning)
        ));
    }

    #[test]
    fn an_abort_outranks_a_steer_and_discards_the_queue() {
        let run = RunHandle::default();
        assert_eq!(run.skip_reason(), None);
        run.steer("hey".to_owned()).unwrap();
        assert_eq!(run.skip_reason(), Some(Skip::Steered));
        run.abort();
        assert_eq!(run.skip_reason(), Some(Skip::Aborted));
        assert_eq!(run.take_steers(false), Vec::<String>::new());
        assert!(matches!(
            run.steer("late".to_owned()),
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
