//! Logging in to providers and out of them.
//!
//! The provider does the logging in, talking to the user through the plugin's own connection to
//! the Core; all the Core does is store what comes back and list the provider's models again,
//! since what a provider offers may depend on who is logged in.

use std::sync::Arc;

use velox_plugin::{Cancel, LoginCx};
use velox_protocol::AuthMethod;

use crate::core::Inner;
use crate::credentials::{CredentialError, Credentials};
use crate::error::AuthError;
use crate::load::ProviderHandle;

/// A provider the user can log in to, as `/login` and `/logout` list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderLogin {
    /// The provider id.
    pub provider: String,
    /// The ways to log in to it, as the provider declared them.
    pub methods: Vec<AuthMethod>,
    /// Whether a credential is stored for it.
    pub logged_in: bool,
}

/// The providers that declare a way to log in, in config order.
pub(crate) fn logins(inner: &Inner) -> Result<Vec<ProviderLogin>, CredentialError> {
    let loaded = inner.loaded();
    loaded
        .loginable()
        .map(|handle| {
            Ok(ProviderLogin {
                provider: handle.id().to_owned(),
                methods: handle.declaration.auth.clone(),
                logged_in: inner.credentials.is_stored(handle)?,
            })
        })
        .collect()
}

/// Logs in to `provider` by `method` and stores the credential it gives.
pub(crate) async fn login(
    inner: &Inner,
    provider: &str,
    method: &AuthMethod,
    cancel: &Cancel,
) -> Result<(), AuthError> {
    let handle = find(inner, provider)?;
    log_in(&inner.credentials, &handle, method, cancel).await?;
    relist_models(inner, &handle).await;
    Ok(())
}

/// Has `provider` log the user in by `method`, and stores the credential it gives.
pub(crate) async fn log_in(
    credentials: &Credentials,
    provider: &ProviderHandle,
    method: &AuthMethod,
    cancel: &Cancel,
) -> Result<(), AuthError> {
    if !provider.declaration.auth.contains(method) {
        return Err(AuthError::UnknownMethod {
            provider: provider.id().to_owned(),
        });
    }
    let cx = LoginCx::new(cancel.clone());
    let credential = provider
        .plugin
        .login(provider.id(), method, &cx)
        .await
        .map_err(AuthError::Failed)?;
    credentials.store(provider, credential)?;
    Ok(())
}

/// Forgets the credential of `provider`.
pub(crate) async fn logout(inner: &Inner, provider: &str) -> Result<(), AuthError> {
    let handle = find(inner, provider)?;
    inner.credentials.forget(&handle)?;
    relist_models(inner, &handle).await;
    Ok(())
}

fn find(inner: &Inner, provider: &str) -> Result<Arc<ProviderHandle>, AuthError> {
    inner
        .loaded()
        .provider(provider)
        .ok_or_else(|| AuthError::UnknownProvider {
            provider: provider.to_owned(),
        })
}

async fn relist_models(inner: &Inner, handle: &ProviderHandle) {
    inner
        .loaded()
        .relist_models(handle, &inner.credentials)
        .await;
}
