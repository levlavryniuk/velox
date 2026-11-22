//! Why a page could not be read, in the words the model gets.

use std::error::Error;
use std::fmt;
use std::time::Duration;

use reqwest::StatusCode;

use crate::gate::{Blocked, Refusal};

#[derive(Debug)]
pub(crate) enum ReadError {
    /// The source is not a URL at all.
    NotAWebUrl(String),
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
    /// The read took longer than it may.
    TimedOut(Duration),
    /// The run was aborted.
    Cancelled,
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
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAWebUrl(source) => write!(
                f,
                "`{source}` is not a URL. web_read reads http and https pages; use `read` for a file on disk"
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
            Self::TimedOut(limit) => write!(f, "the page took longer than {}s", limit.as_secs()),
            Self::Cancelled => f.write_str("cancelled"),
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
