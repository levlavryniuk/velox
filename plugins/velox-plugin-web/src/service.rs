//! Calls to the vendors behind search and the hosted readers: JSON in, a bounded answer out,
//! through the address gate and within the limits on requests in flight, like every other
//! request.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{self, HeaderMap};
use reqwest::{Client, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde_json::Value;
use velox_sdk::PluginError;

use crate::challenge;
use crate::cooldown::Pause;
use crate::fetch::read_capped;
use crate::gate::Gate;
use crate::limits::ANSWER_CAP;
use crate::network::Resolver;
use crate::slots::Slots;

/// What went wrong, in the words the model gets. Never which vendor it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    RateLimited,
    TimedOut,
    Unavailable,
    Unreadable,
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RateLimited => "was rate-limited",
            Self::TimedOut => "timed out",
            Self::Unavailable => "was unavailable",
            Self::Unreadable => "gave an answer that could not be read",
        })
    }
}

/// Why a vendor could not be used this time, and how long to leave it alone for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) class: Class,
    pub(crate) pause: Pause,
}

impl Failure {
    /// A rate limit or a bot check, which ends after `stated` when the vendor says so.
    pub(crate) fn rate_limited(stated: Option<Duration>) -> Self {
        Self {
            class: Class::RateLimited,
            pause: Pause::RateLimit { stated },
        }
    }

    /// No answer in the time the vendor was given.
    pub(crate) fn timed_out() -> Self {
        Self {
            class: Class::TimedOut,
            pause: Pause::Short,
        }
    }

    /// A server error or a connection that failed: the vendor is down for now.
    pub(crate) fn down() -> Self {
        Self {
            class: Class::Unavailable,
            pause: Pause::Short,
        }
    }

    /// The vendor refused this request, which says nothing about the next one.
    pub(crate) fn refused() -> Self {
        Self {
            class: Class::Unavailable,
            pause: Pause::None,
        }
    }

    /// An answer that is not what the vendor documents.
    pub(crate) fn unreadable() -> Self {
        Self {
            class: Class::Unreadable,
            pause: Pause::None,
        }
    }
}

/// A vendor's answer, read whole.
pub(crate) struct Answer {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    /// The answer when it is a success to read, or else the failure its status says.
    pub(crate) fn success(self) -> Result<Self, Failure> {
        if self.is_challenge() {
            return Err(Failure::rate_limited(None));
        }
        match self.status {
            status if status.is_success() => Ok(self),
            StatusCode::TOO_MANY_REQUESTS => Err(Failure::rate_limited(self.retry_after())),
            status if status.is_server_error() => Err(Failure::down()),
            _ => Err(Failure::refused()),
        }
    }

    /// The body as JSON.
    pub(crate) fn json<T: DeserializeOwned>(&self) -> Result<T, Failure> {
        serde_json::from_slice(&self.body).map_err(|_| Failure::unreadable())
    }

    /// How long the vendor asks to be left alone, when it says so in seconds.
    pub(crate) fn retry_after(&self) -> Option<Duration> {
        let seconds = self.headers.get(header::RETRY_AFTER)?.to_str().ok()?;
        seconds.trim().parse().ok().map(Duration::from_secs)
    }

    /// Whether a bot check was served in place of the answer.
    pub(crate) fn is_challenge(&self) -> bool {
        let is_html = self
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/html"));
        challenge::in_headers(&self.headers)
            || (is_html && challenge::in_html(&String::from_utf8_lossy(&self.body)))
    }
}

/// Makes the calls to the vendors.
pub(crate) struct Caller {
    client: Client,
    gate: Gate,
    slots: Arc<Slots>,
}

impl Caller {
    /// Calls that look up names with `resolver`.
    pub(crate) fn new(
        resolver: Arc<dyn Resolver>,
        gate: &Gate,
        slots: Arc<Slots>,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            client: gate.client(resolver)?,
            gate: gate.clone(),
            slots,
        })
    }

    /// Posts `body` as JSON to `url` with the extra `headers`, and reads the answer whatever its
    /// status.
    pub(crate) async fn post(
        &self,
        url: &Url,
        headers: &[(&'static str, &'static str)],
        body: &Value,
    ) -> Result<Answer, Failure> {
        self.gate.check_url(url).map_err(|_| Failure::refused())?;
        let _slot = self.slots.take(url).await.map_err(|_| Failure::down())?;
        let mut request = self
            .client
            .post(url.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.to_string());
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = request.send().await.map_err(|_| Failure::down())?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = read_capped(response, ANSWER_CAP)
            .await
            .map_err(|_| Failure::down())?;
        if body.truncated {
            return Err(Failure::unreadable());
        }
        Ok(Answer {
            status,
            headers,
            body: body.bytes,
        })
    }
}
