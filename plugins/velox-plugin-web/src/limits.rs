//! The starting values. Named in one place so the live checks can re-tune them.

use std::time::Duration;

/// The most of a text body that is kept, counted after decompression.
pub(crate) const TEXT_CAP: usize = 5 * 1024 * 1024;

/// The most of a PDF that is downloaded or read from disk. A PDF over it is an error: a PDF cut
/// short does not parse.
pub(crate) const PDF_CAP: usize = 20 * 1024 * 1024;

/// The most of an image that is downloaded. An image over it is an error, for the same reason.
pub(crate) const IMAGE_CAP: usize = 10 * 1024 * 1024;

/// How much text an HTML page has to give, trimmed and counted in characters, to count as read.
/// A page with less is a shell that a script fills in, a bot check, or empty.
pub(crate) const MIN_HTML_CHARS: usize = 200;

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

/// How long the direct read of a page may take, the wait for a place among the requests in
/// flight included.
pub(crate) const DIRECT_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a whole `web_read` of a URL may take: the direct read and every hosted reader
/// asked after it.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_mins(1);

/// How long one hosted reader is given, at most: it gets this or what is left of
/// [`READ_TIMEOUT`], whichever is less.
pub(crate) const READER_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(20);

/// How many redirects a read follows before it gives up.
pub(crate) const MAX_REDIRECTS: usize = 5;

/// How many requests may be in flight at once, across every call.
pub(crate) const MAX_IN_FLIGHT: usize = 4;

/// How many of those may go to one host.
pub(crate) const MAX_PER_HOST: usize = 2;

/// How many results a search gives the model at most.
pub(crate) const MAX_RESULTS: usize = 8;

/// The longest a result's snippet may be, in characters, about.
pub(crate) const SNIPPET_CHARS: usize = 300;

/// How long one search backend is given to answer, the wait for a place among the requests in
/// flight included.
pub(crate) const SEARCH_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a whole search may take, every backend it tries included.
pub(crate) const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);

/// The most of a vendor's answer that is read. A longer answer is not one to make sense of.
pub(crate) const ANSWER_CAP: usize = 5 * 1024 * 1024;

/// How long a vendor is left alone after its first rate limit or bot check. Each one after it
/// doubles the time, up to [`LONGEST_COOLDOWN`], until the vendor answers again.
pub(crate) const RATE_LIMIT_COOLDOWN: Duration = Duration::from_mins(5);

/// How long a vendor is left alone after a timeout or a server error, and the least time a
/// vendor's own word on when its block ends counts for.
pub(crate) const SHORT_COOLDOWN: Duration = Duration::from_secs(30);

/// The longest a vendor is ever left alone, whatever it says.
pub(crate) const LONGEST_COOLDOWN: Duration = Duration::from_hours(1);
