//! Credentials, and how a provider says it needs one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// What a provider needs to authenticate: an API key or OAuth tokens.
///
/// The Core stores it per provider id and hands it to the provider with every `models` and
/// `stream` call, so providers hold no auth state. Apart from `expires_at` it is opaque to the
/// Core: the provider that wrote it reads it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Credential {
    /// When the credential stops working, in Unix seconds. The Core asks the provider to
    /// [`refresh`](crate::method::REFRESH) it shortly before; `None` never expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// Everything else, in whatever shape the provider chooses.
    #[serde(flatten)]
    pub data: Map<String, Value>,
}

/// The `data` key an API key is stored under.
const API_KEY: &str = "api_key";

impl Credential {
    /// An API key, which never expires: `{"api_key": "<key>"}`.
    #[must_use]
    pub fn api_key(key: impl Into<String>) -> Self {
        Self {
            expires_at: None,
            data: Map::from_iter([(API_KEY.to_owned(), Value::String(key.into()))]),
        }
    }

    /// The API key of a credential made by [`api_key`](Self::api_key).
    #[must_use]
    pub fn as_api_key(&self) -> Option<&str> {
        self.data.get(API_KEY)?.as_str()
    }
}

/// A way to log in to a provider. A provider that declares none needs no credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthMethod {
    /// A static API key.
    ApiKey {
        /// The environment variables that may already hold the key, most preferred first. Login
        /// offers the first one that is set, so nobody has to paste a key they have exported.
        #[serde(default)]
        env_vars: Vec<String>,
    },
    /// OAuth: the provider runs the whole flow in `login`, through the interaction, and renews
    /// the tokens in `refresh`.
    #[serde(rename = "oauth")]
    OAuth,
}

impl AuthMethod {
    /// How the way to log in is named to the user.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::ApiKey { .. } => "API key",
            Self::OAuth => "OAuth",
        }
    }
}
