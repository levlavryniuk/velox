//! Asking the Codex backend which models the signed-in account can use:
//! `GET {subscription_url}/models?client_version=..`, the call the Codex CLI makes to fill its
//! own model picker.
//!
//! The answer is account-dependent and moves with every Codex release, so it replaces the
//! built-in snapshot for a subscription login whenever it can be had.

use serde::Deserialize;
use velox_sdk::ThinkingLevel::{High, Low, Medium, Minimal, Off, Xhigh};
use velox_sdk::{Modality, Model, ProviderError, ProviderErrorKind, ThinkingLevel, http};

use crate::catalog::MAX_OUTPUT;
use crate::credential::Subscription;
use crate::error::http_error;
use crate::oauth::ORIGINATOR;

/// The Codex release whose catalogue this plugin understands. The backend hides the models that
/// need a newer client than the one it is told about, so this is what lets new models through.
const CODEX_CLIENT_VERSION: &str = "0.166.0";

/// The only visibility the Codex picker shows; the others are internal or retired.
const LISTED: &str = "list";

/// The body of the models endpoint, of which only what velox uses is read.
#[derive(Deserialize)]
struct Listing {
    models: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    slug: String,
    display_name: Option<String>,
    #[serde(default)]
    visibility: String,
    context_window: u32,
    #[serde(default)]
    input_modalities: Vec<String>,
    #[serde(default)]
    supported_reasoning_levels: Vec<Effort>,
}

#[derive(Deserialize)]
struct Effort {
    effort: String,
}

impl Listed {
    fn into_model(self) -> Model {
        Model {
            name: self.display_name.unwrap_or_else(|| self.slug.clone()),
            id: self.slug,
            context_window: self.context_window,
            max_output: MAX_OUTPUT,
            input: modalities(&self.input_modalities),
            thinking_levels: self
                .supported_reasoning_levels
                .iter()
                .filter_map(|supported| level(&supported.effort))
                .collect(),
            // A subscription pays by the month, not by the token.
            cost: None,
        }
    }
}

/// The modalities among `names`; a model that names none reads text.
fn modalities(names: &[String]) -> Vec<Modality> {
    let mut modalities = vec![Modality::Text];
    if names.iter().any(|name| name == "image") {
        modalities.push(Modality::Image);
    }
    modalities
}

/// The level of the Core's scale an upstream `reasoning.effort` is, if there is one. The scale
/// ends at `xhigh`, so upstream `max` and `ultra` are left out.
fn level(effort: &str) -> Option<ThinkingLevel> {
    match effort {
        "none" => Some(Off),
        "minimal" => Some(Minimal),
        "low" => Some(Low),
        "medium" => Some(Medium),
        "high" => Some(High),
        "xhigh" => Some(Xhigh),
        _ => None,
    }
}

/// The models `subscription` can use, as the backend at `base_url` lists them.
pub(crate) async fn list(
    client: &reqwest::Client,
    base_url: &str,
    subscription: &Subscription,
) -> Result<Vec<Model>, ProviderError> {
    let call = client
        .get(format!("{base_url}/models"))
        .query(&[("client_version", CODEX_CLIENT_VERSION)])
        .bearer_auth(&subscription.access_token)
        .header("chatgpt-account-id", &subscription.account_id)
        .header("originator", ORIGINATOR);
    let response = http::send(call, http_error).await?;
    let listing: Listing = response.json().await.map_err(|error| {
        ProviderError::new(
            ProviderErrorKind::Other,
            format!("the Codex model list is not one velox understands: {error}"),
        )
    })?;
    Ok(listing
        .models
        .into_iter()
        .filter(|listed| listed.visibility == LISTED)
        .map(Listed::into_model)
        .collect())
}
