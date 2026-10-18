//! The Core's retry policy: when a failed provider request is tried again, and after how long.
//!
//! Providers never retry; they classify a failure and the Core decides here.

use std::num::NonZeroU32;
use std::time::Duration;

use velox_plugin::Cancel;
use velox_protocol::{ProviderError, ProviderErrorKind};

/// How the Core retries a provider request: the `[retry]` section of the config.
///
/// A retry waits the provider's `retry_after` when it gave one, else `base_delay` doubled for
/// every earlier retry; either way never longer than `max_delay`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// How many times one request is tried at most, the first try included; `1` never retries.
    pub attempts: NonZeroU32,
    /// The wait before the first retry.
    pub base_delay: Duration,
    /// The longest wait before any retry.
    pub max_delay: Duration,
}

/// One try and three retries.
const DEFAULT_ATTEMPTS: NonZeroU32 = NonZeroU32::MIN.saturating_add(3);

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: DEFAULT_ATTEMPTS,
            base_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(60),
        }
    }
}

impl RetryPolicy {
    /// The wait before retry number `retry` (1 for the first) of a request that failed with
    /// `error`.
    fn delay(&self, retry: u32, error: &ProviderError) -> Duration {
        let backoff = 2_u32
            .checked_pow(retry.saturating_sub(1))
            .and_then(|factor| self.base_delay.checked_mul(factor))
            .unwrap_or(self.max_delay);
        error.retry_after.unwrap_or(backoff).min(self.max_delay)
    }
}

/// What to do about a failed attempt.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// Try again after this long.
    Retry(Duration),
    /// The provider rejected the credential: renew it and try again at once.
    RenewCredential,
    /// Fail the request.
    GiveUp,
}

/// The retries of one request.
pub(crate) struct Retries<'a> {
    policy: &'a RetryPolicy,
    failed: u32,
    renewed: bool,
}

impl<'a> Retries<'a> {
    pub(crate) fn new(policy: &'a RetryPolicy) -> Self {
        Self {
            policy,
            failed: 0,
            renewed: false,
        }
    }

    /// What to do after an attempt failed with `error`. Only a failure before the first content
    /// event is retried: after it the Core has already shown the user a partial answer.
    pub(crate) fn after(&mut self, error: &ProviderError, content_started: bool) -> Next {
        if content_started {
            return Next::GiveUp;
        }
        if error.kind == ProviderErrorKind::Auth {
            // A renewal is not a retry: it does not count against `attempts`, and happens once.
            return if std::mem::replace(&mut self.renewed, true) {
                Next::GiveUp
            } else {
                Next::RenewCredential
            };
        }
        self.failed += 1;
        if error.retryable && self.failed < self.policy.attempts.get() {
            Next::Retry(self.policy.delay(self.failed, error))
        } else {
            Next::GiveUp
        }
    }
}

/// Sleeps for `delay`; `false` when `cancel` fired first.
pub(crate) async fn wait(delay: Duration, cancel: &Cancel) -> bool {
    tokio::select! {
        () = tokio::time::sleep(delay) => true,
        () = cancel.cancelled() => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn policy(attempts: u32) -> RetryPolicy {
        RetryPolicy {
            attempts: NonZeroU32::new(attempts).unwrap(),
            base_delay: secs(1),
            max_delay: secs(5),
        }
    }

    fn overloaded() -> ProviderError {
        ProviderError::new(ProviderErrorKind::Overloaded, "busy")
    }

    #[test]
    fn the_wait_doubles_until_the_cap() {
        let policy = policy(10);
        let mut retries = Retries::new(&policy);
        let waits: Vec<_> = (0..5)
            .map(|_| retries.after(&overloaded(), false))
            .collect();
        assert_eq!(
            waits,
            [1, 2, 4, 5, 5].map(|seconds| Next::Retry(secs(seconds)))
        );
    }

    #[test]
    fn a_requested_wait_replaces_the_backoff_but_not_the_cap() {
        let policy = policy(10);
        let mut retries = Retries::new(&policy);
        let asked = |seconds| overloaded().with_retry_after(secs(seconds));
        assert_eq!(retries.after(&asked(3), false), Next::Retry(secs(3)));
        assert_eq!(retries.after(&asked(90), false), Next::Retry(secs(5)));
    }

    #[test]
    fn attempts_count_the_first_try() {
        let policy = policy(2);
        let mut retries = Retries::new(&policy);
        assert_eq!(retries.after(&overloaded(), false), Next::Retry(secs(1)));
        assert_eq!(retries.after(&overloaded(), false), Next::GiveUp);
    }

    #[test]
    fn a_failure_that_is_not_retryable_is_not_retried() {
        let policy = policy(10);
        let error = ProviderError::new(ProviderErrorKind::InvalidRequest, "bad");
        assert_eq!(Retries::new(&policy).after(&error, false), Next::GiveUp);
    }

    #[test]
    fn a_failure_after_content_began_is_not_retried() {
        let policy = policy(10);
        assert_eq!(
            Retries::new(&policy).after(&overloaded(), true),
            Next::GiveUp
        );
    }

    #[test]
    fn a_rejected_credential_is_renewed_once() {
        let policy = policy(1);
        let mut retries = Retries::new(&policy);
        let rejected = ProviderError::new(ProviderErrorKind::Auth, "no");
        assert_eq!(retries.after(&rejected, false), Next::RenewCredential);
        assert_eq!(retries.after(&rejected, false), Next::GiveUp);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_ends_early_when_cancelled() {
        let cancel = Cancel::new();
        let waiting = wait(secs(3600), &cancel);
        cancel.cancel();
        assert!(!waiting.await);
        assert!(wait(secs(1), &Cancel::new()).await);
    }
}
