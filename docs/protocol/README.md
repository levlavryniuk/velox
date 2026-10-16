# The velox plugin protocol

What a plugin in any language needs to talk to the velox Core. The data shapes are in [`schema.json`](schema.json) (JSON Schema, draft 2020-12, generated from the Rust types in `crates/velox-protocol`). This page is the rest: transport, methods, and ordering.

Status: **draft, protocol version `1.0`**. The Rust in-process adapter exists today; the subprocess transport described here is built in a later slice (S6), which may adjust the parts marked *provisional*. The data shapes in `schema.json` are already the ones in-process plugins use.

## Transport

- JSON-RPC 2.0 over the plugin's stdio, one JSON message per line (newline-delimited, no embedded newlines; `\n` inside strings is escaped as usual).
- The Core writes requests to the plugin's stdin and reads responses from its stdout. One plugin is one process, started with the session and kept alive for all of it.
- stdout carries protocol messages only. *(Provisional)* anything on stderr is treated as a log line.
- Requests in both directions may be in flight at once; match responses to requests by `id`.

## Handshake

1. The Core starts the process and sends `initialize` as its first message. Nothing else is sent before the plugin has answered.
2. The plugin answers with a [`Manifest`](schema.json). Everything it contributes (today: provider ids) is fixed from then until the next `initialize`.
3. Only after that may the Core send `models` and `stream`.

### Version negotiation

`protocol` is `"major.minor"`. The Core sends its version in `initialize`; the plugin reports its own in the manifest. If the majors differ, the Core refuses the plugin and shows an error. Minor versions only add optional capabilities, so a plugin must ignore fields and event types it does not know.

## Methods

All three are requests from the Core to the plugin. Type names refer to `$defs` in `schema.json`.

### `initialize`

| | |
|---|---|
| params | `InitializeParams`: `{ "protocol": "1.0", "config": { ... } }` |
| result | `Manifest`: `{ "id": "my-plugin", "protocol": "1.0", "providers": ["my-provider"] }` |
| error | `PluginError`: the plugin's `[plugin.config]` section is invalid, or it cannot start |

`config` is the plugin's `[plugin.config]` TOML section as JSON, an empty object when absent. The plugin validates it and should reject unknown keys. `Manifest.id` must equal the id of the plugin's config entry, or the Core refuses it.

### `models`

| | |
|---|---|
| params | `{ "provider": "<provider id>" }` |
| result | an array of `Model` |
| error | `ProviderError` |

The models one of the plugin's providers offers. The Core addresses a model as `provider_id/model_id` and calls this when it starts and on reload.

### `stream`

| | |
|---|---|
| params | `{ "provider": "<provider id>", "request": Request }` |
| result | `null` once the stream ended with a `done` event |
| error | `ProviderError` |

Runs one request. While it runs, the plugin sends one notification per event:

```json
{"jsonrpc":"2.0","method":"stream/event","params":{"id":7,"event":{"type":"text_delta","text":"Hel"}}}
```

*(Provisional)* `id` is the `id` of the `stream` request the event belongs to. The rules:

- Events are sent in order, all before the response to the `stream` request.
- A successful stream's last event is `done`; the plugin then responds with `null`.
- The plugin does not retry. It classifies a failure in `ProviderError` (`kind`, `retryable`, `retry_after`) and responds with it; the Core decides.
- The Core assembles the assistant message from the events. The plugin never sends one.

### Cancelling

*(Provisional)* The Core sends the notification `cancel` with `{ "id": <id of the stream request> }`. The plugin stops as soon as it can and responds to that `stream` request with a `ProviderError` of kind `cancelled`. Events already sent are kept.

## Encoding notes

- Enums are tagged by a field, in `snake_case`: `Message` by `role`, `AssistantBlock` and `ProviderEvent` by `type`. A variant that wraps a struct has that struct's fields next to the tag: `{"type":"usage","input":12,"output":3}`.
- A `null` or missing optional field means "not present".
- A `Duration` is `{ "secs": u64, "nanos": u32 }`.
- A `ProviderError` travels in the JSON-RPC `error`. *(Provisional)* the object goes in `error.data`, with `error.message` repeating `ProviderError.message`; a `PluginError` is the same with `error.data = { "message": ... }`.

```json
{"jsonrpc":"2.0","id":7,"error":{"code":-32000,"message":"rate limited","data":{"kind":"rate_limit","retryable":true,"retry_after":{"secs":2,"nanos":0},"message":"rate limited"}}}
```

## Not specified yet

Tools, commands, hooks, UI contributions, credentials, plugin→Core requests and shutdown are not in protocol `1.0`. They are added by later slices as new methods and types, in `velox-protocol` first, so this page and `schema.json` stay the source of truth.

## Keeping this in sync

`schema.json` is generated: after changing a type in `crates/velox-protocol`, run `just protocol-schema` and review the diff. `cargo nextest run -p velox-protocol` fails when it is stale, and its `insta` snapshot fails until you accept the change (`cargo insta review`).
