//! The provider: requests to the API, and the model catalog they depend on.

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use velox_sdk::{
    AuthMethod, Credential, EventSink, LoginCx, Model, ModelCost, Origin, PluginError, Provider,
    ProviderCx, ProviderError, ProviderErrorKind, Request, SseParser,
};

use crate::access::Access;
use crate::catalog::{Catalog, Entry, Lookup, Page};
use crate::config::{CacheRetention, Config};
use crate::error::http_error;
use crate::request::{self, Settings};
use crate::stream::Decoder;

/// The API version every request pins. Features arrive as new request fields, not new versions.
const API_VERSION: &str = "2023-06-01";
/// How many models a page of the models list holds, at most.
const MODELS_PAGE_SIZE: u32 = 1000;
/// Headers only the Messages API transport chooses, never an [`Access`] implementation.
const PROVIDER_OWNED_HEADERS: [&str; 3] = ["anthropic-version", "accept", "content-type"];

/// Claude through the Messages API.
///
/// `A` decides how the API is reached. The plugin uses [`ApiKey`](crate::ApiKey); a plugin that
/// reaches the same API another way builds this with its own [`Access`] and gets the models,
/// thinking, caching, replay and streaming along with it.
pub struct Anthropic<A> {
    id: String,
    base_url: String,
    auth: A,
    cache: CacheRetention,
    prices: BTreeMap<String, ModelCost>,
    client: reqwest::Client,
    catalog: Catalog,
}

impl<A: Access> Anthropic<A> {
    /// A provider with the id `id` that talks to the API `config` names.
    ///
    /// # Errors
    ///
    /// Fails when `config` is invalid.
    pub fn new(id: impl Into<String>, config: &Config, auth: A) -> Result<Self, PluginError> {
        Ok(Self {
            id: id.into(),
            base_url: config.validated_base_url()?,
            auth,
            cache: config.cache_retention(),
            prices: config.prices().clone(),
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .read_timeout(config.stall_timeout())
                .build()
                .map_err(|error| {
                    PluginError::new(format!("cannot start the HTTP client: {error}"))
                })?,
            catalog: Catalog::default(),
        })
    }

    /// A request to `path` with the protocol headers `headers` needs, plus the access headers.
    fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        cx: &ProviderCx,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::RequestBuilder, ProviderError> {
        let mut all = HeaderMap::new();
        all.insert("anthropic-version", HeaderValue::from_static(API_VERSION));
        for &(name, value) in headers {
            insert_header(&mut all, name, value, HeaderSource::Protocol)?;
        }
        for (name, value) in self.auth.headers(cx.credential())? {
            if PROVIDER_OWNED_HEADERS
                .iter()
                .any(|reserved| name.eq_ignore_ascii_case(reserved))
            {
                return Err(ProviderError::new(
                    ProviderErrorKind::InvalidRequest,
                    format!("access must not set the provider-owned `{name}` header"),
                ));
            }
            insert_header(&mut all, &name, &value, HeaderSource::Access)?;
        }
        Ok(self
            .client
            .request(method, format!("{}{path}", self.base_url))
            .headers(all))
    }

    /// Reads the whole models list, page by page, and remembers it.
    async fn fetch_catalog(&self, cx: &ProviderCx) -> Result<Vec<Entry>, ProviderError> {
        let mut entries = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut query = vec![("limit", MODELS_PAGE_SIZE.to_string())];
            query.extend(cursor.map(|after| ("after_id", after)));
            let call = self
                .call(reqwest::Method::GET, "/v1/models", cx, &[])?
                .query(&query);
            let response = send(call).await?;
            let page: Page = response.json().await.map_err(|error| {
                ProviderError::new(
                    ProviderErrorKind::Other,
                    format!("malformed models list: {error}"),
                )
            })?;
            cursor = page.next_cursor().map(str::to_owned);
            entries.extend(page.entries(&self.prices));
            if cursor.is_none() {
                break;
            }
        }
        self.catalog.remember(&entries);
        Ok(entries)
    }

    /// What the models API said about `model`; `None` when it did not list it. Asks the API
    /// the first time, in case the Core never listed the models.
    async fn entry(&self, model: &str, cx: &ProviderCx) -> Result<Option<Entry>, ProviderError> {
        match self.catalog.lookup(model) {
            Lookup::Listed(entry) => Ok(Some(*entry)),
            Lookup::Unlisted => Ok(None),
            Lookup::NotFetched => Ok(self
                .fetch_catalog(cx)
                .await?
                .into_iter()
                .find(|entry| entry.model.id == model)),
        }
    }

    async fn request(
        &self,
        request: &Request,
        cx: &ProviderCx,
        sink: &EventSink,
    ) -> Result<(), ProviderError> {
        let entry = self.entry(&request.model, cx).await?;
        let origin = Origin {
            provider: self.id.clone(),
            model: request.model.clone(),
        };
        let mut body = request::body(
            request,
            &Settings {
                origin: &origin,
                entry: entry.as_ref(),
                cache: self.cache,
                tool_name: &|name| self.auth.wire_tool_name(name),
            },
        );
        self.auth.shape_body(&mut body);
        let call = self
            .call(
                reqwest::Method::POST,
                "/v1/messages",
                cx,
                &[("accept", "text/event-stream")],
            )?
            .json(&body);
        let response = send(call).await?;

        let declared_tool_name = |wire: &str| self.auth.declared_tool_name(wire, &request.tools);
        let mut decoder = Decoder::new(
            entry.as_ref().map(|entry| &entry.model),
            &declared_tool_name,
        );
        let mut parser = SseParser::default();
        let mut bytes = response.bytes_stream();
        while let Some(chunk) = bytes.next().await {
            let chunk = chunk.map_err(|error| network_error(&error))?;
            if decoded(&mut decoder, parser.push(&chunk)?, sink)? {
                return Ok(());
            }
        }
        if decoded(&mut decoder, parser.finish()?, sink)? {
            return Ok(());
        }
        Err(Decoder::end_of_stream())
    }
}

