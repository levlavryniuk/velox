//! A provider that logs in by OAuth or an API key, for the login tests, built for any transport.

use std::future::Future;
use std::process::ExitCode;
use std::sync::Arc;

use serde_json::{Map, Value};
use velox_sdk::{
    AuthMethod, Credential, EventSink, LoginCx, Model, Plugin, PluginBuilder, Provider, ProviderCx,
    ProviderError, ProviderErrorKind, Request,
};

use crate::provider::fake_model;

/// The id of the plugin [`login_plugin`] serves.
pub const LOGIN_ID: &str = "login";

/// The id of its provider.
pub const IDP: &str = "idp";

/// The page its OAuth login sends the user to.
pub const AUTH_URL: &str = "https://idp.example/authorize?state=s1";

/// The id of the model it offers once someone is logged in.
pub const IDP_MODEL: &str = "idp-1";

/// A plugin with one provider, `idp`, that offers no models until a credential is stored, and
/// takes any config.
///
/// Its `OAuth` login shows [`AUTH_URL`], asks for the code the page displays, reports its
/// progress and answers the credential `{"access_token": "token-<code>"}`. Its `ApiKey` login is
/// the SDK's.
#[must_use]
pub fn login_plugin() -> Arc<dyn Plugin> {
    login_builder().build()
}

/// The body of the login plugin binary: [`login_plugin`] served over stdio.
#[must_use = "return the exit code from `main`"]
pub fn run_login_plugin() -> ExitCode {
    velox_sdk::run(login_builder())
}

/// Takes any config section, which it ignores: the login tests that add an endpoint to a plugin
/// have one to add it to.
fn login_builder() -> PluginBuilder<Value> {
    PluginBuilder::with_config(LOGIN_ID).provider(Idp)
}

/// The credential [`login_plugin`]'s OAuth login stores for `code`.
#[must_use]
pub fn credential_for(code: &str) -> Credential {
    Credential {
        expires_at: None,
        data: Map::from_iter([(
            "access_token".to_owned(),
            Value::String(format!("token-{code}")),
        )]),
    }
}

struct Idp;

impl Provider for Idp {
    fn id(&self) -> &str {
        IDP
    }

    fn auth(&self) -> Vec<AuthMethod> {
        vec![
            AuthMethod::OAuth,
            AuthMethod::ApiKey {
                env_vars: vec!["IDP_API_KEY".to_owned()],
            },
        ]
    }

    async fn login(&self, method: &AuthMethod, cx: &LoginCx) -> Result<Credential, ProviderError> {
        match method {
            AuthMethod::OAuth => {
                cx.show_auth_url(AUTH_URL, Some("Sign in and copy the code".to_owned()))
                    .await?;
                let code = cx.text("Code from the page").await?;
                cx.show_progress("Exchanging the code").await?;
                Ok(credential_for(&code))
            }
            AuthMethod::ApiKey { env_vars } => velox_sdk::login::api_key(cx, IDP, env_vars).await,
        }
    }

    /// Offers a model to whoever has logged in, and none to anyone else.
    fn models(
        &self,
        cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send {
        let models = cx.credential().map(|_| Model {
            id: IDP_MODEL.to_owned(),
            name: "Idp 1".to_owned(),
            ..fake_model()
        });
        std::future::ready(Ok(models.into_iter().collect()))
    }

    fn stream(
        &self,
        _request: Request,
        _cx: &ProviderCx,
        _sink: EventSink,
    ) -> impl Future<Output = Result<(), ProviderError>> + Send {
        std::future::ready(Err(ProviderError::new(
            ProviderErrorKind::Other,
            "the idp provider only logs in",
        )))
    }
}
