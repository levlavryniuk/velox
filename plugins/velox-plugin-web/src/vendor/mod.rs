//! The vendors behind search and the hosted readers. Each serves both: the search chain and the
//! reader chain ask the same clients, in their own order.

mod exa;
mod keenable;
mod parallel;

use std::sync::Arc;

use reqwest::Url;
use velox_sdk::PluginError;

use crate::gate::Gate;
use crate::network::{Ipv4Only, Network};
use crate::service::Caller;
use crate::slots::Slots;
pub(crate) use crate::vendor::exa::Exa;
pub(crate) use crate::vendor::keenable::Keenable;
pub(crate) use crate::vendor::parallel::Parallel;

/// A client of each vendor.
pub(crate) struct Clients {
    pub(crate) keenable: Keenable,
    pub(crate) exa: Exa,
    pub(crate) parallel: Parallel,
}

impl Clients {
    /// The vendors where `network` says they are, called through `gate` within `slots`.
    pub(crate) fn new(
        network: &Network,
        gate: &Gate,
        slots: &Arc<Slots>,
    ) -> Result<Self, PluginError> {
        let caller = |resolver| Caller::new(resolver, gate, Arc::clone(slots)).map(Arc::new);
        let any_family = caller(Arc::clone(&network.resolver))?;
        let ipv4_only = caller(Arc::new(Ipv4Only(Arc::clone(&network.resolver))))?;
        let vendors = &network.vendors;
        Ok(Self {
            keenable: Keenable::new(Arc::clone(&any_family), &vendors.keenable)?,
            exa: Exa::new(ipv4_only, &vendors.exa)?,
            parallel: Parallel::new(any_family, &vendors.parallel)?,
        })
    }
}

/// Where a vendor at `base` serves `path`.
fn endpoint(base: &str, path: &str) -> Result<Url, PluginError> {
    Url::parse(base)
        .and_then(|base| base.join(path))
        .map_err(|error| PluginError::new(format!("a vendor's URL is not valid: {error}")))
}
