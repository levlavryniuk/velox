//! Test doubles for velox, never published: the driven fake provider and the Front-end
//! harness, the Core seam's third adapter.
#![deny(missing_docs)]

mod harness;
mod provider;

pub use harness::{Harness, collect};
pub use provider::{FakeProvider, FakeProviderHandle, PendingRequest, fake_plugin, fake_provider};
