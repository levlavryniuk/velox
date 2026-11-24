//! Which vendors to leave alone for a while: those that rate-limited us, served a bot check, or
//! were down. Kept in this process's memory only, shared by search and the hosted readers.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use crate::limits::{LONGEST_COOLDOWN, RATE_LIMIT_COOLDOWN, SHORT_COOLDOWN};

/// How long a failure keeps its route from being tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pause {
    /// Not at all: the vendor answered, only not in a way that could be used.
    None,
    /// [`SHORT_COOLDOWN`], for a vendor that was slow or down.
    Short,
    /// A rate limit or a bot check: for as long as the vendor `stated`, kept between
    /// [`SHORT_COOLDOWN`] and [`LONGEST_COOLDOWN`], or else [`RATE_LIMIT_COOLDOWN`], doubled for
    /// each one since the vendor last answered.
    RateLimit { stated: Option<Duration> },
}

/// A route's record: how long it is left alone, and how many rate limits in a row it gave.
#[derive(Default)]
struct Record {
    until: Option<Instant>,
    rate_limits: u32,
}

/// The cooldown of every route, by name, such as `keenable` for Keenable's search and
/// `keenable reader` for its hosted reader.
#[derive(Default)]
pub(crate) struct Cooldowns {
    routes: Mutex<HashMap<&'static str, Record>>,
}

impl Cooldowns {
    /// How long `route` is still left alone, if it is.
    pub(crate) fn left(&self, route: &'static str) -> Option<Duration> {
        let routes = self.lock();
        let until = routes.get(route)?.until?;
        let left = until.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(left)
    }

    /// `route` failed in a way that leaves it alone for `pause`.
    pub(crate) fn failed(&self, route: &'static str, pause: Pause) {
        let mut routes = self.lock();
        let record = routes.entry(route).or_default();
        let length = match pause {
            Pause::None => return,
            Pause::Short => SHORT_COOLDOWN,
            Pause::RateLimit { stated } => {
                let ladder = RATE_LIMIT_COOLDOWN.saturating_mul(1 << record.rate_limits.min(16));
                record.rate_limits = record.rate_limits.saturating_add(1);
                stated
                    .map_or(ladder, |stated| stated.max(SHORT_COOLDOWN))
                    .min(LONGEST_COOLDOWN)
            }
        };
        record.until = Some(Instant::now() + length);
    }

    /// `route` answered, so the rate limits before it are forgotten.
    pub(crate) fn answered(&self, route: &'static str) {
        self.lock().remove(route);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<&'static str, Record>> {
        self.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `left`, rounded up to whole minutes, in words.
pub(crate) fn in_minutes(left: Duration) -> String {
    match left.as_secs().div_ceil(60) {
        0 | 1 => "1 minute".to_owned(),
        minutes => format!("{minutes} minutes"),
    }
}
