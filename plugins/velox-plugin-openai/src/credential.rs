//! The two shapes of credential this provider stores, and how each is told apart.

use serde_json::Value;
use velox_sdk::{Credential, ProviderError, ProviderErrorKind};

use crate::catalog::Billing;

const ACCESS_TOKEN: &str = "access_token";
const REFRESH_TOKEN: &str = "refresh_token";
const ACCOUNT_ID: &str = "account_id";

/// A signed-in ChatGPT account: what requests to the subscription backend carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Subscription {
    pub(crate) access_token: String,
    pub(crate) refresh_token: String,
    /// The ChatGPT account the tokens belong to; the backend wants it in a header.
    pub(crate) account_id: String,
    /// When the access token stops working, in Unix seconds.
    pub(crate) expires_at: Option<u64>,
}

impl Subscription {
    /// The credential the Core stores for this login.
    pub(crate) fn into_credential(self) -> Credential {
        Credential {
            expires_at: self.expires_at,
            data: [
                (ACCESS_TOKEN, self.access_token),
                (REFRESH_TOKEN, self.refresh_token),
                (ACCOUNT_ID, self.account_id),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), Value::String(value)))
            .collect(),
        }
    }

    /// The login `credential` stores, if it is one.
    pub(crate) fn from_credential(credential: &Credential) -> Option<Self> {
        let field = |key: &str| credential.data.get(key)?.as_str().map(str::to_owned);
        Some(Self {
            access_token: field(ACCESS_TOKEN)?,
            refresh_token: field(REFRESH_TOKEN)?,
            account_id: field(ACCOUNT_ID)?,
            expires_at: credential.expires_at,
        })
    }
}

/// How a request proves who sends it, which also decides where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Access {
    /// An API key, for the public API.
    ApiKey(String),
    /// A ChatGPT subscription, for the Codex backend.
    Subscription(Subscription),
}

impl Access {
    /// The access `credential` gives.
    ///
    /// # Errors
    ///
    /// Fails with kind `Auth` when there is no credential, or it is neither an API key nor a
    /// subscription login.
    pub(crate) fn of(credential: Option<&Credential>) -> Result<Self, ProviderError> {
        let credential = credential
            .ok_or_else(|| ProviderError::new(ProviderErrorKind::Auth, "no credential stored"))?;
        if let Some(key) = credential.as_api_key() {
            return Ok(Self::ApiKey(key.to_owned()));
        }
        Subscription::from_credential(credential)
            .map(Self::Subscription)
            .ok_or_else(|| {
                ProviderError::new(
                    ProviderErrorKind::Auth,
                    "the stored credential is neither an API key nor a ChatGPT login",
                )
            })
    }
}

impl Access {
    /// How the requests made with this access are paid for.
    pub(crate) fn billing(&self) -> Billing {
        match self {
            Self::ApiKey(_) => Billing::PerToken,
            Self::Subscription(_) => Billing::Subscription,
        }
    }
}
