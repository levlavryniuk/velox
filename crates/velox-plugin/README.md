# velox-plugin

The wire `Plugin` trait of [velox](https://github.com/levlavryniuk/velox) and the call plumbing
around it: cancellation, streamed events, and the stdio transport support that velox and a plugin
process share.

You probably want [`velox-sdk`](https://crates.io/crates/velox-sdk), the typed API for writing a
plugin. This crate is what the SDK builds on and what velox's core loads.

The data that crosses the seam lives in [`velox-protocol`](https://crates.io/crates/velox-protocol).

Licensed under the MIT license.
