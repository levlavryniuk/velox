//! The wire [`Plugin`] trait and the call plumbing around it.
//!
//! This is the seam between the Core and every plugin: the Core only ever talks to a
//! `dyn Plugin`. The data crossing the seam lives in `velox-protocol` and is serializable; what
//! lives here is Rust-only by construction. [`ProviderCx`] and [`ToolCx`] (cancellation, tool
//! progress) and [`EventSink`] (streamed events) are call plumbing, not data: a subprocess
//! adapter turns them into messages. No tokio type appears in any signature.
#![deny(missing_docs)]

mod cx;
mod events;
mod plugin;

pub use cx::{Cancel, ProviderCx, ToolCx};
pub use events::{EventSink, EventStream};
pub use plugin::{BoxFuture, Plugin};
