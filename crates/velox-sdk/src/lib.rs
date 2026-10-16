//! The velox plugin SDK.
//!
//! Plugins are written against the typed [`Provider`] trait and registered on a
//! [`PluginBuilder`], which erases them into the object-safe wire [`Plugin`] trait. That trait
//! is the plugin seam: the Core only ever talks to a `dyn Plugin`.
//!
//! The data types that cross the seam are `velox-protocol`'s and the call plumbing is
//! `velox-plugin`'s; both are re-exported here so a plugin depends on this crate alone.
#![deny(missing_docs)]

mod builder;
mod provider;

pub use builder::PluginBuilder;
pub use provider::Provider;
pub use velox_plugin::{BoxFuture, Cancel, EventSink, EventStream, Plugin, ProviderCx};
pub use velox_protocol::{
    AssistantBlock, AssistantMessage, InitializeParams, Manifest, Message, Modality, Model, Origin,
    PROTOCOL_VERSION, PluginError, ProviderError, ProviderErrorKind, ProviderEvent, Request,
    StopReason, ThinkingLevel, Usage,
};
