//! What the plugin may be pointed at from outside: how names resolve, and where the vendors are.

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

/// Keeps only the IPv4 answers of another resolver: the A records.
pub(crate) struct Ipv4Only(pub(crate) Arc<dyn Resolver>);

impl Resolver for Ipv4Only {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            let mut addresses = self.0.resolve(host).await?;
            addresses.retain(IpAddr::is_ipv4);
            Ok(addresses)
        })
    }
}

/// Where each vendor behind search and the hosted readers is reached: scheme, host and port,
/// such as `https://api.keenable.ai`. Each adapter adds the vendor's own path.
#[derive(Debug, Clone)]
pub struct Vendors {
    /// Keenable, the first search backend and the first hosted reader.
    pub keenable: String,
    /// Exa's MCP server, the second search backend and the third hosted reader.
    pub exa: String,
    /// Parallel's MCP server, the third search backend and the second hosted reader.
    pub parallel: String,
}

impl Default for Vendors {
    /// The vendors on the internet.
    fn default() -> Self {
        Self {
            keenable: "https://api.keenable.ai".to_owned(),
            exa: "https://mcp.exa.ai".to_owned(),
            parallel: "https://mcp.parallel.ai".to_owned(),
        }
    }
}

/// The parts of the outside world a test can replace. Nothing here is reachable from config.
#[derive(Clone)]
pub struct Network {
    pub(crate) resolver: Arc<dyn Resolver>,
    pub(crate) vendors: Vendors,
    pub(crate) public_stand_ins: Vec<IpAddr>,
}

impl Network {
    /// A network that resolves names with `resolver`, and reaches the real vendors.
    #[must_use]
    pub fn with_resolver(resolver: impl Resolver) -> Self {
        Self {
            resolver: Arc::new(resolver),
            vendors: Vendors::default(),
            public_stand_ins: Vec::new(),
        }
    }

    /// This network, reaching the vendors at `vendors` instead.
    #[must_use]
    pub fn with_vendors(self, vendors: Vendors) -> Self {
        Self { vendors, ..self }
    }

    /// This network, where servers at `addresses` stand in for sites on the public internet, as
    /// test servers on loopback do. They are reached without `allow_private`, and their pages
    /// may be handed to a hosted reader like any public page.
    #[must_use]
    pub fn with_public_stand_ins(self, addresses: impl IntoIterator<Item = IpAddr>) -> Self {
        Self {
            public_stand_ins: addresses.into_iter().collect(),
            ..self
        }
    }
}

impl Default for Network {
    /// The real network: names resolve through the operating system.
    fn default() -> Self {
        Self::with_resolver(SystemResolver)
    }
}
