//! The wire [`Plugin`] trait and the call plumbing around it.
//!
//! This is the seam between the Core and every plugin: the Core only ever talks to a
//! `dyn Plugin`. The data crossing the seam lives in `velox-protocol` and is serializable; what
//! lives here is Rust-only by construction. [`ProviderCx`], [`LoginCx`], [`ToolCx`], [`CommandCx`],
//! [`HookCx`] and [`EventCx`] (cancellation, tool progress, the Core's calls) and [`EventSink`]
//! (streamed events) are call plumbing, not data: a subprocess adapter turns them into messages. No tokio type appears in the signatures a plugin author
//! sees; the [`stdio`] module is the transport support the two adapters share.
#![deny(missing_docs)]

mod cx;
mod events;
mod handle;
mod plugin;
mod reply;
pub mod stdio;

pub use cx::{Cancel, CommandCx, EventCx, HookCx, LoginCx, ProviderCx, ToolCx};
pub use events::{EventSink, EventStream};
pub use handle::{CoreHandle, CoreLink};
pub use plugin::{BoxFuture, Plugin};
pub use reply::Reply;
