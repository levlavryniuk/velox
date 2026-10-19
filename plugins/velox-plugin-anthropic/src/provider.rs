//! The provider: requests to the API, and the model catalog they depend on.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use velox_sdk::{
    AuthMethod, EventSink, Model, ModelCost, Origin, PluginError, Provider, ProviderCx,
    ProviderError, ProviderErrorKind, Request, SseParser,
};

use std::collections::BTreeMap;

use crate::auth::Authenticate;
use crate::catalog::{Entry, Page};
use crate::config::{CacheRetention, Config};
use crate::error::http_error;
use crate::request::{self, Settings};
use crate::stream::Decoder;

/// The API version every request pins. Features arrive as new request fields, not new versions.
const API_VERSION: &str = "2023-06-01";
/// How many models a page of the models list holds, at most.
const MODELS_PAGE_SIZE: u32 = 1000;

/// Claude through the Messages API.
///
/// `A` decides how requests authenticate. The plugin uses [`ApiKey`](crate::ApiKey); a plugin
/// that reaches the same API another way builds this with its own [`Authenticate`] and gets the
/// models, thinking, caching, replay and streaming along with it.
pub struct Anthropic<A> {
    id: String,
    base_url: String,
    auth: A,
    cache: CacheRetention,
    prices: BTreeMap<String, ModelCost>,
    client: reqwest::Client,
    /// What the models API listed, once it has been asked. A request needs it to know how the
    /// model takes thinking and what its tokens cost, and the Core's request names only the id.
    catalog: Mutex<Option<HashMap<String, Entry>>>,
}

impl<A: Authenticate> Anthropic<A> {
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
            // Building only fails when the TLS backend cannot initialise; the default client
            // then fails the same way on the first request, with a proper `ProviderError`.
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
            catalog: Mutex::new(None),
        })
    }

    /// A request to `path` with the headers every call carries.
    fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        cx: &ProviderCx,
    ) -> Result<reqwest::RequestBuilder, ProviderError> {
        let mut call = self
            .client
            .request(method, format!("{}{path}", self.base_url))
            .header("anthropic-version", API_VERSION);
        for (name, value) in self.auth.headers(cx.credential())? {
            call = call.header(name, value);
        }
        Ok(call)
    }

    /// Reads the whole models list, page by page, and remembers it.
    async fn fetch_catalog(&self, cx: &ProviderCx) -> Result<Vec<Entry>, ProviderError> {
        let mut entries = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut query = vec![("limit", MODELS_PAGE_SIZE.to_string())];
            query.extend(cursor.map(|after| ("after_id", after)));
            let call = self
                .call(reqwest::Method::GET, "/v1/models", cx)?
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
        *self.lock_catalog() = Some(
            entries
                .iter()
                .map(|entry| (entry.model.id.clone(), entry.clone()))
                .collect(),
        );
        Ok(entries)
    }

    /// What the models API said about `model`; `None` when it did not list it. Asks the API
    /// the first time, in case the Core never listed the models.
    async fn entry(&self, model: &str, cx: &ProviderCx) -> Result<Option<Entry>, ProviderError> {
        let known = self
            .lock_catalog()
            .as_ref()
            .map(|catalog| catalog.get(model).cloned());
        match known {
            Some(entry) => Ok(entry),
            None => Ok(self
                .fetch_catalog(cx)
                .await?
                .into_iter()
                .find(|entry| entry.model.id == model)),
        }
    }

    fn lock_catalog(&self) -> std::sync::MutexGuard<'_, Option<HashMap<String, Entry>>> {
        self.catalog.lock().unwrap_or_else(PoisonError::into_inner)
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
        let body = request::body(
            request,
            &Settings {
                origin: &origin,
                entry: entry.as_ref(),
                cache: self.cache,
            },
        );
        let call = self
            .call(reqwest::Method::POST, "/v1/messages", cx)?
            .header("accept", "text/event-stream")
            .json(&body);
        let response = send(call).await?;

        let mut decoder = Decoder::new(entry.as_ref().map(|entry| &entry.model));
        let mut parser = SseParser::default();
        let mut bytes = response.bytes_stream();
        while let Some(chunk) = bytes.next().await {
            let chunk = chunk.map_err(|error| network_error(&error))?;
            for data in parser.push(&chunk) {
                if decoder.handle(&data, sink)? {
                    return Ok(());
                }
            }
        }
        for data in parser.finish() {
            if decoder.handle(&data, sink)? {
                return Ok(());
            }
        }
        Err(Decoder::end_of_stream())
    }
}

impl<A: Authenticate> Provider for Anthropic<A> {
    fn id(&self) -> &str {
        &self.id
    }

    fn auth(&self) -> Vec<AuthMethod> {
        self.auth.methods()
    }

    async fn models(&self, cx: &ProviderCx) -> Result<Vec<Model>, ProviderError> {
        Ok(self
            .fetch_catalog(cx)
            .await?
            .into_iter()
            .map(|entry| entry.model)
            .collect())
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
            result = self.request(&request, cx, &sink) => result,
        }
    }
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

fn network_error(error: &reqwest::Error) -> ProviderError {
    ProviderError::new(ProviderErrorKind::Network, error.to_string())
}
