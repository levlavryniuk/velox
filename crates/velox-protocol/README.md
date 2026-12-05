# velox-protocol

The wire protocol between [velox](https://github.com/levlavryniuk/velox) and its plugins: the
messages, requests, events, errors and handshake that cross the seam, as serializable types and
nothing else. A plugin is a process that speaks JSON-RPC 2.0 over stdio, one message per line.

The JSON Schema of these types is published in the repository as
[`docs/user/schema.json`](https://github.com/levlavryniuk/velox/blob/main/docs/user/schema.json),
and [`docs/user/protocol.md`](https://github.com/levlavryniuk/velox/blob/main/docs/user/protocol.md)
describes the methods, for plugin authors in other languages. Plugins in Rust use
[`velox-sdk`](https://crates.io/crates/velox-sdk).

Licensed under the MIT license.
