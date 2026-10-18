//! Plugins that misbehave on purpose, for the Core's failure paths.

use std::future::Future;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    EventSink, Model, Plugin, PluginBuilder, Provider, ProviderCx, ProviderError,
    ProviderErrorKind, Request,
};

use crate::provider::fake_provider;

/// A plugin that rejects any config section but one with a string field `needed`.
#[must_use]
pub fn plugin_requiring_config(plugin_id: &str) -> Arc<dyn Plugin> {
    #[derive(Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Strict {
        #[serde(rename = "needed")]
        _needed: String,
    }
    PluginBuilder::<Strict>::with_config(plugin_id)
        .provider(fake_provider().0)
        .build()
}

/// A plugin whose provider `fake` fails to list its models with "catalog unreachable".
#[must_use]
pub fn plugin_with_unreachable_catalog(plugin_id: &str) -> Arc<dyn Plugin> {
    struct Unreachable;
    impl Provider for Unreachable {
        fn id(&self) -> &'static str {
            "fake"
        }

        fn models(
            &self,
            _cx: &ProviderCx,
        ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send {
            std::future::ready(Err(ProviderError::new(
                ProviderErrorKind::Network,
                "catalog unreachable",
            )))
        }

        fn stream(
            &self,
            _request: Request,
            _cx: &ProviderCx,
            _sink: EventSink,
        ) -> impl Future<Output = Result<(), ProviderError>> + Send {
            std::future::ready(Ok(()))
        }
    }
    PluginBuilder::new(plugin_id).provider(Unreachable).build()
}
