//! The one HTTP client: plain `GET`s through the address gate.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use reqwest::{Client, Response, StatusCode, Url, header};
use tokio::time::Instant;
use velox_sdk::{Cancel, PluginError};

use crate::challenge;
use crate::error::ReadError;
use crate::gate::Gate;
use crate::limits::MAX_REDIRECTS;
use crate::network::Network;
use crate::slots::{Slot, Slots};

/// A body read up to a cap.
pub(crate) struct Body {
    pub(crate) bytes: Vec<u8>,
    /// Whether the body went on past the cap.
    pub(crate) truncated: bool,
}

/// A page the server is sending, whose place among the requests in flight is kept until it is
/// read or dropped.
pub(crate) struct Page {
    response: Response,
    _slot: Slot,
}

impl Page {
    /// Where the page was found, after the redirects.
    pub(crate) fn url(&self) -> &Url {
        self.response.url()
    }

    pub(crate) fn headers(&self) -> &header::HeaderMap {
        self.response.headers()
    }

    /// Reads the body as it arrives, decompressed, and stops at `cap` bytes.
    pub(crate) async fn into_body(self, cap: usize) -> Result<Body, ReadError> {
        read_capped(self.response, cap)
            .await
            .map_err(|error| ReadError::from_transport(&error))
    }

    /// Reads the whole body, which is an error when it goes on past `cap`. For a `what` that is
    /// no use cut short.
    pub(crate) async fn into_whole_body(
        self,
        cap: usize,
        what: &'static str,
    ) -> Result<Vec<u8>, ReadError> {
        let body = self.into_body(cap).await?;
        if body.truncated {
            Err(ReadError::TooLarge { what, cap })
        } else {
            Ok(body.bytes)
        }
    }
}

/// Reads the body of `response` as it arrives, decompressed, and stops at `cap` bytes.
pub(crate) async fn read_capped(response: Response, cap: usize) -> Result<Body, reqwest::Error> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        let room = cap - bytes.len();
        if chunk.len() > room {
            bytes.extend_from_slice(chunk.get(..room).unwrap_or_default());
            return Ok(Body {
                bytes,
                truncated: true,
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Body {
        bytes,
        truncated: false,
    })
}

/// One step of a read: the page, or where to go next.
enum Hop {
    Page(Page),
    Redirect(Url),
}

/// Fetches pages for the model. No cookies, no credentials, no proxy, no cache. Redirects are
/// followed here, one request at a time, so each can be checked like the first.
pub(crate) struct Fetcher {
    client: Client,
    gate: Gate,
    slots: Arc<Slots>,
}

impl Fetcher {
    pub(crate) fn new(
        network: &Network,
        gate: &Gate,
        slots: Arc<Slots>,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            client: gate.client(Arc::clone(&network.resolver))?,
            gate: gate.clone(),
            slots,
        })
    }

    /// Asks for `url` and answers once the headers say there is a page to read. The time spent
    /// waiting for a place among the requests in flight is the caller's to bound.
    pub(crate) async fn get(&self, url: &Url) -> Result<Page, ReadError> {
        let mut url = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            match self.hop(&url).await? {
                Hop::Page(page) => return Ok(page),
                Hop::Redirect(next) => url = next,
            }
        }
        Err(ReadError::TooManyRedirects(MAX_REDIRECTS))
    }

    async fn hop(&self, url: &Url) -> Result<Hop, ReadError> {
        self.gate.check_url(url).map_err(ReadError::Refused)?;
        let slot = self
            .slots
            .take(url)
            .await
            .map_err(|error| ReadError::Transport(error.to_string()))?;
        let response = self
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(|error| ReadError::from_transport(&error))?;
        if challenge::in_headers(response.headers()) {
            return Err(ReadError::Challenge);
        }
        let status = response.status();
        if is_followed(status) {
            return redirect_target(&response).map(Hop::Redirect);
        }
        if status.is_success() {
            Ok(Hop::Page(Page {
                response,
                _slot: slot,
            }))
        } else {
            Err(ReadError::Status(status))
        }
    }
}

/// The redirects a browser follows.
fn is_followed(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// Where a redirecting `response` points, which may be relative to the page that sent it.
fn redirect_target(response: &Response) -> Result<Url, ReadError> {
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or(ReadError::RedirectWithoutTarget)?;
    response
        .url()
        .join(location)
        .map_err(|_| ReadError::RedirectToNonsense(location.to_owned()))
}

/// Runs `work` until it is done or the run is aborted.
pub(crate) async fn cancellable<T>(
    cancel: &Cancel,
    work: impl Future<Output = Result<T, ReadError>>,
) -> Result<T, ReadError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ReadError::Cancelled),
        outcome = work => outcome,
    }
}

/// When a read has to be done by, and the time limit that set it.
#[derive(Clone, Copy)]
pub(crate) struct Deadline {
    at: Instant,
    limit: Duration,
}

impl Deadline {
    /// `limit` from now.
    pub(crate) fn after(limit: Duration) -> Self {
        Self {
            at: Instant::now() + limit,
            limit,
        }
    }

    pub(crate) fn at(self) -> Instant {
        self.at
    }

    /// Runs `work`, unless the deadline passes first.
    pub(crate) async fn bound<T>(
        self,
        work: impl Future<Output = Result<T, ReadError>>,
    ) -> Result<T, ReadError> {
        tokio::time::timeout_at(self.at, work)
            .await
            .unwrap_or(Err(ReadError::TimedOut(self.limit)))
    }
}
