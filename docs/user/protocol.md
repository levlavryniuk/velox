# The vx plugin protocol

What a plugin in any language needs to talk to the velox Core. The data shapes are in [`schema.json`](schema.json), also printed offline by `vx docs schema` (JSON Schema, draft 2020-12, generated from the Rust types in `crates/velox-protocol`). This page is the rest: transport, methods, and ordering.

Status: **draft, protocol version `7.0`**. Both adapters exist: first-party plugins are called in-process, and any plugin can run as a subprocess speaking what is described here (`velox_sdk::run` is the Rust side of it). `schema.json` holds the data shapes, including the params of every method below.

## Transport

- JSON-RPC 2.0 over the plugin's stdio, one JSON message per line (newline-delimited, no embedded newlines; `\n` inside strings is escaped as usual).
- The Core writes requests to the plugin's stdin and reads responses from its stdout. One plugin is one process, started with the session and kept alive for all of it.
- `id` is a non-negative integer, unique among the sender's requests in flight. A line that is not a JSON-RPC 2.0 message is a protocol violation: the Core stops the plugin and disables it.
- stdout carries protocol messages only; print nothing else to it. stderr is for log lines: the Core keeps the last few and shows them if the plugin dies.
- Requests in both directions may be in flight at once; match responses to requests by `id`. The Core answers a request from the plugin that it has no method for with error code `-32601`. The one method a plugin may call is [`core`](#core).
- **Shutdown.** There is no goodbye message: the Core kills the process when the session ends. EOF on stdin means the Core is gone, so a plugin that sees it cancels what it is running and exits.
- **Failure.** If the plugin exits or violates the protocol, the Core disables it for the rest of the session: requests in flight and every later request fail with an error that names the plugin and says how it ended. There is no restart; a reload starts a new process.

## Handshake

1. The Core starts the process and sends `initialize` as its first message. Nothing else is sent before the plugin has answered.
2. The plugin answers with a [`Manifest`](schema.json). Everything it contributes (provider ids, tool declarations and hook subscriptions) is fixed from then until the next `initialize`.
3. Only after that may the Core send `models`, `login`, `refresh`, `stream`, `call_tool`, `display`, `run_command`, `complete`, the hooks, and the `event` notification.

### Version negotiation

`protocol` is `"major.minor"`. The Core sends its version in `initialize`; the plugin reports its own in the manifest. If the majors differ, either side refuses: the plugin answers `initialize` with an error, or the Core drops the plugin and shows an error that names both versions. Minor versions only add optional capabilities, so a plugin must ignore fields, notifications and event types it does not know.

## Methods

Every method below is a request from the Core to the plugin, except `event`, which is a notification, and `core`, which is a request from the plugin to the Core. Type names refer to `$defs` in `schema.json`; the `*Params` types there are the `params` of each method.

### `initialize`

| | |
|---|---|
| params | `InitializeParams`: `{ "protocol": "7.0", "config": { ... } }` |
| result | `Manifest`: `{ "id": "my-plugin", "protocol": "7.0", "providers": [{ "id": "my-provider", "auth": [] }], "tools": [], "commands": [], "hooks": ["system_prompt"], "events": [], "config_schema": null }` |
| error | `PluginError`: the plugin's `[plugin.config]` section is invalid, or it cannot start. For an invalid section it carries `config_schema` too, so the setup wizard can ask for what is missing |

Each entry of `providers` is a `ProviderDeclaration`: its `id` and `auth`, the ways to log in. `auth` is empty for a provider that needs no credential; a provider that declares any method makes the Core refuse to run it until it has a stored credential. A method is `{ "type": "api_key", "env_vars": ["MY_API_KEY"] }` (a static key; `env_vars` are the variables that may already hold it, which login offers) or `{ "type": "oauth" }` (the plugin runs the whole flow in `login`).

`config` is the plugin's `[plugin.config]` TOML section as JSON, an empty object when absent. The plugin validates it and should reject unknown keys. `Manifest.config_schema` is a JSON Schema of that section (`null` for a plugin that takes none); the setup wizard prompts from it. `Manifest.id` must equal the id of the plugin's config entry, or the Core refuses it.

### `models`

| | |
|---|---|
| params | `{ "provider": "<provider id>", "credential": Credential \| null }` |
| result | an array of `Model` |
| error | `ProviderError` |

The models one of the plugin's providers offers. The Core addresses a model as `provider_id/model_id` and calls this in the background when it starts and on reload, and again after a login or logout of that provider.

### `login`

| | |
|---|---|
| params | `{ "provider": "<provider id>", "method": AuthMethod }` |
| result | the `Credential` to store |
| error | `ProviderError`; kind `cancelled` means the user gave up |

Logs the user in by one of the methods the provider declared. The Core stores the result and then calls `models` again, since what a provider offers may depend on who is logged in. While it runs the plugin talks to the user through `core` requests: `ask` for prompts (a `secret` dialog for text that must not be echoed, `input` for a code the user pastes, `select`, `confirm`) and `notify_login` for what the user is to read (a page to sign in at, a code to enter, progress). The Core sends `cancel` when the user gives up while no prompt is open. A provider may bind its own localhost callback server during `login`.

### `refresh`

| | |
|---|---|
| params | `{ "provider": "<provider id>", "credential": Credential }` |
| result | the renewed `Credential` |
| error | `ProviderError` |

The Core calls it shortly before a credential's `expires_at`, and once after a `stream` failed with an `auth` error. It stores the result. A provider that cannot renew its credential answers with an error, which ends the run. Renewals are serialised across velox processes, so a rotating refresh token is spent once. Aborting a run does not cancel a renewal in progress, since that could lose a rotated refresh token: the Core stops waiting for it, lets it finish and stores the result. A renewal that has not answered after 30 seconds is abandoned and the stored credential stays as it was, so the next request asks again.

### `stream`

| | |
|---|---|
| params | `{ "provider": "<provider id>", "request": Request, "credential": Credential \| null }` |
| result | `null` once the stream ended with a `done` event |
| error | `ProviderError` |

Runs one request. While it runs, the plugin sends one notification per event:

```json
{"jsonrpc":"2.0","method":"stream/event","params":{"id":7,"event":{"type":"text_delta","text":"Hel"}}}
```

`id` is the `id` of the `stream` request the event belongs to (`StreamEventParams`). The rules:

- Events are sent in order, all before the response to the `stream` request.
- A successful stream's last event is `done`; the plugin then responds with `null`.
- The plugin does not retry. It classifies a failure in `ProviderError` (`kind`, `retryable`, `retry_after`) and responds with it; the Core decides. The Core retries only a failure that comes before the first content event (`text_delta`, `thinking_delta` or `tool_call`). A stream that fails after one ends the run, and the Core keeps what arrived.
- The Core assembles the assistant message from the events. The plugin never sends one.

### `call_tool`

| | |
|---|---|
| params | `{ "tool": "<tool name>", "args": { ... }, "call_id": "<id>" }` |
| result | `ToolResult`: `{ "content": [...], "details": ..., "usage"?: { ... }, "is_error": false }` |

Runs one call of one of the plugin's tools. A tool is declared in `Manifest.tools` as a `ToolDeclaration`: a `name` (unique across all loaded plugins; the first plugin in config order keeps a contested name), a `description` for the model, a JSON Schema for the arguments object in `parameters`, a `mode`, and the kinds of dialog it `asks`:

- `parallel` (the default): consecutive parallel calls in one assistant message form a group that the Core runs concurrently.
- `sequential`: the call is a barrier that runs alone, after everything before it has finished.

`asks` (empty by default) lists the dialog kinds a call may open with `ask`, such as `["confirm"]`: a tool that needs someone to answer. Each Front-end draws some kinds of dialog (the TUI draws `select`, `confirm`, `input`, `secret` and `questionnaire`; print mode draws none), and the Core leaves the tool out of a turn's tool list unless the Front-end draws every kind in its `asks`. The list is built again for every turn, so a tool is offered from the turn after a Front-end that draws its dialogs attaches, and no longer once it goes away. A call made anyway (the model calls a tool it was not offered) still runs, and its dialogs come back `not_shown`. A kind this velox does not know fails the plugin's handshake: the plugin needs a newer velox.

`call_id` (since 6.3) is the id of the call in the conversation, as in its `ToolCall`, for a tool that names what it keeps after the call; it is empty from an older Core.

The Core validates `args` against `parameters` before sending the call, so a plugin may assume they are well-formed. A call that fails is still a *successful response* with `is_error: true` and the reason in `content`; the model reads it and may recover. `details` is JSON for renderers and other plugins and is never sent to the model.

`usage` (since 6.3, optional) is a `Usage`, as on an assistant message, for a tool that calls a model of its own: what that cost, on a failed call too. The Core stores it with the result, and the Front-end adds its `cost` to the session's spend when the call ends and when a saved result is shown again; it never counts toward the session's context, and the model never sees it. A `usage` on `tool/progress` output is ignored.

While the call runs the plugin may send partial output:

```json
{"jsonrpc":"2.0","method":"tool/progress","params":{"id":8,"output":{"content":[{"type":"text","text":"3 of 10 files"}],"details":null}}}
```

`id` is the `id` of the `call_tool` request; `output` is a `ToolOutput` (`ToolProgressParams`). Calls have no timeout and the plugin must stop on `cancel` (below).

### `display`

| | |
|---|---|
| params | `{ "requests": DisplayRequest[] }` |
| result | an array with one entry per request, in order: `StyledLine[]`, or `null` |

How the user sees a tool call. The Core asks when a call starts (`{"type":"call","tool":"read","args":{...}}`, the header), each time it passes on progress and when the call ends (`{"type":"result","tool":...,"args":{...},"result":ToolResult,"partial":true}`, the body; `partial` is true while the call still runs and `result` then holds the progress), and once for a whole stored session when the user resumes it, which is why requests come in a batch. An answer of `null`, an unknown tool, a call whose `args` the tool cannot read, or an error leaves the Front-end to render its default: the tool's name and compact arguments as the header, and the text of the result as the body. A tool renders nothing unless its author wrote `display_call` or `display_result`, so a plugin that has none may answer `null` for everything. The Core never sends a `display` request to a plugin that has no tools.

A plugin gets the hook timeout (below) to answer a `display` request. One that does not is not waited for again until the next reload: its calls are drawn the default way, the user is told once, and the plugin stays enabled. A `display` request must be pure: it runs again whenever a session is shown, and never changes anything. The Front-end shows the last few lines of the body and offers all of it in a pager, so send every line.

### Styled lines

A rendered header or body is a list of `StyledLine`, each a list of `StyledSpan`: `{ "text": "...", "role": "accent", "bold": true }`. `role` is one of `text` (the default), `accent`, `muted`, `dim`, `success`, `warning` and `error`; it says what the text *means*, and the Front-end maps it to the terminal's own colours. `bold`, `italic`, `underline` and `strikethrough` default to false, and a default `role` and false flags may be left out. There are no raw colours and no escape sequences: the Front-end strips control characters from the text. A line has no width; the Front-end wraps it. The Core passes on at most about ten progress updates per second of a call, the latest, so a tool may report as often as it likes.

### `run_command`

| | |
|---|---|
| params | `{ "command": "<name>", "args": "<what the user typed after the name, trimmed>" }` |
| result | `null` |
| error | `PluginError`: why the command failed |

Runs one of the plugin's commands. A command is declared in `Manifest.commands` as a `CommandDeclaration`: a `name` (what the user types after the slash), a `description` shown in completion, and `completes`, whether the plugin answers `complete` for it. Names are unique across all loaded plugins and the first plugin in config order keeps a contested one; the Core also reserves `amend`, `keymap`, `login`, `logout`, `model`, `new`, `quit`, `reload`, `resume`, `theme` and `thinking`, and drops a plugin's command of that name. Either way the user is told, and the rest of the plugin loads.

The Core sends the request as soon as the user asks, even while a run is in progress. A successful command is silent: the response is `null`. A failed one answers with a `PluginError`, whose message the user sees. A command that can be given up on stops on `cancel` (below) and answers with an error.

### `complete`

| | |
|---|---|
| params | `{ "command": "<name>", "prefix": "<what the user has typed after the name so far>" }` |
| result | an array of `Completion`: `[{ "value": "...", "description": "..." }]` |

The ways to finish a command's arguments. The Core sends it only for a command that declared `completes`, as the user types, and cancels a request the user has typed past. It gives up on an answer that takes more than a couple of seconds, and an error counts as no completions. `value` replaces the argument text; `description` is optional.

### `system_prompt`

| | |
|---|---|
| params | none |
| result | an array of `PromptSection`: `[{ "id": "my-plugin", "text": "..." }]` |
| error | `PluginError` |

The `system_prompt` hook. The Core sends it only to plugins whose manifest lists `"system_prompt"` in `hooks`, at the start of every run. The system prompt is the Core's base text followed by every section, plugins in config order and a plugin's sections in the order it returned them, separated by blank lines. `id` names the section for diagnostics. If the call fails, the plugin's sections are left out of that run and the user is told; the run goes on.

Like every hook below, it gets a timeout (see [Hooks](#hooks)), and a plugin that does not answer in time is treated as failed.

### Hooks

A hook is a request the Core sends to a plugin whose manifest lists the hook in `hooks`: `system_prompt` (above), `input`, `context`, `tool_call`, `tool_result` and `amend`. The plugins subscribed to a hook form a chain in config order, and each sees what the one before it answered. A plugin is subscribed to a hook once: it has one handler for each.

**Timeouts.** A hook gets `[hooks] timeout` from the config (10 seconds by default), or the `hook_timeout` of the plugin's `[[plugin]]` entry. When it runs out the Core stops waiting, sends `cancel` for the request, and treats the hook as failed. A failed hook (an error response, or a timeout) is skipped and the user is told, except for `tool_call`, where it blocks the call. A plugin in the middle of a hook is not disabled; later requests are sent as usual. Time the plugin spends waiting for the user in a dialog (an `ask` call, below) does not count towards the timeout: the clock stops while any of the plugin's dialogs is open.

#### `input`

| | |
|---|---|
| params | `Input`: `{ "text": "...", "source": "user" }`; `source` is `user`, `command` or `plugin` |
| result | `InputAction`: `{ "action": "continue", "text": "..." }` or `{ "action": "consume" }` |

Text on its way to becoming a user message: what the user submits, steers or amends, after a `/skill-name` was expanded. `continue` goes on with the given text, which a plugin may rewrite; `consume` means the plugin handled the input itself, so no message is made and no later plugin sees it. Input that is consumed starts no run. The hook sees the text only: the images the user attached stay with the Core, each going with its `[image N]` token, so one whose token the rewritten text no longer has is dropped (see [User messages and their images](#user-messages-and-their-images)). A hook that only means to catch what the user typed returns `continue` with the text unchanged for any other `source`.

#### `context`

| | |
|---|---|
| params | `ContextParams`: `{ "messages": Message[] }` |
| result | `Message[]` |

The messages the next provider request would carry. What the plugin returns is sent instead, for that one request only: the session keeps the conversation as it was, and the hook runs again before every request. A tool call must stay together with its result, or the provider may refuse the request.

#### `tool_call`

| | |
|---|---|
| params | `ToolCall`: `{ "id": "...", "name": "...", "args": { ... } }` |
| result | `ToolCallAction`: `{ "action": "continue", "args": { ... } }` or `{ "action": "block", "reason": "..." }` |

Sent for a call that passed validation against its tool's schema, right before the call's group runs, so the plugin sees what earlier groups did. `continue` runs the call with the given arguments, which a plugin may rewrite; the Core validates them again, and a call that fails is not run. `block` does not run the call: the model gets `reason` as an error result, and no later plugin sees the call. A plugin that fails or times out blocks the call, with a reason that says so.

#### `tool_result`

| | |
|---|---|
| params | `ToolResultParams`: `{ "call": ToolCall, "result": ToolResult }` |
| result | `ToolResult` |

Sent for a call that ran, after it ended: the plugin answers the result the model gets, which may be what it was given. `call.args` are the arguments the call ran with. A call that was blocked or rejected has no result to hook.

#### `amend`

| | |
|---|---|
| params | `AmendParams`: `{ "discarded_messages": Message[], "discarded_entries": PluginEntry[] }` |
| result | `null` |

Sent when the user amends an earlier message, to the plugins that subscribed to it, in config order. The Core has already cut the session back, so `messages` and `entries` show what was kept; the run from the edited message starts once every subscribed plugin has answered. `discarded_messages` are the amended message and everything after it, oldest first; `discarded_entries` are the entries the plugin itself appended in that stretch (never another plugin's). The hook cannot veto the amend: a plugin that has something to say, such as what it did not put back, says it with `notify_user`. A hook that fails or times out is skipped, the amend goes ahead, and the user is told that what the plugin changed in the discarded turns was not reverted.

### `event`

| | |
|---|---|
| params | `PluginEvent`, tagged by `type` |
| result | none: a notification |

Tells the plugin that something happened in the session. The manifest's `events` lists the kinds it wants (`session_start`, `session_end`, `run_start`, `run_end`, `turn_start`, `turn_end`, `message_end`, `tool_start`, `tool_progress`, `tool_end`), and the Core sends only those. Events arrive in the order they happened, and the Core never waits for them, so a plugin that is slow falls behind instead of slowing the run. Events only inform: a plugin cannot change anything with them. They are not the Front-end's events, and the two sets may differ.

- `session_start { reason }`: `startup`, `resume`, `new`, `amend` (the session was cut back and a run starts from the edit) or `reload`.
- `session_end { reason }`: `new`, `resume` or `reload`; sent before the session is replaced.
- `run_start` after input was accepted, `run_end { outcome }` with `outcome` `{ "status": "completed" | "aborted" }` or `{ "status": "error", "message": "..." }`.
- `turn_start` before a provider request, after the `context` hook; `turn_end` after the turn's tool results were appended, before notices and steers are taken. A turn that was aborted or failed has no `turn_end`.
- `message_end { message }` for each user, assistant and tool result message appended.
- `tool_start { call }` with the arguments the call will run with, `tool_progress { id, output }` (at most about ten a second), and `tool_end { id, result }` after the `tool_result` hook.

### `core`

| | |
|---|---|
| direction | plugin to Core |
| params | `CoreRequest`, tagged by `call` |
| result | depends on the call |
| error | `PluginError`: the Core refused the call |

What a plugin asks of the Core, from inside any request it is handling and from an event handler. A call never waits for the work it causes, so a handler can make any of them without deadlocking: `send_message` is queued and its answer only says the Core took it, `abort` takes effect at once but only matters at a boundary (the next checkpoint), `notify_agent` queues a notice for the next boundary that takes one, and `append_entry` answers once the entry is written. The one call that waits is `ask`, which waits for the user. The calls:

| `call` | other fields | answers |
|---|---|---|
| `messages` | `since`? | `Message[]`: the session's messages, oldest first, from the one at index `since` (default 0). Within one `session_generation` messages are only ever added, so a plugin that keeps up with them asks for the ones after those it has (since 6.2; an older Core ignores `since` and answers every message) |
| `entries` | | `PluginEntry[]` (`{ "kind", "data" }`): the entries this plugin appended, oldest first. Another plugin's entries are never visible |
| `model` | | `ActiveModel`: `{ "provider", "model": Model, "thinking" }`, what the run is making its requests with: the working selection |
| `info` | | `HostInfo`: `{ "cwd", "velox_version", "plugins", "session_generation", "data_dir", "session_file", "config_path" }`. `plugins` lists the loaded plugin ids in config order. `session_generation` is a process-local counter advanced on every session start (new, resume, amend, reload); use it to invalidate temporary state, not as a persisted session id. `data_dir` is a directory only this plugin uses, for state that outlives a session; the Core creates it, and it is `null` when velox keeps no data on disk. `session_file` is the file the session is stored in, which exists once the first entry is written, and `null` when the session is not saved; a plugin that keeps files for a session puts them beside it, so they go away with it: in a directory named like it with an extension of the plugin's own (`<session>.<extension>`). A fork gets hard links to the files in that directory, so a plugin writes each file once or replaces it whole, and never changes one in place. `config_path` (since 6.3) is the config file the Core loaded, so a plugin can start `vx --config <config_path>` with the same config; it is `null` when there is none and from an older Core |
| `models` | | `AvailableModel[]` (`{ "provider", "model": Model }`, since 6.3): every model the loaded providers offer, in config order. Providers list their models in the background, so one that has not answered yet offers what it offered last time, or nothing |
| `set_config` | `config` | `null` (since 6.3) |
| `send_message` | `text`, `delivery`, `source`, `selection` | `null` |
| `abort` | | `null` |
| `append_entry` | `kind`, `data` | `null` |
| `ask` | `dialog`, `timeout` | `DialogOutcome` |
| `notify_user` | `level`, `text` | `null` |
| `notify_agent` | `text` | `null` |
| `notify_login` | `notice` | `null` |
| `set_status` | `key`, `text` | `null` |
| `set_widget` | `key`, `lines` | `null` |

- **`send_message`** sends `text` as a user message, which goes through the `input` hook first (with `source` `command` when a command sends it, otherwise `plugin`; `user` counts as `plugin`). `delivery` `steer` hands it to the run in progress, which takes it at its next boundary, and starts a run when there is none. `next_run` queues it until the run in progress has ended and then starts a run from it, at once when there is none; it is the only way a plugin chains runs. Messages are delivered in the order the Core acknowledged them. An amend discards the ones not yet delivered. The optional `selection` (`{ "provider", "model", "thinking" }`, `thinking` optional) is how a plugin changes the model: the run adopts it as its working selection when it takes this message, never before, so the model cannot change halfway through a run's turns. Without `selection` the message continues with the model in use and never changes it. `thinking` is the level to run at, or the level in use when the message is taken; a level the model does not support becomes the nearest one it does. Steers taken together at one boundary reach the same next turn and the latest message's `selection` governs the whole batch; a message without one leaves an earlier one's standing. A model the Core does not offer fails the run that takes the message, and the working selection stays as it was. The user's own staged choice is never touched or consumed by a plugin's message. There is no call that changes the model at once: `set_model` was removed in protocol 5.0.
- **`set_config`** (since 6.3) makes `config`, a JSON object, the calling plugin's whole `[plugin.config]` in the config file the Core loaded, for a plugin whose Command changes its own settings. What stays keeps its comments and formatting, and keys not in `config` are removed. It writes only the caller's own `[[plugin]]` entry (adding one when the file has none), and no other file; the file is locked while it is changed, and one that does not load is never written over. The plugin is not initialized again, so it takes the new config itself; a reload reads it from the file like any config. It fails when `config` is not an object, when the Core was started without a config file, or when the file cannot be written.
- **`abort`** aborts the run in progress at the next checkpoint: right after the hook or tool in progress returns, or mid-stream if the model is streaming. It does nothing when no run is in progress.
- **`notify_agent`** leaves an **agent notice**: `text` goes to the model, from this plugin, rather than to the user. It is the way to tell the model something without speaking as the user: unlike a `steer` message it never starts a run, never makes the run skip tool calls that have not started, and is not seen by the `input` hook. The Core takes it at the next boundary of the run in progress, together with the steers, before them. When the run is ending (the model answered without calling a tool and nobody steered) the notice waits for the next run, which takes it right after its input message and before its first request. A notice never keeps a run going. Notices not yet taken are dropped on every `session_start` (new, resume, amend and reload). A taken notice is stored in the session as a `Message` with `role: "agent_notice"` (`plugin`, `text`), which plugins see in `messages` and in the `context` hook; amend drops it with the turns after the edited message. Providers send it as a user-role message, `<agent-notice from="plugin-id">text</agent-notice>` unless a provider has something better. The TUI shows one muted line, `· notice from <plugin>`; print mode shows nothing.
- **`append_entry`** writes an entry into the session file. The model never sees it, and it is discarded, with everything after it, when the user amends an earlier message, so a plugin's state stays consistent with the conversation. Entries of a plugin that is not loaded stay in the file untouched.

The session's entries are how a plugin restores state: read `entries` when a `session_start` event arrives.

**Talking to the user.** The UI points are plain data; how they look is up to the Front-end.

- **`ask`** puts a `dialog` to the user, tagged by `kind`: `select` (`title`, `options`), `confirm` (`title`, optional `message`), `input` (`title`, optional `placeholder`), `secret` (`title`; like `input`, but what is typed is masked and never echoed) or, since 6.1, `questionnaire` (`questions`, each a `Question`: `question`, a short `header`, `options` of `{ "label", "description", "preview"? }` and an optional `multi_select`; the Front-end adds a way to type an answer to each). The answer is a `DialogOutcome`, tagged by `outcome`, and it is one of four:
  - `{ "outcome": "answered", "value": Answer }`: the user answered. The `Answer` is tagged by the `kind` of the dialog: `{ "kind": "select", "index": 1 }` (the index of the option chosen), `{ "kind": "confirm", "confirmed": true }`, `{ "kind": "input", "text": "main" }`, `{ "kind": "secret", "text": "..." }` or `{ "kind": "questionnaire", "answers": [{ "selected": ["Auth"], "typed": "audit log", "note": "..." }, {}], "note": "..." }` (one entry per question, in order; `selected` holds labels, a question that is not `multi_select` has `selected` or `typed`, never both, and `{}` is a question left blank).
  - `{ "outcome": "cancelled" }`: the user dismissed the dialog, or the Front-end went away while it was on screen. The run is *not* aborted.
  - `{ "outcome": "not_shown" }`: the user never saw the dialog, because the Front-end does not draw its kind, there is no Front-end (print mode), or the Front-end went away while the dialog was still waiting its turn. It is no refusal of the user's, so a tool that needed the answer says so to the model rather than reporting a refusal.
  - `{ "outcome": "timed_out" }`: the optional `timeout` (a `Duration`, counted from when the dialog is shown) ran out first.

  A plugin that guards something treats everything but an answer as a refusal. Dialogs from several plugins, or from tools running in parallel, queue and are shown one at a time in the order they were asked. `ask` is the one call that is not answered at once, so a plugin should not hold a lock across it. A tool that asks declares the kinds in its `asks`, so that it is only offered where someone can answer (see `call_tool`).
- **`notify_user`** says something as a line in the conversation, at `level` `info`, `warning` or `error`. It is not stored in the session.
- **`notify_login`** tells the user how a login is going, as a `notice` tagged by `type`: `auth_url` (`url`, optional `instructions`: a page to sign in at, which a Front-end that can opens in the browser), `device_code` (`url`, `code`) or `progress` (`message`). It is not stored in the session.
- **`set_status`** shows `text` in the footer under `key`, after the Core's own information and in config order of the plugins, cut to fit. Setting the same `key` again replaces it; a missing `text` removes it. Keys are the plugin's own.
- **`set_widget`** shows `lines` (`StyledLine[]`) as a block above the editor under `key`. An empty `lines` removes it.

In print mode there is no one to ask: tools with an `asks` are not offered, every dialog is answered `not_shown` (with a note on stderr), warnings and errors from `notify_user` go to stderr (all levels with `-v`), and statuses and widgets are dropped.

### Cancelling

The Core sends the notification `cancel` with `{ "id": <id of the request> }` (`CancelParams`) and keeps waiting for the response, for a few seconds at most when the user aborts the run: a plugin that has not responded by then is given up on. For a `stream` request the plugin stops as soon as it can and responds with a `ProviderError` of kind `cancelled`; events already sent are kept. For a `call_tool` request it stops and responds with an error `ToolResult`. For a `run_command` request it stops and responds with a `PluginError`. For a hook the Core has given up on, the response is ignored, so the plugin may simply drop it. A `cancel` for a request that has already finished is ignored.

## Encoding notes

- Enums are tagged by a field, in `snake_case`: `Message` by `role`, `AssistantBlock`, `ProviderEvent` and `ContentBlock` by `type`. A variant that wraps a struct has that struct's fields next to the tag: `{"type":"usage","input":12,"output":3}`.
- A `null` or missing optional field means "not present".
- A `Duration` is `{ "secs": u64, "nanos": u32 }`.
- A `ProviderError` travels in the JSON-RPC `error`: the object goes in `error.data`, with `error.message` repeating `ProviderError.message` and `error.code` `-32000`. A `PluginError` is the same with `error.data = { "message": ... }`. An error without that `data` (code `-32601` for an unknown method, `-32602` for params that do not fit, `-32603` for a failure inside the receiver) reads as an `other` provider error or a plugin error carrying `error.message`.

```json
{"jsonrpc":"2.0","id":7,"error":{"code":-32000,"message":"rate limited","data":{"kind":"rate_limit","retryable":true,"retry_after":{"secs":2,"nanos":0},"message":"rate limited"}}}
```

## Usage and cost

A `usage` event reports raw counts: `input` (tokens neither read from nor written to the cache), `output` (reasoning included; `reasoning` says how much of it, when known), `cache_read`, `cache_write` and `cache_write_1h`. The last two are disjoint: 1h writes are not also counted in `cache_write`. The Core stores the event as sent and prices nothing: the provider fills `cost` (dollars) from the `cost` rates of the `Model` it listed, which are dollars per million tokens. When a request's total input, cached tokens included, exceeds a tier's `above_input_tokens`, that tier's rates price the whole request; of several exceeded tiers the highest wins. A model with no `cost` has none to fill. `velox-sdk` has `cost::calculate` for this.

## Tool calls in a stream

A provider reports a tool call as one complete `tool_call` event, `{"type":"tool_call","id":"call_1","name":"read","args":{...}}`, once the model has finished producing its arguments; the Core never sees argument fragments. If the model's arguments are not valid JSON, the provider sends the raw text as a JSON string in `args`; it fails schema validation and the model gets an error result. The stream then ends with `done` and `stop_reason: "tool_use"`. The Core replays the call to the provider on the next request as a `tool_call` block of the assistant message, followed by a `Message` with `role: "tool_result"` for it.

## User messages and their images

A user message (`role: "user"`) holds `content`, a list of `ContentBlock`s as a tool result does: `text` blocks and PNG `image` blocks. The user refers to each image they attach by an `[image N]` token in the text, and its image block comes right after the first such token:

```json
{"role":"user","content":[{"type":"text","text":"compare [image 1]"},{"type":"image","data":"iVBORw0..."},{"type":"text","text":" with [image 2]"},{"type":"image","data":"iVBORw0..."}]}
```

A message without images is a single `text` block. A provider sends the blocks in this order and adds none of its own; one whose API takes only a string for a user message joins the text blocks when there are no images.

## Replaying failed and aborted answers

The partial answer of a request that failed is kept in the conversation as an assistant message with `stop_reason: "error"`, and one the user aborted with `stop_reason: "aborted"`; either may have no content at all. The Core answers their tool calls, and those of an abort that never ran, with error results. A plugin replays such a message like any other, but must leave out one that is empty, since most APIs reject an empty assistant message.

## Replaying agent notices

A request's `messages` may hold an `agent_notice` message (`plugin`, `text`): something a plugin left for the model. A provider sends it as a user-role message, since no API has a role for it. The shared mapping, which `velox_sdk::replay::agent_notice_text` implements, is the text `<agent-notice from="plugin-id">text</agent-notice>`; a provider whose API has something better may use that instead. A provider that merges adjacent messages of one role may merge it with its neighbours.

## Credentials

A `Credential` is a JSON object the Core stores per provider id in a 0600 file the plugin never touches, and sends with every `models` and `stream` request, so a plugin keeps no auth state. Its only key the Core reads is `expires_at` (Unix seconds, optional); the rest is the provider's own shape. An API key is `{"api_key": "<key>"}`. `null` means the Core has none stored, which for a provider that declared `auth` only happens when listing models. How a credential is obtained is [`login`](#login).

## Complete raw-protocol example

Run `vx docs examples/python` for a dependency-free Python tool plugin. It answers initialize, tool calls, display and system-prompt requests, and returns JSON-RPC errors for unknown methods. Register it with `vx plugin add --command python3 /absolute/path/to/plugin.py`. Run `vx docs schema` for the full JSON Schema, including messages, models, errors and every method's params.

## Keeping this in sync

For contributors working in a source checkout: `schema.json` is generated. After changing a type in `crates/velox-protocol`, run `just protocol-schema` and review the diff. `cargo nextest run -p velox-protocol` fails when it is stale, and its `insta` snapshot fails until you accept the change (`cargo insta review`).
