//! Routes to a vendor in order, tried one after the other until one gives an answer: the search
//! backends behind `web_search`, and the hosted readers behind `web_read`.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;
use velox_sdk::BoxFuture;

use crate::cooldown::Cooldowns;
use crate::service::{Class, Failure};

/// One vendor's way to answer an `I` with a `T`.
pub(crate) trait Route<I: ?Sized, T>: Send + Sync {
    /// The name its cooldown knows it by, and the `details` of a search, never the model.
    fn name(&self) -> &'static str;

    /// The answer to `input`, or `None` when the vendor answered with nothing of use, which
    /// moves on to the next route without leaving this one alone.
    fn attempt<'a>(&'a self, input: &'a I) -> BoxFuture<'a, Result<Option<T>, Failure>>;
}

/// What going down the routes came to.
pub(crate) enum Outcome<T> {
    Found {
        answer: T,
        route: &'static str,
    },
    /// Every route that was asked answered with nothing.
    Nothing,
    /// A route failed, the last of them like this, and none answered.
    Failed(Class),
    /// Every route is being left alone, the first of them for this much longer.
    Cooling(Duration),
}

pub(crate) struct Chain<I: ?Sized, T> {
    routes: Vec<Box<dyn Route<I, T>>>,
    cooldowns: Arc<Cooldowns>,
    /// The longest one route is given.
    attempt_limit: Duration,
}

impl<I: ?Sized, T> Chain<I, T> {
    pub(crate) fn new(
        routes: Vec<Box<dyn Route<I, T>>>,
        cooldowns: Arc<Cooldowns>,
        attempt_limit: Duration,
    ) -> Self {
        Self {
            routes,
            cooldowns,
            attempt_limit,
        }
    }

    /// Asks each route in turn that is not cooling down, until one answers or `deadline`
    /// passes. Each gets the attempt limit, or what is left before the deadline when that is
    /// less.
    pub(crate) async fn run(&self, input: &I, deadline: Instant) -> Outcome<T> {
        let mut last_failure = None;
        let mut answered_nothing = false;
        let mut soonest_back: Option<Duration> = None;
        for route in &self.routes {
            let name = route.name();
            if let Some(left) = self.cooldowns.left(name) {
                soonest_back = Some(soonest_back.map_or(left, |soonest| soonest.min(left)));
                continue;
            }
            let time = deadline
                .saturating_duration_since(Instant::now())
                .min(self.attempt_limit);
            if time.is_zero() {
                break;
            }
            let attempt = tokio::time::timeout(time, route.attempt(input))
                .await
                .unwrap_or_else(|_| Err(Failure::timed_out()));
            match attempt {
                Ok(None) => answered_nothing = true,
                Ok(Some(answer)) => {
                    self.cooldowns.answered(name);
                    return Outcome::Found {
                        answer,
                        route: name,
                    };
                }
                Err(failure) => {
                    self.cooldowns.failed(name, failure.pause);
                    last_failure = Some(failure.class);
                }
            }
        }
        match (last_failure, answered_nothing, soonest_back) {
            (Some(class), _, _) => Outcome::Failed(class),
            (None, true, _) => Outcome::Nothing,
            (None, false, Some(left)) => Outcome::Cooling(left),
            // Only a run that ran out of time before asking anyone gets here.
            (None, false, None) => Outcome::Failed(Class::TimedOut),
        }
    }
}
