//! The author-facing `Provider` trait.

use std::future::Future;

use velox_plugin::{EventSink, LoginCx, ProviderCx};
use velox_protocol::{AuthMethod, Credential, Model, ProviderError, ProviderErrorKind, Request};

/// The argument text a model wrote for a tool call, as JSON. Text that is empty is no
/// arguments. Text that is not JSON is passed on as a string, which the Core's schema validation
/// rejects like any other malformed call.
#[must_use]
pub fn tool_arguments(text: &str) -> serde_json::Value {
    if text.trim().is_empty() {
        return serde_json::json!({});
    }
    serde_json::from_str(text).unwrap_or_else(|_| serde_json::Value::String(text.to_owned()))
}

/// A connection from the Core to an LLM service: its models and streaming.
///
/// Authors write `async fn` in their impl; the `Send` bound on the returned futures is what the
/// Core needs to drive them from any task. Providers never retry: they classify failures with
/// [`ProviderError`] and the Core decides. They hold no auth state either: the credential the
/// Core stored for the provider arrives in [`ProviderCx::credential`].
pub trait Provider: Send + Sync + 'static {
    /// The provider id; models are addressed as `provider_id/model_id`.
    fn id(&self) -> &str;

    /// How a user can log in to this provider. The default, none, declares a provider that needs
    /// no credential; any other makes the Core refuse to start a run without a stored one.
    fn auth(&self) -> Vec<AuthMethod> {
        Vec::new()
    }

    /// Logs the user in by `method`, one of the methods [`auth`](Self::auth) declared, and
    /// answers the credential for the Core to store. It talks to the user through `cx`, however
    /// the Front-end shows it.
    ///
    /// The default asks for an API key (see [`login::api_key`](crate::login::api_key)) and cannot
    /// do OAuth, so a provider that declares [`AuthMethod::OAuth`] implements this.
    fn login(
        &self,
        method: &AuthMethod,
        cx: &LoginCx,
    ) -> impl Future<Output = Result<Credential, ProviderError>> + Send {
        let provider = self.id().to_owned();
        async move {
            match method {
                AuthMethod::ApiKey { env_vars } => {
                    crate::login::api_key(cx, &provider, env_vars).await
                }
                AuthMethod::OAuth => Err(ProviderError::new(
                    ProviderErrorKind::InvalidRequest,
                    format!("provider `{provider}` does not implement OAuth login"),
                )),
            }
        }
    }

    /// Renews `credential`, which the Core calls shortly before it expires and once after this
    /// provider answered `Auth`. The default cannot renew anything, so such a rejection ends the
    /// run.
    fn refresh(
        &self,
        credential: Credential,
    ) -> impl Future<Output = Result<Credential, ProviderError>> + Send {
        drop(credential);
        std::future::ready(Err(ProviderError::new(
            ProviderErrorKind::Auth,
            format!("provider `{}` cannot refresh its credential", self.id()),
        )))
    }

    /// The models this provider offers. May be a static list.
    fn models(
        &self,
        cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send;

    /// Runs one request, pushing events into `sink` as they arrive.
    ///
    /// Returns `Ok` once the stream ended with a `Done` event. When the call is cancelled it
    /// stops and returns an error of kind `Cancelled`.
    fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> impl Future<Output = Result<(), ProviderError>> + Send;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::tool_arguments;

    #[test]
    fn argument_text_is_json_when_it_can_be_and_itself_when_it_cannot() {
        assert_eq!(tool_arguments(r#"{"path": "a"}"#), json!({"path": "a"}));
        assert_eq!(tool_arguments(" \n"), json!({}));
        assert_eq!(tool_arguments("{\"path\": "), json!("{\"path\": "));
    }
}
