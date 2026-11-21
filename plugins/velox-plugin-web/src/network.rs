//! What the plugin may be pointed at from outside: how names resolve.

use std::io;
use std::net::IpAddr;
use std::sync::Arc;

use velox_sdk::BoxFuture;

/// Turns a host name into the addresses to connect to.
pub trait Resolver: Send + Sync + 'static {
    /// The addresses `host` names, in the order to try them.
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>>;
}

/// Resolves through the operating system.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((host, 0)).await?;
            Ok(addresses.map(|address| address.ip()).collect())
        })
    }
}

/// The parts of the outside world a test can replace. Nothing here is reachable from config.
#[derive(Clone)]
pub struct Network {
    pub(crate) resolver: Arc<dyn Resolver>,
}

impl Network {
    /// A network that resolves names with `resolver`.
    #[must_use]
    pub fn with_resolver(resolver: impl Resolver) -> Self {
        Self {
            resolver: Arc::new(resolver),
        }
    }
}

impl Default for Network {
    /// The real network: names resolve through the operating system.
    fn default() -> Self {
        Self::with_resolver(SystemResolver)
    }
}
