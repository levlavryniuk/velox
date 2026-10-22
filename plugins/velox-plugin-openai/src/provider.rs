//! The provider: requests to the Responses API or the Codex backend, whichever the credential
//! calls for.

use std::future::Future;
use std::time::Duration;

use futures_util::StreamExt;
use velox_sdk::{
    AuthMethod, Credential, EventSink, LoginCx, Model, Origin, PluginError, Provider, ProviderCx,
    ProviderError, ProviderErrorKind, Request, SseParser,
};

use crate::catalog::{self, Billing};
use crate::config::{Config, Endpoints};
use crate::credential::{Access, Subscription};
use crate::error::http_error;
use crate::oauth::{OAuth, ORIGINATOR};
use crate::request;
use crate::stream::Decoder;

/// Sent with every request to the Codex backend, which serves the Responses API under it as
/// the Codex CLI uses it.
const CODEX_BETA: &str = "responses=experimental";

/// OpenAI models through the Responses API.
///
/// An API key goes to the public API. A ChatGPT login goes to the Codex backend, which speaks the
/// same protocol with a few differences, so one provider serves both and the credential it is
/// handed decides.
pub(crate) struct OpenAi {
    id: String,
    endpoints: Endpoints,
    /// The models the config adds to the built-in ones.
    added: Vec<Model>,
    client: reqwest::Client,
    oauth: OAuth,
}

impl OpenAi {
    /// A provider with the id `id` that talks to the services `config` names.
    ///
    /// # Errors
    ///
    /// Fails when `config` is invalid.
    pub(crate) fn new(id: impl Into<String>, config: &Config) -> Result<Self, PluginError> {
        let endpoints = config.endpoints()?;
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .user_agent(concat!("velox-plugin-openai/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| PluginError::new(format!("cannot start the HTTP client: {error}")))?;
        Ok(Self {
            id: id.into(),
            oauth: OAuth::new(client.clone(), &endpoints),
            endpoints,
            added: config.models(),
            client,
        })
    }

    fn models_for(&self, billing: Billing) -> Vec<Model> {
        catalog::models(billing, &self.added)
    }

    /// Where requests made with `access` go.
    fn base_url(&self, access: &Access) -> &str {
        match access {
            Access::ApiKey(_) => &self.endpoints.api,
            Access::Subscription(_) => &self.endpoints.subscription,
        }
    }

    /// `POST /responses` for `request`.
    fn call(&self, access: &Access, body: &serde_json::Value) -> reqwest::RequestBuilder {
        let call = self
            .client
            .post(format!("{}/responses", self.base_url(access)))
            .header("accept", "text/event-stream")
            .json(body);
        match access {
            Access::ApiKey(key) => call.bearer_auth(key),
            Access::Subscription(Subscription {
                access_token,
                account_id,
                ..
            }) => call
                .bearer_auth(access_token)
                .header("chatgpt-account-id", account_id)
                .header("originator", ORIGINATOR)
                .header("openai-beta", CODEX_BETA),
        }
    }

    async fn request(
        &self,
        request: &Request,
        cx: &ProviderCx,
        sink: &EventSink,
    ) -> Result<(), ProviderError> {
        let access = Access::of(cx.credential())?;
        let model = self
            .models_for(access.billing())
            .into_iter()
            .find(|model| model.id == request.model);
        let origin = Origin {
            provider: self.id.clone(),
            model: request.model.clone(),
        };
        let body = request::body(request, &origin, model.as_ref(), &access);
        let response = send(self.call(&access, &body)).await?;

        let mut decoder = Decoder::new(model.as_ref());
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

impl Provider for OpenAi {
    fn id(&self) -> &str {
        &self.id
    }

    fn auth(&self) -> Vec<AuthMethod> {
        vec![
            AuthMethod::ApiKey {
                env_vars: vec!["OPENAI_API_KEY".to_owned()],
            },
            AuthMethod::OAuth,
        ]
    }

    async fn login(&self, method: &AuthMethod, cx: &LoginCx) -> Result<Credential, ProviderError> {
        match method {
            AuthMethod::ApiKey { env_vars } => {
                velox_sdk::login::api_key(cx, &self.id, env_vars).await
            }
            AuthMethod::OAuth => self
                .oauth
                .login(cx)
                .await
                .map(Subscription::into_credential),
        }
    }

    async fn refresh(&self, credential: Credential) -> Result<Credential, ProviderError> {
        match Access::of(Some(&credential))? {
            Access::ApiKey(_) => Err(ProviderError::new(
                ProviderErrorKind::Auth,
                "the API key was rejected, and a key cannot be renewed",
            )),
            Access::Subscription(subscription) => self
                .oauth
                .refresh(&subscription)
                .await
                .map(Subscription::into_credential),
        }
    }

    fn models(
        &self,
        cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send {
        let billing = cx
            .credential()
            .and_then(|credential| Access::of(Some(credential)).ok())
            .map_or(Billing::PerToken, |access| access.billing());
        std::future::ready(Ok(self.models_for(billing)))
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