/// Hands complete SSE payloads to `decoder`; `true` means the stream completed.
fn decoded(
    decoder: &mut Decoder<'_>,
    payloads: impl IntoIterator<Item = String>,
    sink: &EventSink,
) -> Result<bool, ProviderError> {
    for payload in payloads {
        if decoder.handle(&payload, sink)? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl<A: Access> Provider for Anthropic<A> {
    fn id(&self) -> &str {
        &self.id
    }

    fn auth(&self) -> Vec<AuthMethod> {
        self.auth.methods()
    }

    async fn login(&self, method: &AuthMethod, cx: &LoginCx) -> Result<Credential, ProviderError> {
        self.auth.login(&self.id, method, cx).await
    }

    async fn refresh(&self, credential: Credential) -> Result<Credential, ProviderError> {
        self.auth.refresh(credential).await
    }

    async fn models(&self, cx: &ProviderCx) -> Result<Vec<Model>, ProviderError> {
        self.fetch_catalog(cx)
            .await
            .map(|entries| entries.into_iter().map(|entry| entry.model).collect())
            .map_err(|error| self.auth.rejected(error))
    }

    async fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> Result<(), ProviderError> {
        tokio::select! {
            () = cx.cancel().cancelled() => {
                Err(ProviderError::new(ProviderErrorKind::Cancelled, "cancelled"))
            }
            result = self.request(&request, cx, &sink) => result.map_err(|error| self.auth.rejected(error)),
        }
    }
}

/// Where a header value came from, which decides what an invalid value means.
#[derive(Clone, Copy)]
enum HeaderSource {
    /// The transport chose the header; a bad value is a programming error.
    Protocol,
    /// The access supplied the header; a bad value commonly means its credential is unusable.
    Access,
}

impl HeaderSource {
    fn name(self) -> &'static str {
        match self {
            Self::Protocol => "protocol",
            Self::Access => "access",
        }
    }

    fn invalid_value_kind(self) -> ProviderErrorKind {
        match self {
            Self::Protocol => ProviderErrorKind::InvalidRequest,
            Self::Access => ProviderErrorKind::Auth,
        }
    }
}

/// Inserts one header into `headers`, rejecting malformed names, malformed values and duplicates.
fn insert_header(
    headers: &mut HeaderMap,
    name: &str,
    value: &str,
    source: HeaderSource,
) -> Result<(), ProviderError> {
    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
        ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            format!(
                "{} supplied an invalid header name `{name}`: {error}",
                source.name()
            ),
        )
    })?;
    let value = HeaderValue::from_str(value).map_err(|error| {
        ProviderError::new(
            source.invalid_value_kind(),
            format!(
                "{} supplied an invalid value for `{name}`: {error}",
                source.name()
            ),
        )
    })?;
    if headers.contains_key(&name) {
        return Err(ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            format!(
                "{} supplied the `{name}` header more than once",
                source.name()
            ),
        ));
    }
    headers.insert(name, value);
    Ok(())
}

/// Sends `call`, and turns an unsuccessful answer into the error it describes.
async fn send(call: reqwest::RequestBuilder) -> Result<reqwest::Response, ProviderError> {
    let response = call.send().await.map_err(|error| network_error(&error))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
        .map(Duration::from_secs);
    let body = response.text().await.unwrap_or_default();
    Err(http_error(status.as_u16(), &body, retry_after))
}

/// A request that failed on the way. One that timed out once connected got nothing for the
/// stall timeout, which reqwest's own message does not say.
fn network_error(error: &reqwest::Error) -> ProviderError {
    let message = if error.is_timeout() && !error.is_connect() {
        format!("{error}: the stream stalled, sending nothing for too long")
    } else {
        error.to_string()
    };
    ProviderError::new(ProviderErrorKind::Network, message)
}
