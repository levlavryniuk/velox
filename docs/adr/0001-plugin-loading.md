# Plugins load in-process when first-party, as subprocesses over JSON-RPC when third-party

Plugin extensibility is the point of velox, and Rust has no stable ABI, so we need a loading mechanism that doesn't depend on one. First-party plugins are compiled into the velox binary, and the setup wizard only enables them. Third-party plugins are standalone executables that the core runs as subprocesses and talks to over a documented, versioned protocol on stdio. Both kinds implement the same SDK traits, so the traits are a seam with two real adapters.

## Decision

- **First-party plugins: compiled in.** This keeps the single binary, adds no hook latency, and leaves the setup wizard nothing to download.
- **Third-party plugins: subprocess, JSON-RPC 2.0 over stdio, one JSON message per line.** There is one process per plugin. It starts with the session and stays alive for the whole session.
- **The SDK traits are strict.** They use only owned, serializable types. First-party plugins get no in-process back door: no shared state with the core and no direct widget rendering. Tests run first-party plugins over the subprocess transport too, which proves the protocol can do everything a first-party plugin needs.
- **Data is wire, plumbing is not.** The types that cross the seam (messages, requests, events, errors, the handshake) are serializable data and live in `velox-protocol`, which holds nothing else. The wire `Plugin` trait and its call plumbing (`ProviderCx` for cancellation, `EventSink` for streamed events) live in `velox-plugin`: they are Rust-only and not serializable. A subprocess adapter maps them to messages (a `cancel` notification, `stream/event` notifications), so "strict" applies to data, and the plumbing never carries anything a message could not. The Core depends on `velox-plugin` and `velox-protocol`, never on `velox-sdk`, which is the authoring convenience layer; `just layering` enforces this.
- **Handshake.** The core sends `initialize` with the protocol version. The plugin replies with what it contributes: tools, commands, and the hooks it subscribes to. The core never calls a hook the plugin didn't subscribe to, so unused hooks cost no IPC.
- **Versioning.** The protocol carries a semver. If the major versions differ, the core refuses to load the plugin and shows a clear error. Minor-version additions are optional capabilities negotiated at the handshake.
- **The protocol is bidirectional.** A plugin can send requests to the core during a call (UI dialogs, notifications, reading the session) and can stream partial results.
- **Failure is isolated.** If a plugin crashes or a hook times out, its in-flight calls become error results and the user is notified. The plugin is disabled for the rest of the session, and a manual reload brings it back. There is no auto-restart.
- **No sandbox in v1.** Installing a plugin means trusting it, as with pi, nushell and cargo.
- **Rust SDK only.** The protocol is documented because versioning requires it. v1 ships no SDK for other languages, but a local plugin may be any executable that speaks the protocol (`source = { command = [...] }`), so plugins can be written in Python, TypeScript or anything else. The protocol spec is therefore a v1 deliverable. *(Amended by [Make velox extensible by its own agent](https://github.com/levlavryniuk/velox/issues/24); originally "plugins written in other languages aren't supported in v1".)*
- **Linked plugins are built by the Core's host.** A `source = { path }` plugin is a crate velox builds with `cargo build` into one shared target directory under the data directory, at every start and `/reload`, and then runs as a subprocess like any other. A failed build is a load error, and a reload that fails changes nothing. *(Added by S20.)*
- **v1 scope.** Tools, commands and hooks must work over the subprocess transport. Whether UI contributions and providers also work over it in v1 depends on the plugin API and provider contract tickets.

## Considered options

- **WASM components (wasmtime + WIT, the Zed model).** These are the best for sandboxing and portable distribution. We rejected them for v1 because there's no precedent for providers or UI rendering, WASI 0.3 async is very new, and wasmtime would be a heavy dependency in the core. What they offer matters most for a public ecosystem, which comes later. They can be added later as another transport behind the same traits.
- **Native dylibs (`libloading`).** Unsound without a stable ABI. Bevy removed its dynamic plugins for this reason.
- **`abi_stable` / `stabby`.** No FFI-safe `Future`, and both show maturity risks.
- **Extism.** It passes untyped byte buffers instead of WIT's typed interfaces, and its async story is weaker, so plain wasmtime + WIT beats it for every use velox has.
- **Loading first-party plugins as subprocesses too.** This would give one code path, but it costs hook latency and the single-binary install. Running first-party plugins over the subprocess transport in tests gets the same proof without those costs.

## Consequences

- Hooks that modify messages cost an IPC round trip for third-party plugins. Subscribing only to the hooks a plugin uses keeps this cost down, and hooks have timeouts.
- Because the traits must be serializable, plugin UI is data that the core renders, not widgets. This matches the decision that plugins get a renderer-agnostic UI contract.
- Third-party plugins ship one binary per OS and architecture (or install with `cargo install`). How they are found and installed is decided by the setup wizard and plugin distribution ticket.

Research: [plugin loading options](https://github.com/levlavryniuk/velox/blob/research/plugin-loading/research/plugin-loading.md), [pi architecture](https://github.com/levlavryniuk/velox/blob/research/pi-architecture/research/pi-architecture.md).
