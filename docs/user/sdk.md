# Rust plugin SDK

A plugin implements `Tool`, `Command`, `Provider`, a hook, or an observer, registers them on `PluginBuilder`, and serves the result with `velox_sdk::run`. All contributions use owned, serializable data. The same plugin can run in-process or over the stdio protocol; third-party plugins always run as subprocesses. There is no sandbox: install only code you trust.

The SDK crates are released with velox, at the same version. A minor release may require rebuilding your plugin; a patch release never does. See [Stability](https://github.com/levlavryniuk/velox#stability).

## Start with a complete example

```sh
vx plugin new my-tool
# Edit ~/.config/velox/plugins/my-tool/src/main.rs, then ask the user to /reload.
vx docs examples/rust-tool
vx docs examples/rust-hook
vx docs examples/rust-provider
```

Each example prints every file needed for its source. The examples live in this repository's workspace and use a relative SDK dependency so the workspace tests check the current SDK. To use one outside the checkout, change `velox-sdk` to the matching published version and remove the `[lints] workspace = true` section. `plugin new` already writes a standalone manifest for you.

Plugin ids must equal their `[[plugin]] id`; names of tools, providers and commands should be unique. The first declaration in config order wins conflicts. Reserved commands (`amend`, `keymap`, `login`, `logout`, `model`, `new`, `quit`, `reload`, `resume`, `theme`, `thinking`) cannot be replaced.

## Tools

Implement `Tool`, with `NAME`, `DESCRIPTION`, an `Args` type deriving `serde::Deserialize` and `schemars::JsonSchema`, and `async fn call(&self, args, cx: &ToolCx)`. The SDK derives the tool's JSON Schema. The Core validates arguments before calling it; the SDK deserializes them into `Args`.

Return `Ok(ToolOutput::text(...))` on success, or `Err(ToolError)` for a failure the model should see. Details in `ToolOutput` are renderer/plugin data, not model context; a `ToolError` carries them too (`with_details`), so a failed call can render as richly as a successful one. A tool that calls a model of its own reports what that cost with `with_usage` on either, which the footer adds to the session's spend; the model never sees it. `ToolCx` supports cancellation, partial progress and Core calls, and gives the id of the call (`call_id`) for a tool that names what it keeps after it. Observe cancellation during long-running work. Tools run in parallel groups by default; `Tool::MODE = ExecutionMode::Sequential` makes a tool a barrier that runs alone. A tool that asks the user lists the dialog kinds it opens in `Tool::ASKS` (e.g. `&[DialogKind::Confirm]`), and is then offered only on turns where the Front-end draws all of them: never in print mode.

Optional `display_call` and `display_result` return semantic-role styled lines for tool cards. Keep rendering pure: it is called again when resuming a session. No terminal escape sequences or widget rendering belong in a plugin.

## Hooks and plugin events

Register one handler per chain hook using `.input(...)`, `.context(...)`, `.tool_call(...)`, `.tool_result(...)` or `.amend(...)`. Hook traits are `InputHook`, `ContextHook`, `ToolCallHook`, `ToolResultHook`, `AmendHook`. `.system_prompt(...)` accepts `SystemPrompt`; `.prompt_section(id, text)` adds fixed text conveniently.

Hooks chain in config order. Input may rewrite or consume text. Context changes only the next request, not stored history. A tool-call hook may rewrite arguments or block a call; rewritten arguments are validated again. A tool-result hook changes the result given to the model. An amend hook is told what an amend discarded, after the session was cut and before the run starts again; it cannot veto it, and reports to the user with `notify_user`. Hook failure normally warns and skips that handler, but a failed tool-call hook blocks the call. Hooks have configurable timeouts, paused while waiting for a user dialog.

Use `.observe(...)` with `Observer` for notifications such as `session_start`, `message_end` or `tool_end`. Declare the event kinds in `Observer::EVENTS`. Events cannot rewrite work and the Core does not wait for their handlers. Restore plugin state on `session_start` by reading your own session entries.

## Commands and Core calls

Implement `Command` and register it with `.command(...)`. Its `run` receives the trimmed argument text as `&str` and `CommandCx`; optional completion supplies argument choices. Commands can run while the agent works.

A handler's context exposes a `CoreHandle`: read messages, your plugin's entries, the active model, the available models (`models`) and host info; save your plugin's own `[plugin.config]` to the config file (`set_config`); queue a message with `send_message`, optionally with the model to continue with (`send_message_with`); abort; append a plugin entry; ask a dialog (`select`, `confirm`, `input`, `secret`, `questionnaire`, or any `Dialog` with `dialog`); tell the user (`notify_user`) or the model (`notify_agent`); or set a status/widget. See `vx docs protocol` under `core` for exact effects and ordering. Plugin entries are private to their plugin and are truncated on amend. Use the plugin's data directory from host info for state that outlives a session. There are no cross-plugin calls.

Dialogs return answered, cancelled, not-shown or timed-out outcomes (`Reply::Answered`, `Cancelled`, `NotShown`, `TimedOut`). Not shown means the user never saw the dialog: no Front-end draws its kind, or none is there, as in print mode. Treat everything but an answer as refusal, especially in guard hooks, but tell the model a dialog was not shown rather than that the user said no. Do not hold locks while waiting for the user.

## Providers

Implement `Provider`: `id`, `models` and `stream`. Register with `.provider(...)` or use `.providers(...)` to build a set from typed config. Models declare limits, modalities, thinking levels and optional cost rates.

`stream` receives a `Request`, `ProviderCx` and `EventSink`. Emit ordered text/thinking deltas, complete tool calls (never argument fragments), optional usage, then `Done { stop_reason }`. Return a structured `ProviderError` on failure. The Core assembles messages and owns retries; do not retry in the provider. Before first content, rate-limit/overload/network errors may be retried. A failure after content ends the run and persists the partial message.

`ProviderCx` supplies the credential and cancellation. Declare `auth` methods and implement `login` and optional `refresh` if needed. The Core owns credential storage; login uses its dialogs/notices. Do not read the credential file yourself. `velox_sdk::cost::calculate` prices normalized usage; replay helpers handle model/provider changes and incomplete answers, and `replay::agent_notice_text` is the shared user-role text for a `Message::AgentNotice`. Preserve opaque thinking `provider_data` for providers that require signatures on replay.

For a service that answers over HTTP in server-sent events, the `http` feature of `velox-sdk` adds `velox_sdk::http`: `stream` sends a `reqwest` request and hands each event to your `Decoder`, `send` does the same for a plain request such as a model listing, and both turn a failed status, a stalled or broken connection and an answer cut short into a `ProviderError`. `or_cancelled` stops the work when the call is cancelled. The feature brings `reqwest` without a TLS backend, so depend on `reqwest` yourself and choose one.

The provider example is deliberately offline: it emits a fixed greeting and needs no credential. Replace its stream with a service integration, cancellation and error classification when building a real provider.

## Typed config and transport

`PluginBuilder::<Config>::with_config(id)` accepts config deriving `Deserialize` and `JsonSchema`; reject unknown fields with `#[serde(deny_unknown_fields)]`. The SDK publishes its schema for setup/install prompts. `.providers(...)`, `.tools(...)` and `.commands(...)` take a factory that receives the parsed config and runs at every handshake, so a reload with other config rebuilds what it made; `.tool(...)` and `.command(...)` stay fixed. A name used twice within a kind, fixed or made by a factory, fails the handshake. Contributions remain fixed until the next initialize. Hooks are fixed too; one that goes by the config reads state that `.on_config(...)` sets, which also runs at every handshake, before the factories, and fails the handshake with its error.

`velox_sdk::run` owns the subprocess runtime, dispatch, cancellation and bidirectional Core-call plumbing. Never log to stdout; it contains JSON-RPC only. For another language, use `vx docs protocol`, `vx docs schema` and `vx docs examples/python` instead of reimplementing the Rust SDK.
