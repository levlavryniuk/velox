//! How a plugin reaches the Messages API: who a request says it comes from, how the user logs
//! in, and how what goes over the wire is adjusted to fit.

use std::future::Future;

use serde_json::Value;
use velox_sdk::{
    AuthMethod, Credential, LoginCx, ProviderError, ProviderErrorKind, ToolDeclaration,
};

/// Turns a tool name between the name velox declared and the name the API uses.
pub(crate) type ToolNameMapping<'a> = &'a (dyn Fn(&str) -> String + Sync);

/// The ways one plugin's access to the Messages API differs from another's.
///
/// The API-key plugin uses [`ApiKey`], which changes nothing about the wire protocol. A plugin
/// that reaches the same API another way implements this and hands it to
/// [`Anthropic`](crate::Anthropic), which does the rest: models, thinking, caching, replay and
/// streaming. Only [`methods`](Self::methods) and [`headers`](Self::headers) are required; every
/// other method has the behaviour of an API key.
pub trait Access: Send + Sync + 'static {
    /// How a user can log in to a provider built on this.
    fn methods(&self) -> Vec<AuthMethod>;

    /// The headers, as name and value pairs, that authenticate a request made with
    /// `credential`. They are sent in addition to the request's protocol headers. They must not
    /// name `anthropic-version`, `accept` or `content-type`, which the provider owns. Header
    /// names must be unique, case-insensitively.
    ///
    /// # Errors
    ///
    /// Fails, normally with kind `Auth`, when `credential` cannot authenticate a request.
    fn headers(
        &self,
        credential: Option<&Credential>,
    ) -> Result<Vec<(String, String)>, ProviderError>;

    /// Logs the user in by `method`, one of [`methods`](Self::methods), for the provider named
    /// `provider`. The default asks for an API key and cannot do OAuth.
    fn login(
        &self,
        provider: &str,
        method: &AuthMethod,
        cx: &LoginCx,
    ) -> impl Future<Output = Result<Credential, ProviderError>> + Send {
        let provider = provider.to_owned();
        async move {
            match method {
                AuthMethod::ApiKey { env_vars } => {
                    velox_sdk::login::api_key(cx, &provider, env_vars).await
                }
                AuthMethod::OAuth => Err(ProviderError::new(
                    ProviderErrorKind::InvalidRequest,
                    format!("provider `{provider}` does not implement OAuth login"),
                )),
            }
        }
    }

    /// Renews `credential`, which the Core asks for shortly before it expires and once after a
    /// request was refused. The default cannot renew anything.
    fn refresh(
        &self,
        _credential: Credential,
    ) -> impl Future<Output = Result<Credential, ProviderError>> + Send {
        std::future::ready(Err(ProviderError::new(
            ProviderErrorKind::Auth,
            "this access cannot renew its credential",
        )))
    }

    /// Adjusts the body of `POST /v1/messages` after it is built and before it is sent; for
    /// instance to rewrite `system`. The default leaves it as it is.
    fn shape_body(&self, _body: &mut Value) {}

    /// The name the API is given for the tool velox calls `name`, in `tools` and in the calls
    /// the history replays. The default is `name` itself.
    fn wire_tool_name(&self, name: &str) -> String {
        name.to_owned()
    }

    /// The name of the tool in `declared` that a call the API names `wire` is for, the inverse
    /// of [`wire_tool_name`](Self::wire_tool_name). The default is `wire` itself.
    fn declared_tool_name(&self, wire: &str, _declared: &[ToolDeclaration]) -> String {
        wire.to_owned()
    }

    /// Sees every failure of a request before the Core does, and answers the error it should
    /// get. For a failure that can be put right by changing what the next request says, this is
    /// the place to do that and to mark the error retryable. The default passes it on.
    fn rejected(&self, error: ProviderError) -> ProviderError {
        error
    }
}

/// A static API key, sent as `x-api-key`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApiKey;

impl Access for ApiKey {
    fn methods(&self) -> Vec<AuthMethod> {
        vec![AuthMethod::ApiKey {
            env_vars: vec!["ANTHROPIC_API_KEY".to_owned()],
        }]
    }

    fn headers(
        &self,
        credential: Option<&Credential>,
    ) -> Result<Vec<(String, String)>, ProviderError> {
        let key = credential
            .and_then(Credential::as_api_key)
            .ok_or_else(|| ProviderError::new(ProviderErrorKind::Auth, "no API key stored"))?;
        Ok(vec![("x-api-key".to_owned(), key.to_owned())])
    }
}
