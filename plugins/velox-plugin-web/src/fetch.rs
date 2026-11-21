//! The one HTTP client: plain `GET`s through the address gate.

use std::time::Duration;

use futures_util::StreamExt as _;
use reqwest::redirect::Policy;
use reqwest::{Client, Response, Url, header};
use velox_sdk::{Cancel, PluginError};

use crate::error::ReadError;
use crate::gate::{AllowPrivate, Gate};
use crate::network::Network;

/// A body read up to a cap.
pub(crate) struct Body {
    pub(crate) bytes: Vec<u8>,
    /// Whether the body went on past the cap.
    pub(crate) truncated: bool,
}

/// Fetches pages for the model. No cookies, no credentials, no proxy, no cache; redirects are
/// not followed.
pub(crate) struct Fetcher {
    client: Client,
    gate: Gate,
}

impl Fetcher {
    pub(crate) fn new(network: &Network, allow: AllowPrivate) -> Result<Self, PluginError> {
        let gate = Gate::new(allow);
        let client = Client::builder()
            .user_agent(concat!("velox/", env!("CARGO_PKG_VERSION")))
            .redirect(Policy::none())
            .no_proxy()
            .dns_resolver(gate.resolver(network.resolver.clone()))
            .build()
            .map_err(|error| {
                PluginError::new(format!("could not start the web client: {error}"))
            })?;
        Ok(Self { client, gate })
    }

    /// Asks for `url` and answers once the headers say there is a page to read.
    pub(crate) async fn get(&self, url: &Url) -> Result<Response, ReadError> {
        self.gate.check_url(url).map_err(ReadError::Refused)?;
        let response = self
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(|error| ReadError::from_transport(&error))?;
        let status = response.status();
        if status.is_redirection() {
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            return Err(ReadError::Redirect(location));
        }
        if status.is_success() {
            Ok(response)
        } else {
            Err(ReadError::Status(status))
        }
    }
}

impl Body {
    /// Reads `response` as it arrives, decompressed, and stops at `cap` bytes.
    pub(crate) async fn read(response: Response, cap: usize) -> Result<Self, ReadError> {
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| ReadError::from_transport(&error))?;
            let room = cap - bytes.len();
            if chunk.len() > room {
                bytes.extend_from_slice(chunk.get(..room).unwrap_or_default());
                return Ok(Self {
                    bytes,
                    truncated: true,
                });
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Self {
            bytes,
            truncated: false,
        })
    }
}

/// Runs `work` for at most `limit`, and not past the abort of the run.
pub(crate) async fn bounded<T>(
    cancel: &Cancel,
    limit: Duration,
    work: impl Future<Output = Result<T, ReadError>>,
) -> Result<T, ReadError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ReadError::Cancelled),
        outcome = tokio::time::timeout(limit, work) => {
            outcome.unwrap_or(Err(ReadError::TimedOut(limit)))
        }
    }
}
