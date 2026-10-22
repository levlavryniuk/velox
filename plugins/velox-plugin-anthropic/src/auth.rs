//! How a request to the Messages API proves who sends it.

use velox_sdk::{AuthMethod, Credential, ProviderError, ProviderErrorKind};

/// Turns the credential the Core hands over into the headers of one request.
///
/// The API-key plugin uses [`ApiKey`]. A plugin that authenticates differently implements this
/// and hands it to [`Anthropic`](crate::Anthropic), which does the rest of the wire protocol.
pub trait Authenticate: Send + Sync + 'static {
    /// How a user can log in to a provider built on this.
    fn methods(&self) -> Vec<AuthMethod>;

    /// The headers, as name and value pairs, that authenticate a request made with
    /// `credential`. They are sent in addition to the ones the provider sets itself
    /// (`anthropic-version`, `content-type`, `accept`).
    ///
    /// # Errors
    ///
    /// Fails, normally with kind `Auth`, when `credential` cannot authenticate a request.
    fn headers(
        &self,
        credential: Option<&Credential>,
    ) -> Result<Vec<(String, String)>, ProviderError>;
}

/// A static API key, sent as `x-api-key`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApiKey;

impl Authenticate for ApiKey {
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
