//! The velox plugin SDK.
//!
//! Plugins are written against the typed traits here ([`Provider`]) and registered on a
//! [`PluginBuilder`], which erases them into the object-safe wire [`Plugin`] trait. That trait
//! is the plugin seam: the Core only ever talks to a `dyn Plugin`.
//!
//! Every data type that crosses the seam is owned and serializable, so a subprocess adapter can
//! carry it over JSON-RPC without the plugin noticing. The call plumbing ([`ProviderCx`] for
//! cancellation, [`EventSink`] for streamed events) is not data; an adapter turns it into
//! messages. No tokio type appears in any signature.
#![deny(missing_docs)]

mod builder;
mod message;
mod model;
mod plugin;
mod provider;

pub use builder::PluginBuilder;
pub use message::{AssistantBlock, AssistantMessage, Message, Origin, StopReason, Usage};
pub use model::{Modality, Model, ThinkingLevel};
pub use plugin::{BoxFuture, InitializeParams, Manifest, PROTOCOL_VERSION, Plugin, PluginError};
pub use provider::{
    Cancel, EventSink, EventStream, Provider, ProviderCx, ProviderError, ProviderErrorKind,
    ProviderEvent, Request,
};
