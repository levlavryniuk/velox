//! The starting values. Named in one place so the live checks can re-tune them.

use std::time::Duration;

/// The most of a text body that is kept, counted after decompression.
pub(crate) const TEXT_CAP: usize = 5 * 1024 * 1024;

/// How much of a page the model gets in the result of the call, about.
pub(crate) const HEAD_BYTES: usize = 20 * 1024;

/// The longest a line of a stored page is allowed to be, in characters, so `read` can page
/// through it by line.
pub(crate) const MAX_LINE_CHARS: usize = 2_000;

/// How much one session's stored pages may take, about.
pub(crate) const SESSION_BUDGET: u64 = 50 * 1024 * 1024;

/// How long a temporary directory of stored pages may sit untouched before the next start
/// sweeps it away as left behind by a process that never got to remove it.
pub(crate) const STALE_AFTER: Duration = Duration::from_hours(24);

/// How long the direct read of a page may take.
pub(crate) const DIRECT_TIMEOUT: Duration = Duration::from_secs(20);
