//! How many requests are in flight, in all and to each host, so the agent cannot flood a site or
//! the user's connection.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use reqwest::Url;
use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore};

use crate::limits::{MAX_IN_FLIGHT, MAX_PER_HOST};

/// The places for requests, shared by every call of the plugin.
pub(crate) struct Slots {
    overall: Arc<Semaphore>,
    hosts: Mutex<HashMap<String, Arc<Semaphore>>>,
}

/// One request's place among those in flight. Dropping it frees the place.
pub(crate) struct Slot {
    _host: OwnedSemaphorePermit,
    _overall: OwnedSemaphorePermit,
}

impl Slots {
    pub(crate) fn new() -> Self {
        Self {
            overall: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            hosts: Mutex::default(),
        }
    }

    /// Waits for a place for a request to `url`. Dropping the wait gives up the place in the
    /// queue, so the caller can cancel it or put a deadline on it.
    pub(crate) async fn take(&self, url: &Url) -> Result<Slot, AcquireError> {
        // The host's place comes first: a call that waits for its host's turn must not take
        // one of the overall places away from calls to other hosts while it does.
        let host = self.host_limit(url).acquire_owned().await?;
        let overall = Arc::clone(&self.overall).acquire_owned().await?;
        Ok(Slot {
            _host: host,
            _overall: overall,
        })
    }

    fn host_limit(&self, url: &Url) -> Arc<Semaphore> {
        let mut hosts = self.hosts.lock().unwrap_or_else(PoisonError::into_inner);
        // A host nothing is using or waiting for is forgotten, so the table stays as small as
        // what is in flight.
        hosts.retain(|_, limit| Arc::strong_count(limit) > 1);
        let host = url.host_str().unwrap_or_default().to_owned();
        let limit = hosts
            .entry(host)
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_PER_HOST)));
        Arc::clone(limit)
    }
}
