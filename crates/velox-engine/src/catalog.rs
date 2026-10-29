//! The models a provider offers, as far as they are known.
//!
//! A provider's models are listed over the network, which the Core does not wait for: a launch
//! starts from what the [cache](crate::model_cache) has and refreshes it in the background. What
//! is known is a [`Catalog`], which whoever needs a model that is not in it can wait on.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use velox_protocol::{Model, NotifyLevel, ProviderError};

use crate::credentials::Credentials;
use crate::load::{ProviderHandle, list_models};
use crate::model_cache::ModelCache;
use crate::ui::UiEvent;

/// What is known about the models of one provider.
#[derive(Debug, Clone)]
struct Catalog {
    /// The models known so far: the cache's until the provider has answered, its answer after.
    models: Vec<Model>,
    refresh: Refresh,
}

/// How far the provider's own listing has come.
#[derive(Debug, Clone)]
enum Refresh {
    /// Not answered yet: a model missing from the list may still turn up.
    Pending,
    /// Answered: the list is the provider's.
    Listed,
    /// Could not answer: the list is what was known before.
    Failed(ProviderError),
}

/// Why a model is not, and will not be, offered.
#[derive(Debug)]
pub(crate) enum Unoffered {
    /// The provider could not list its models.
    ListFailed(ProviderError),
    /// The provider listed its models, and this is not one.
    Missing,
}

impl Catalog {
    /// The model `id`: `Ok(None)` while it may still turn up.
    fn lookup(&self, id: &str) -> Result<Option<Model>, Unoffered> {
        if let Some(model) = self.models.iter().find(|model| model.id == id) {
            return Ok(Some(model.clone()));
        }
        match &self.refresh {
            Refresh::Pending => Ok(None),
            Refresh::Listed => Err(Unoffered::Missing),
            Refresh::Failed(error) => Err(Unoffered::ListFailed(error.clone())),
        }
    }
}

/// Where a provider's listings go, and the means to ask for them.
pub(crate) struct Lister {
    pub(crate) credentials: Arc<Credentials>,
    pub(crate) cache: ModelCache,
    /// Where a failed listing is reported.
    pub(crate) notices: UnboundedSender<UiEvent>,
}

/// The models of one provider, listed in the background from the moment it is created.
pub(crate) struct ProviderCatalog {
    listing: Arc<Listing>,
    /// The first listing, which ends with the catalog.
    background: JoinHandle<()>,
}

/// The state a [`ProviderCatalog`] shares with the task that lists for it.
struct Listing {
    provider: Arc<ProviderHandle>,
    credentials: Arc<Credentials>,
    cache: ModelCache,
    catalog: watch::Sender<Catalog>,
    /// How many listings were started, so that the answer of one a later one has overtaken is
    /// dropped instead of replacing the newer.
    started: AtomicU64,
}

impl ProviderCatalog {
    /// Starts with what the cache has for `provider`, and lists its models in the background.
    pub(crate) fn start(provider: Arc<ProviderHandle>, lister: &Lister) -> Self {
        let (catalog, _) = watch::channel(Catalog {
            models: lister.cache.read(provider.id()),
            refresh: Refresh::Pending,
        });
        let listing = Arc::new(Listing {
            provider,
            credentials: Arc::clone(&lister.credentials),
            cache: lister.cache.clone(),
            catalog,
            started: AtomicU64::new(0),
        });
        let background = tokio::spawn(refresh_and_report(
            Arc::clone(&listing),
            lister.notices.clone(),
        ));
        Self {
            listing,
            background,
        }
    }

    /// The models known now.
    pub(crate) fn models(&self) -> Vec<Model> {
        self.listing.catalog.borrow().models.clone()
    }

    /// The model `id` as far as it is known now: `Ok(None)` while it may still turn up.
    pub(crate) fn lookup(&self, id: &str) -> Result<Option<Model>, Unoffered> {
        self.listing.catalog.borrow().lookup(id)
    }

    /// The model `id`, once it is listed or the provider has said it is not.
    pub(crate) async fn find(&self, id: &str) -> Result<Model, Unoffered> {
        let mut catalog = self.listing.catalog.subscribe();
        let settled = catalog
            .wait_for(|catalog| !matches!(catalog.lookup(id), Ok(None)))
            .await;
        // The sender lives as long as `self`, so waiting cannot fail; if it did, nothing would
        // list the model any more.
        let lookup = settled.map_or(Ok(None), |catalog| catalog.lookup(id))?;
        lookup.ok_or(Unoffered::Missing)
    }

    /// Lists again, with the credential the provider has now, and waits for the answer. A failure
    /// is left to show in what the catalog offers.
    pub(crate) async fn relist(&self) {
        self.listing.refresh().await.ok();
    }
}

impl Drop for ProviderCatalog {
    fn drop(&mut self) {
        self.background.abort();
    }
}

impl Listing {
    /// Asks the provider for its models and settles the catalog with the answer, which is also
    /// kept in the cache. A failure leaves the models known and is returned.
    async fn refresh(&self) -> Result<(), ProviderError> {
        let ticket = self.started.fetch_add(1, Ordering::SeqCst) + 1;
        // What an earlier listing failed at says nothing about this one.
        self.catalog
            .send_modify(|catalog| catalog.refresh = Refresh::Pending);
        let listed = list_models(&self.provider, &self.credentials).await;
        if self.started.load(Ordering::SeqCst) != ticket {
            return Ok(());
        }
        match listed {
            Ok(models) => {
                self.cache.write(self.provider.id(), &models);
                self.catalog.send_replace(Catalog {
                    models,
                    refresh: Refresh::Listed,
                });
                Ok(())
            }
            Err(error) => {
                self.catalog
                    .send_modify(|catalog| catalog.refresh = Refresh::Failed(error.clone()));
                Err(error)
            }
        }
    }
}

/// Lists for `listing` and tells the user when the provider cannot.
async fn refresh_and_report(listing: Arc<Listing>, notices: UnboundedSender<UiEvent>) {
    if let Err(error) = listing.refresh().await {
        let text = format!(
            "provider `{}`: could not list models: {error}",
            listing.provider.id()
        );
        // The Front-end may be gone, and then there is no one to tell.
        notices
            .send(UiEvent::Notify {
                plugin: "velox".to_owned(),
                level: NotifyLevel::Warning,
                text,
            })
            .ok();
    }
}
