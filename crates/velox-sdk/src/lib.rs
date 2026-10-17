//! The velox plugin SDK.
//!
//! Write a plugin by implementing [`Provider`] and registering it on a [`PluginBuilder`];
//! [`build`](PluginBuilder::build) returns the [`Plugin`] the Core loads. The types a provider
//! works with ([`Request`], [`ProviderEvent`], [`ProviderCx`], [`EventSink`] and so on) are
//! exported from this crate.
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
