//! The typed builder that erases author-written contributions into a [`Plugin`].

use std::collections::HashSet;
use std::sync::{Arc, PoisonError, RwLock};

use serde::de::DeserializeOwned;

use velox_plugin::{BoxFuture, EventSink, Plugin, ProviderCx};
use velox_protocol::{
    InitializeParams, Manifest, Model, PROTOCOL_VERSION, PluginError, ProviderError,
    ProviderErrorKind, Request,
};

use crate::provider::Provider;

type Providers = Vec<Arc<dyn DynProvider>>;
type ProviderFactory<C> = Box<dyn Fn(&C) -> Result<Providers, PluginError> + Send + Sync>;
type ConfigParser<C> = Box<dyn Fn(serde_json::Value) -> Result<C, PluginError> + Send + Sync>;

/// Registers a plugin's contributions and builds the wire [`Plugin`].
///
/// `C` is the plugin's typed config section; it is parsed at `initialize` and handed to the
/// factories registered with [`providers`](Self::providers).
#[must_use]
pub struct PluginBuilder<C = ()> {
    id: String,
    parse_config: ConfigParser<C>,
    provider_sources: Vec<ProviderSource<C>>,
}

/// Where some of a plugin's providers come from.
enum ProviderSource<C> {
    /// One provider, built before the handshake.
    Fixed(Arc<dyn DynProvider>),
    /// Providers created from the plugin's config at every handshake.
    FromConfig(ProviderFactory<C>),
}

impl<C> ProviderSource<C> {
    fn create(&self, config: &C) -> Result<Providers, PluginError> {
        match self {
            Self::Fixed(provider) => Ok(vec![Arc::clone(provider)]),
            Self::FromConfig(factory) => factory(config),
        }
    }
}

impl PluginBuilder<()> {
    /// A builder for a plugin that takes no config; a non-empty section is rejected.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            parse_config: Box::new(|value| {
                let empty = match &value {
                    serde_json::Value::Null => true,
                    serde_json::Value::Object(map) => map.is_empty(),
                    serde_json::Value::Bool(_)
                    | serde_json::Value::Number(_)
                    | serde_json::Value::String(_)
                    | serde_json::Value::Array(_) => false,
                };
                if empty {
                    Ok(())
                } else {
                    Err(PluginError::new("this plugin takes no config"))
                }
            }),
            provider_sources: Vec::new(),
        }
    }
}

impl<C: DeserializeOwned + 'static> PluginBuilder<C> {
    /// A builder for a plugin whose `[plugin.config]` section deserializes into `C`.
    ///
    /// Put `#[serde(deny_unknown_fields)]` on `C` so typos are errors.
    pub fn with_config(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            parse_config: Box::new(|value| {
                serde_json::from_value(value)
                    .map_err(|error| PluginError::new(format!("invalid config: {error}")))
            }),
            provider_sources: Vec::new(),
        }
    }
}

impl<C: 'static> PluginBuilder<C> {
    /// Contributes one provider.
    pub fn provider(mut self, provider: impl Provider) -> Self {
        self.provider_sources
            .push(ProviderSource::Fixed(Arc::new(provider)));
        self
    }

    /// Contributes the providers `build` creates from the plugin's config.
    pub fn providers<P: Provider>(
        mut self,
        build: impl Fn(&C) -> Result<Vec<P>, PluginError> + Send + Sync + 'static,
    ) -> Self {
        self.provider_sources
            .push(ProviderSource::FromConfig(Box::new(move |config| {
                Ok(build(config)?
                    .into_iter()
                    .map(|provider| Arc::new(provider) as Arc<dyn DynProvider>)
                    .collect())
            })));
        self
    }

    /// Erases the contributions into the wire [`Plugin`].
    #[must_use]
    pub fn build(self) -> Arc<dyn Plugin> {
        Arc::new(Built {
            id: self.id,
            parse_config: self.parse_config,
            provider_sources: self.provider_sources,
            providers: RwLock::new(Vec::new()),
        })
    }
}

struct Built<C> {
    id: String,
    parse_config: ConfigParser<C>,
    provider_sources: Vec<ProviderSource<C>>,
    providers: RwLock<Providers>,
}

impl<C> Built<C> {
    fn provider(&self, id: &str) -> Result<Arc<dyn DynProvider>, ProviderError> {
        self.providers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|provider| provider.id() == id)
            .cloned()
            .ok_or_else(|| {
                ProviderError::new(
                    ProviderErrorKind::Other,
                    format!("plugin `{}` has no provider `{id}`", self.id),
                )
            })
    }

    fn initialize_now(&self, params: InitializeParams) -> Result<Manifest, PluginError> {
        let config = (self.parse_config)(params.config)?;
        let mut providers = Vec::new();
        for source in &self.provider_sources {
            providers.extend(source.create(&config)?);
        }
        let mut seen = HashSet::new();
        for provider in &providers {
            if !seen.insert(provider.id().to_owned()) {
                return Err(PluginError::new(format!(
                    "duplicate provider id `{}`",
                    provider.id()
                )));
            }
        }
        let ids = providers
            .iter()
            .map(|provider| provider.id().to_owned())
            .collect();
        *self
            .providers
            .write()
            .unwrap_or_else(PoisonError::into_inner) = providers;
        Ok(Manifest {
            id: self.id.clone(),
            protocol: PROTOCOL_VERSION.to_owned(),
            providers: ids,
        })
    }
}

impl<C: 'static> Plugin for Built<C> {
    fn initialize(&self, params: InitializeParams) -> BoxFuture<'_, Result<Manifest, PluginError>> {
        Box::pin(async move { self.initialize_now(params) })
    }

    fn models<'a>(
        &'a self,
        provider: &'a str,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>> {
        Box::pin(async move { self.provider(provider)?.models(cx).await })
    }

    fn stream<'a>(
        &'a self,
        provider: &'a str,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move { self.provider(provider)?.stream(request, cx, sink).await })
    }
}

/// Object-safe twin of [`Provider`].
trait DynProvider: Send + Sync {
    fn id(&self) -> &str;
    fn models<'a>(&'a self, cx: &'a ProviderCx)
    -> BoxFuture<'a, Result<Vec<Model>, ProviderError>>;
    fn stream<'a>(
        &'a self,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>>;
}

impl<P: Provider> DynProvider for P {
    fn id(&self) -> &str {
        Provider::id(self)
    }

    fn models<'a>(
        &'a self,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>> {
        Box::pin(Provider::models(self, cx))
    }

    fn stream<'a>(
        &'a self,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(Provider::stream(self, request, cx, sink))
    }
}
