//! The search backends in order, tried one after the other until one gives results.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;
use velox_sdk::BoxFuture;

use crate::cooldown::Cooldowns;
use crate::limits::{SEARCH_ATTEMPT_TIMEOUT, SEARCH_TIMEOUT};
use crate::search::hit::Hit;
use crate::service::{Class, Failure};

/// A search backend: a vendor's search, made to answer in [`Hit`]s.
pub(crate) trait Backend: Send + Sync {
    /// The name its cooldown and the `details` of a result know it by, never the model.
    fn name(&self) -> &'static str;

    /// Up to [`MAX_RESULTS`](crate::limits::MAX_RESULTS) results for `query`, none when the
    /// backend found nothing.
    fn search<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<Vec<Hit>, Failure>>;
}

/// What a search came to.
pub(crate) enum Outcome {
    Found {
        hits: Vec<Hit>,
        backend: &'static str,
    },
    /// Every backend that was asked answered with nothing.
    Nothing,
    /// A backend failed, the last of them like this, and none gave results.
    Failed(Class),
    /// Every backend is being left alone, the first of them for this much longer.
    Cooling(Duration),
}

pub(crate) struct Chain {
    backends: Vec<Box<dyn Backend>>,
    cooldowns: Arc<Cooldowns>,
}

impl Chain {
    pub(crate) fn new(backends: Vec<Box<dyn Backend>>, cooldowns: Arc<Cooldowns>) -> Self {
        Self {
            backends,
            cooldowns,
        }
    }

    /// Asks each backend in turn that is not cooling down, until one gives results or the time
    /// for the search runs out.
    pub(crate) async fn search(&self, query: &str) -> Outcome {
        let deadline = Instant::now() + SEARCH_TIMEOUT;
        let mut last_failure = None;
        let mut answered_empty = false;
        let mut soonest_back: Option<Duration> = None;
        for backend in &self.backends {
            let name = backend.name();
            if let Some(left) = self.cooldowns.left(name) {
                soonest_back = Some(soonest_back.map_or(left, |soonest| soonest.min(left)));
                continue;
            }
            let time = deadline
                .saturating_duration_since(Instant::now())
                .min(SEARCH_ATTEMPT_TIMEOUT);
            if time.is_zero() {
                break;
            }
            let attempt = tokio::time::timeout(time, backend.search(query))
                .await
                .unwrap_or_else(|_| Err(Failure::timed_out()));
            match attempt {
                Ok(hits) if hits.is_empty() => answered_empty = true,
                Ok(hits) => {
                    self.cooldowns.answered(name);
                    return Outcome::Found {
                        hits,
                        backend: name,
                    };
                }
                Err(failure) => {
                    self.cooldowns.failed(name, failure.pause);
                    last_failure = Some(failure.class);
                }
            }
        }
        match (last_failure, answered_empty, soonest_back) {
            (Some(class), _, _) => Outcome::Failed(class),
            (None, true, _) => Outcome::Nothing,
            (None, false, Some(left)) => Outcome::Cooling(left),
            // Only a search that ran out of time before asking anyone gets here.
            (None, false, None) => Outcome::Failed(Class::TimedOut),
        }
    }
}
