# Research: Rust plugin loading options for velox

For [Rust plugin loading options](https://github.com/levlavryniuk/velox/issues/3).

## Summary
Realistic shortlist: (a) **subprocess plugins over a stdio protocol** (nushell model) as the primary third-party mechanism, with (b) **compile-time inclusion** for first-party plugins, and (c) **WASM components (wasmtime + WIT)** as the sandboxed alternative to decide on. Native dylibs score worst on stability/safety. Extism looks weaker than raw wasmtime+WIT for this use. Scores below are researcher judgment built on the cited facts.

## Findings
1. **Claim:** Rust has no stable ABI, so plain `libloading` dylibs break if the host and plugin differ in compiler version or dependency version. Bevy's `bevy_dynamic_plugin` was deprecated as unsound and removed. **Sources:** [Bevy #11969](https://github.com/bevyengine/bevy/issues/11969), [bevy_dynamic_plugin docs](https://docs.rs/bevy_dynamic_plugin/latest/bevy_dynamic_plugin/), [abi_stable docs](https://docs.rs/crate/abi_stable/latest) ("isn't possible with the default (Rust) ABI... unstable"). **Support:** direct. **Confidence:** high.
2. **Claim:** `abi_stable` gives FFI-safe types and prefix-type vtables, but has no FFI-safe `Future`. Async needs a separate crate (`async_ffi`). **Sources:** [NullDeref blog](https://nullderef.com/blog/plugin-abi-stable/), [abi_stable docs](https://docs.rs/abi_stable/latest/abi_stable/docs/index.html). **Support:** direct (third-party blog; the 2019 request is described there). **Confidence:** medium. I did not check whether the crate is still maintained.
3. **Claim:** `stabby` is a newer stable-ABI crate with compact sum types. Its README suggests nightly or a pre-1.78 compiler, and its docs.rs build failed at the version I saw. **Sources:** [crates.io](https://crates.io/crates/stabby/72.1.16), [docs.rs](https://docs.rs/crate/stabby/latest), [repo](https://github.com/ZettaScaleLabs/stabby). **Support:** direct. **Confidence:** medium. This is a maturity risk signal. It was not verified against current source.
4. **Claim:** Zed runs extensions as Rust compiled to `wasm32-wasip2`, executed in wasmtime. The host/guest contract is a versioned WIT file (`since_v0.6.0/extension.wit`), and the guest SDK crate is `zed_extension_api`. The host enables epoch interruption so extensions yield to the executor. **Sources:** [Zed docs](https://zed.dev/docs/extensions/developing-extensions), [extension_api README](https://github.com/zed-industries/zed/blob/main/crates/extension_api/README.md), [wasm_host.rs](https://github.com/zed-industries/zed/blob/c958a12b/crates/extension_host/src/wasm_host.rs), [WIT](https://github.com/zed-industries/zed/blob/45c0ced8/crates/extension_api/wit/since_v0.6.0/extension.wit), [Zed blog](https://zed.dev/blog/zed-decoded-extensions). **Support:** direct. **Confidence:** high. Zed's extension docs list languages, themes, debuggers, snippets and MCP servers, not arbitrary UI rendering. **Inference:** WASM has been proven for tools and commands, not for TUI rendering.
5. **Claim:** WASI 0.3 (released 2026-06-11) adds native `async func`, `stream<T>` and `future<T>` to the component model. Wasmtime 43+ supports it, with `-W component-model-async=y` required on the CLI. **Sources:** [wasi.dev](https://wasi.dev/releases/wasi-p3), [Component Model docs](https://component-model.bytecodealliance.org/running-components/wasmtime.html). **Support:** direct. **Confidence:** high. **Inference:** this addresses the earlier weak spot for streaming LLM tokens and HTTP across the WASM boundary, but the toolchain is new. Rust guest support, and how much of it is still opt-in, was not verified.
6. **Claim:** Extism provides Rust PDK and host SDKs. Plugins are `wasm32-unknown-unknown` cdylibs. The host SDK (`extism`) exposes a memory-oriented, byte-buffer interface, and instruction limits are available. **Sources:** [rust-pdk](https://github.com/extism/rust-pdk), [PDK concepts](https://extism.org/docs/concepts/pdk), [extism docs](https://docs.rs/extism/latest/extism/sdk/index.html). **Support:** direct, plus interpretation. **Confidence:** medium. **Inference:** Extism is simpler than hand-rolling wasmtime, but it gives you less typed interface (bytes/JSON rather than WIT). It is not component-model-native, so the async and streaming story is weaker than WIT p3. I did not verify its async host support.
7. **Claim:** Nushell plugins are standalone executables named `nu_plugin_*`. They speak a serialized protocol over stdin/stdout (`--stdio`, mandatory), with an optional local-socket mode. The protocol is bidirectional with streams and acknowledgement-based backpressure. Plugin authors use `nu_plugin` with `serve_plugin()`. **Sources:** [protocol reference](https://www.nushell.sh/contributor-book/plugin_protocol_reference.html), [contributor book](https://www.nushell.sh/contributor-book/plugins.html), [nu_plugin docs](https://docs.rs/nu-plugin/latest/nu_plugin/), [PR #11911](https://github.com/nushell/nushell/pull/11911). **Support:** direct. **Confidence:** high. The first two sources describe the protocol as VSCode-like.
8. **Claim:** Helix chose an embedded Scheme (Steel) plugin system, which is not yet merged to master. Steel can also load dylibs. **Sources:** [Helix #10389](https://github.com/helix-editor/helix/issues/10389), [Discussion #9063](https://github.com/helix-editor/helix/discussions/9063), [STEEL.md](https://raw.githubusercontent.com/mattwparas/helix/refs/heads/steel-event-system/STEEL.md). **Support:** direct. **Confidence:** medium. This is an embedded-scripting precedent, not Rust-SDK plugins. It is relevant only as a contrast.
9. **Claim:** WezTerm plugins are Lua packages fetched from a Git URL (https or file) into a runtime dir. **Source:** [wezterm.org](https://wezterm.org/config/plugins.html). **Support:** direct. **Confidence:** high. This is also an embedded-script precedent, not Rust-SDK plugins.

## Scoring (1 = poor, 5 = good; researcher judgment based on findings above)

| Criterion | raw libloading | abi_stable / stabby | WASM (wasmtime+WIT) | Extism | Subprocess stdio RPC | Compile-time |
|---|---|---|---|---|---|---|
| Tools / commands | 4 | 4 | 5 | 4 | 5 | 5 |
| Low-latency hooks that modify messages | 5 | 5 | 3 (copy across boundary, still fast) | 3 | 2 (IPC round trip per hook; batch/async mitigates) | 5 |
| TUI rendering | 4 (shared types) | 4 | 2 (must serialize a widget/cell tree; no precedent found) | 2 | 2-3 (render-tree/cell protocol; nushell has no UI precedent) | 5 |
| LLM providers (streaming HTTP, OAuth) | 4 | 3 (needs async_ffi) | 3 (host-provided HTTP, or p3 streams) | 2 | 5 (own tokio/reqwest, own process) | 5 |
| Async interop with tokio | 1 (runtime duplication across the boundary) | 2 | 3 (p3 helps) | 2 | 5 | 5 |
| Linux + macOS | 4 | 4 | 5 | 5 | 5 | 5 |
| Distribution via wizard | 2 (per-OS/arch/compiler builds) | 2 | 5 (one portable .wasm) | 5 | 3 (per-OS/arch binaries; or `cargo install`) | 1 (rebuild binary) |
| Crash isolation / sandbox | 1 | 1 | 5 | 5 | 3 (crash-isolated; no sandbox unless OS-added) | 1 |
| SDK ergonomics | 2 | 3 | 3-4 (WIT bindgen; wasm target needed) | 3 | 4 (normal Rust binary, serde types) | 5 |
| ABI/version stability for public release | 1 | 3 | 5 (versioned WIT) | 3 | 5 (versioned wire protocol) | 4 (source-level semver only) |

## Contradictions
None found. Zed uses WASM for its extensions while Bevy abandoned native dylibs. Neither contradicts the scores above.

## Missing evidence
- No precedent found for rich TUI rendering from WASM or subprocess plugins. This is the most velox-specific unknown.
- Latency of hooks over stdio versus WASM calls was not benchmarked.
- The maintenance status of `abi_stable` and `stabby` was not checked, and Extism's async support was not verified.
- Rust `wasm32-wasip2` guest support for WASI 0.3 async, and how much of it is still opt-in, was not verified.
- Wezterm and Helix are Lua/Scheme precedents and do not inform Rust-SDK loading.

## Implications for velox (shortlist, not a decision)
1. **Subprocess + versioned stdio protocol, with an SDK crate hiding it.** It has the best fit for providers (own tokio, own HTTP, OAuth), async interop, crash isolation and protocol stability, and nushell proves the pattern. Its weaknesses are hook latency and TUI rendering. These can be handled by a declarative render-tree protocol and by making hooks batched or async.
2. **Compile-time inclusion for first-party plugins.** The SDK traits can serve both modes: in-process for first-party plugins, over RPC for third-party ones. This gives zero latency and native rendering for the basic tools. The cost is that it is not a way to install third-party plugins.
3. **WASM components (wasmtime + WIT)** as the sandboxed option. It is the strongest on distribution and safety, and Zed is the precedent. It is riskier for TUI and provider streaming. WASI 0.3 narrows the async gap but is new. Worth weighing against option 1 before deciding.
- **Drop:** raw `libloading`, which Bevy shows is unsound. Treat `abi_stable` and `stabby` as last resorts because of async/maturity issues. Extism is dominated by WIT.
- Natural architecture: the SDK defines the plugin trait once, with in-process (compile-time) and out-of-process (RPC) transports. WASM could be added as a third transport later. **This is researcher inference**.

## Sources
- Kept: Zed docs/blog/source (above), Nushell contributor book and docs.rs, Bevy issue and docs, abi_stable and stabby docs, WASI/Component Model docs, Extism docs, Helix/WezTerm docs.
- Deprioritized: DeepWiki Zed page and helix-editor-plugins.com (secondary or unofficial).

## Next steps
Prototype a render-tree protocol over stdio and measure hook round-trip latency. Check the p3 Rust guest state.
