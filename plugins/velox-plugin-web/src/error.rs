//! Why a page could not be read, in the words the model gets.

use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::StatusCode;

use crate::cooldown;
use crate::gate::{Blocked, Refusal};
use crate::limits::MIN_HTML_CHARS;
use crate::service::Class;

/// Why no hosted reader made up for a direct read that failed.
#[derive(Debug)]
pub(crate) enum Fallback {
    /// Every reader asked had next to nothing of the page, or could not get it.
    Nothing,
    /// A reader failed, the last of them like this.
    Failed(Class),
    /// Every reader is being left alone, the first of them for this much longer.
    Cooling(Duration),
}

#[derive(Debug)]
pub(crate) enum ReadError {
    /// The source has a scheme but is not a URL.
    NotAWebUrl(String),
    /// A `file://` URL, which is not read: the path alone is.
    FileUrl,
    /// A file on disk that could not be opened.
    LocalFile { path: PathBuf, cause: String },
    /// A file on disk that is not a PDF, the only kind of file read from disk.
    NotAPdf(PathBuf),
    /// The address gate or the scheme check refused the URL.
    Refused(Refusal),
    /// The server answered with a status that is no page.
    Status(StatusCode),
    /// A redirect that says nothing about where to go.
    RedirectWithoutTarget,
    /// A redirect to something that is not a URL.
    RedirectToNonsense(String),
    /// More redirects than are followed.
    TooManyRedirects(usize),
    /// The connection, the TLS handshake or the transfer failed.
    Transport(String),
    /// The type of the content is one the plugin does not read.
    UnsupportedType(String),
    /// A bot check was served in place of the content.
    Challenge,
    /// An HTML page with next to no text: a shell that a script fills in, or an empty page.
    Incomplete,
    /// A download that went on past what is read of its kind.
    TooLarge { what: &'static str, cap: usize },
    /// A PDF that has pages but no text on them: a scan.
    NoTextLayer,
    /// A page or a PDF that could not be made sense of.
    Unreadable { what: &'static str, cause: String },
    /// The read took longer than it may.
    TimedOut(Duration),
    /// The run was aborted.
    Cancelled,
    /// The page could not be read directly, for the reason `direct`, and no hosted reader got
    /// it either.
    Unrecovered {
        direct: Box<ReadError>,
        fallback: Fallback,
    },
}

impl ReadError {
    /// Classifies a failure of the HTTP client, finding out first whether the gate caused it.
    pub(crate) fn from_transport(error: &reqwest::Error) -> Self {
        let mut source: Option<&(dyn Error + 'static)> = Some(error);
        let mut causes = Vec::new();
        while let Some(cause) = source {
            if let Some(blocked) = cause.downcast_ref::<Blocked>() {
                return Self::Refused(Refusal::Address(blocked.clone()));
            }
            causes.push(cause.to_string());
            source = cause.source();
        }
        Self::Transport(causes.join(": "))
    }

    /// Whether a hosted reader may get a page that a direct read failed to get like this: the
    /// site blocked the read or failed, could not be reached in time, or sent next to nothing.
    /// Every other failure is the page's own answer, such as that it is gone, or a rule of the
    /// plugin's, such as a refused address or a size cap.
    pub(crate) fn calls_for_reader(&self) -> bool {
        match self {
            Self::Status(status) => {
                matches!(
                    *status,
                    StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
                ) || status.is_server_error()
            }
            Self::Transport(_) | Self::TimedOut(_) | Self::Challenge | Self::Incomplete => true,
            Self::NotAWebUrl(_)
            | Self::FileUrl
            | Self::LocalFile { .. }
            | Self::NotAPdf(_)
            | Self::Refused(_)
            | Self::RedirectWithoutTarget
            | Self::RedirectToNonsense(_)
            | Self::TooManyRedirects(_)
            | Self::UnsupportedType(_)
            | Self::TooLarge { .. }
            | Self::NoTextLayer
            | Self::Unreadable { .. }
            | Self::Cancelled
            | Self::Unrecovered { .. } => false,
        }
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAWebUrl(source) => write!(f, "`{source}` is not a valid URL"),
            Self::FileUrl => f.write_str(
                "file:// URLs are not read: give the path of a PDF itself. Use `read` for any other file",
            ),
            Self::LocalFile { path, cause } => {
                write!(f, "could not open `{}`: {cause}", path.display())
            }
            Self::NotAPdf(path) => write!(
                f,
                "`{}` is not a PDF. web_read reads PDFs from disk; use `read` for any other file",
                path.display()
            ),
            Self::Refused(reason) => write!(f, "{reason}"),
            Self::Status(status) => write_status(f, *status),
            Self::RedirectWithoutTarget => {
                f.write_str("the page redirects without saying where to")
            }
            Self::RedirectToNonsense(location) => {
                write!(f, "the page redirects to `{location}`, which is not a URL")
            }
            Self::TooManyRedirects(limit) => {
                write!(f, "the page redirected more than {limit} times")
            }
            Self::Transport(cause) => write!(f, "could not read the page: {cause}"),
            Self::UnsupportedType(media_type) => {
                write!(f, "unsupported content type: {media_type}")
            }
            Self::Challenge => f.write_str(
                "the site answered with a bot check instead of the page, so the page is blocked",
            ),
            Self::Incomplete => write!(
                f,
                "the page has almost no text (under {MIN_HTML_CHARS} characters): it is probably \
                 filled in by JavaScript, or empty"
            ),
            Self::TooLarge { what, cap } => {
                write!(f, "the {what} is larger than {} MiB", cap / (1024 * 1024))
            }
            Self::NoTextLayer => f.write_str(
                "the PDF has no text layer, so it is probably a scan: its text is not available",
            ),
            Self::Unreadable { what, cause } => write!(f, "could not read the {what}: {cause}"),
            Self::TimedOut(limit) => write!(f, "the page took longer than {}s", limit.as_secs()),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Unrecovered { direct, fallback } => match fallback {
                Fallback::Nothing => {
                    write!(f, "{direct}, and no other way to read the page got it either")
                }
                Fallback::Failed(class) => write!(
                    f,
                    "{direct}, and reading it another way failed too: the last service tried \
                     {class}"
                ),
                Fallback::Cooling(left) => write!(
                    f,
                    "{direct}, and reading it another way is rate-limited: retry in about {}",
                    cooldown::in_minutes(*left)
                ),
            },
        }
    }
}

impl Error for ReadError {}

fn write_status(f: &mut fmt::Formatter<'_>, status: StatusCode) -> fmt::Result {
    match status {
        StatusCode::UNAUTHORIZED => f.write_str("the page requires login (HTTP 401)"),
        StatusCode::NOT_FOUND | StatusCode::GONE => {
            write!(f, "the page is gone (HTTP {})", status.as_u16())
        }
        StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => {
            f.write_str("the page is unavailable for legal reasons (HTTP 451)")
        }
        _ => write!(f, "the server answered HTTP {status}"),
    }
}
