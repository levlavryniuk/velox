# What velox has today for running a subagent

**Scope and freshness.** Written for [Research velox's seams for running a subagent](https://github.com/levlavryniuk/velox/issues/206), while designing velox's scout and reviewer subagents. It reads the code at `main` (d0ba8b8, velox 0.2.13) on 2026-12-01. Every claim cites a file and function in this repository; a sentence marked *inference* is my reading of the code, not something the code states. Nothing here decides anything: it says what exists, what is missing, and what each way of running a subagent would cost.

## Short answer

- A first-party plugin can run a subagent today by starting `vx -p --no-session` as a child process. That works end to end for the final answer, abort and (with care) timeouts. It gives the plugin **no structured view** of the child: no event stream, no usage or cost, no transcript, no tool restriction, no thinking-level flag, no system-prompt flag. What the plugin can observe is stdout (the last assistant text), stderr, and the exit code.
- A Core-hosted separate run has no precedent and no seam. The Core holds exactly one Run and one session per `Core`; first-party plugin instances are shared `Arc`s that remember a single Core handle. Building it means a new `CoreRequest` plus a way to start a second, restricted Core inside the first.
- Partial results, abort propagation and parallel calls are already solid and need no change. Attributing a subagent's usage or cost to the session has no seam at all today, whichever way the child runs.

## 1. The two ways to run one

### 1a. The plugin starts a `vx` process (pi's approach)

**Finding the binary.** First-party plugins are compiled into the `vx` binary (ADR 0001, `docs/adr/0001-plugin-loading.md`; wiring in `crates/velox-agent/src/plugins.rs::registry`). In a real run `std::env::current_exe()` is therefore `vx`. Nothing in the repository calls `current_exe` outside tests (`crates/velox-test-fakes/src/transport.rs::example_binary` uses it to find test example binaries). Two cases make it wrong:
- ADR 0001 has tests run first-party plugins over the subprocess transport too, and each plugin crate ships its own `main.rs` (`plugins/velox-plugin-shell/src/main.rs`). In those runs `current_exe()` is the plugin binary or the test binary, not `vx`.
- *Inference:* `vx update` (`crates/velox-agent/src/self_update.rs`) replaces the binary with cargo while a session may be running; on Linux `current_exe()` then reads the replaced file as `... (deleted)`. A plugin that wants to be safe falls back to `vx` on `PATH`.

**What print mode accepts.** The whole flag set is in `crates/velox-agent/src/cli.rs::Cli`: `-p/--print`, `-v/--verbose`, `-c/-r/--session/--no-session`, `--config <PATH>`, `--model <PROVIDER/MODEL>`, and the prompt as an argument or on piped stdin (`print.rs::read_prompt`: stdin first, then the argument). There is **no** flag for tools, thinking level, system prompt, extra instructions, turn limit, or output format.

**What print mode emits** (`crates/velox-agent/src/print.rs`):

| Channel | Content |
| --- | --- |
| stdout | Only the final answer: `answer()` keeps `message.text()` (all text blocks joined) of the **last** `MessageEnd` assistant message, and `write_answer` adds a trailing newline. |
| stderr | `warning:`/`error:` notifications always, every level with `-v` (`show_ui`); `warning:` for run `Warning` events (`present`); with `-v`, one line per tool call: the name and its JSON arguments, cut to 200 characters (`tool_line`, `TOOL_LINE_LIMIT`); a note for each dialog print mode could not show (`unshown_dialog_note`); the failure message, prefixed `vx: ` (`fail`). |
| exit code | 0 completed; 1 run or plugin failed (`EXIT_FAILURE`); 2 usage, config or credential error (`EXIT_USAGE`); 130 aborted by SIGINT or SIGTERM (`EXIT_INTERRUPTED`). |

There is **no structured event stream**. Not in the child's output: tool results, thinking, assistant messages other than the last, `Usage`, `ToolProgress`. The backlog already wants this: `IDEAS.md` item 3 ("an opt-in machine-readable result for `vx -p`... Session identity, outcome, model and usage"), with evidence in [velox-feature-candidates.md, section 2](velox-feature-candidates.md). pi's example parses `--mode json` events instead (see [subagent-prior-art.md](subagent-prior-art.md)).

**Abort of the child.** Print mode listens for SIGINT and SIGTERM (`crates/velox-agent/src/interrupt.rs::Interrupts`). The first signal calls `core.abort()` and the run unwinds ("given the time it needs to stop"); a second signal gives up (`print.rs::answer`). So a plugin that sends SIGTERM and waits gets a clean `aborted` exit 130; it sends SIGKILL after a deadline as pi does. The shell plugin's `bash` tool is the in-repo pattern for the process handling: own process group, `kill_on_drop(true)`, `killpg` on cancel or timeout (`plugins/velox-plugin-shell/src/bash.rs::Running::spawn`, `kill`). Note that a plugin's own children are out of reach of the terminal's Ctrl+C because the Core starts subprocess plugins in a group of their own (`crates/velox-engine/src/subprocess/mod.rs::SubprocessPlugin::spawn`, `process_group(0)`); a compiled-in plugin shares the `vx` process, so the same care applies: put the child in its own group so the terminal does not signal it directly, and let the Core's abort be the only path.

### 1b. A new Core call that hosts a separate run

What exists:
- `Core::start(config, registry, environment, session, credential_store)` (`crates/velox-engine/src/core.rs::Core::start`) builds a complete headless Core and takes an arbitrary `Session`, including `Session::ephemeral()`. Starting a second one in the same process is possible from the `velox-agent` crate, which has the `Registry`.
- The engine keeps the `Registry` (`Inner.registry`, `core.rs:95`) and `reload` calls `Loaded::load` again with it (`core.rs::Core::reload`), so the engine can already load a plugin set from a config it is handed.

What blocks it:
- **One Run per Core.** `Control` has a single `Slot.current` (`crates/velox-engine/src/control.rs::Slot::begin`); a second `begin` returns `None` and the input queues (`begin_or_queue`). A subagent run inside a tool call of the parent Run cannot share the parent's `Control`. It needs its own `Core`/`Control`.
- **Plugins are shared instances with one Core handle.** `Registry::with(id, Arc<dyn Plugin>)` (`load.rs:62`) and `Registry::load` hands out the same `Arc` for a first-party entry (`load.rs:82-90`). `Loaded::load` calls `plugin.connect(calls.handle_for(id))` on it (`load.rs:484`), and the SDK's `Built::connect` **overwrites** the stored handle (`crates/velox-sdk/src/builder.rs:435`). A second Core loading the same registry would repoint every first-party plugin at the child Core. *Inference:* a child Core needs a freshly built registry (`plugins::registry(&config)` builds new instances each call), which only the `velox-agent` crate can do; `velox-engine` has no factory.
- **Layering.** A plugin cannot depend on the engine (`just layering`: `forbid velox-sdk velox-engine`, `justfile:148-156`), and ADR 0001 forbids an in-process back door. So the capability would be a new `CoreRequest` variant in `crates/velox-protocol/src/core_call.rs` (the `core` request is the only plugin-to-Core channel) answered in `crates/velox-engine/src/calls.rs::answer`. That `call` would have to wait for a whole run, but `calls.rs` documents that only `ask` waits ("`send_message` is queued... a call cannot wait on the work it asked for"), so it needs a deliberate exception, or a start-then-poll pair.
- The engine would need a way to build the child's restricted plugin set (no subagent tool) and its own prompt, which today come from `Config` plus the plugins (`prompt.rs::PromptPipeline::base` is fixed text).
- Credentials and the model list would be shared in memory (`Arc<Credentials>` in `Inner`), which is better than 1a (no second process lock dance), but that is the only gain.

**Cost summary.** 1a: no protocol change, works for the final answer today, lacks observability. 1b: a protocol major bump (AGENTS.md welcomes it), changes in `velox-protocol`, `velox-engine::calls` and `velox-agent` wiring, and a decision on how the nested run reports (events, usage). The child's events would be the engine's own `Event` stream, so it is the one route that gets structured progress and usage without a new print format.

## 2. What a child gets (credentials, config, instructions, tools)

| Thing | Via a child `vx -p` process | Source |
| --- | --- | --- |
| Credentials | Inherited. The child reads the same `credentials.json` in the data directory (`Config::credentials_path`, `config.rs:515`; `velox-agent/src/credentials.rs::store`). Renewals take a cross-process file lock, so a rotating refresh token is spent once (`crates/velox-engine/src/credentials.rs::CredentialStore::lock`, doc on `lock`). | the plugin does nothing |
| Config | Inherited only if the child resolves the same file: `--config`, else `VELOX_CONFIG`, else the home default (`velox-agent/src/config.rs::path`). **A plugin cannot see which path the parent used**: `HostInfo` (`core_call.rs:62`) has `cwd`, `velox_version`, `plugins`, `session_generation`, `data_dir`, `session_file`, and no config path. A parent started with `--config` hands its plugins nothing the child could reuse, short of reading `std::env::args()` in-process. | gap |
| Plugins in the child | The whole config's plugin list loads again, including the subagent plugin. There is **no per-tool allow or deny**: `ToolRegistry` is whatever the loaded plugins declare, and the only filter is the `asks` check against the Front-end (`crates/velox-engine/src/tools.rs`, line 227). Tools with `asks` are left out in print mode (`protocol.md` "print mode"), which removes the questionnaire tool for free. | gap: no way to withhold one tool |
| No recursion | Cheapest fit: the subagent plugin checks an environment variable the parent sets (for example `VELOX_SUBAGENT=1`) at `initialize` and declares no tool. *Inference:* this works because a compiled-in plugin sees the process environment; nothing in the SDK forbids it. The alternative, a generated config that disables the plugin, needs the parent's config, which the plugin does not have. | plugin-local |
| Context files and skills | Inherited. Discovery runs from `Environment.cwd` and `home` (`crates/velox-engine/src/instructions/mod.rs::Instructions::discover`; the child's cwd is the parent's unless the plugin sets it). | automatic |
| System prompt | Fixed base, "You are velox, a coding agent..." plus `system_prompt` sections from plugins plus skills plus context files (`prompt.rs::PromptPipeline::build`). A subagent's own prompt can reach the child two ways: as the first user message (stdin or argument), or as a `system_prompt` hook section of the subagent plugin when it runs in the child and reads the agent definition from an environment variable. The base prompt cannot be replaced. | partial |
| Model | `--model provider/model` works. The parent's current model is available to a tool through `cx.core().model()` (`CoreRequest::Model`, answered by `calls.rs::active_model` as `ActiveModel { provider, model, thinking }`). | works |
| Thinking level | **No flag.** The child's level is the config's `thinking`, else the default, `ThinkingLevel::Off` (`core.rs::Core::start`: `session.model().map(..).or(config.thinking).unwrap_or_default()`). The parent's level, which the user may have set in the TUI, cannot be passed. | gap |
| Session | `--no-session` gives `Session::ephemeral()` (`velox-agent/src/session.rs::open`), so nothing is written and nothing is resumable. Without it the child writes a real session into the shared sessions directory, where it would appear in the user's `/resume` list (`Config::sessions_dir`, `config.rs:501`). | see section 5 |
| Startup cost | Each child starts a full Core: loads every plugin, then lists models in the background from a cache (`Core::start` docs). Print mode waits for the model only on a cold cache (`print.rs::run` calls `await_model`). | per call |

## 3. Partial results, streaming and the tool card

- A tool reports partial output by calling `cx.progress(ToolOutput)` (`crates/velox-plugin/src/cx.rs::ToolCx::progress`; SDK `Tool::call` gets `&ToolCx`). The Core keeps only the **latest** value in a `watch` channel and forwards at most one `Event::ToolProgress` per `PROGRESS_INTERVAL` of 100 ms (`tool_exec.rs::call_tool`, `report_progress`). Each event carries the tool's `display_result(.., partial = true)` lines (`tool.rs` SDK `display_result`). Over a subprocess plugin the same is the `tool/progress` notification (`docs/user/protocol.md`).
- Because only the latest progress survives, a subagent that streams should send **cumulative** state each time (for example "tool calls so far" plus a status line), not deltas. `ToolOutput.content` is what the model would read; `ToolOutput.details` is for renderers and never reaches the model (`protocol/src/tool.rs::ToolOutput`).
- The Front-end renders lines the tool's `display_call` and `display_result` return as `StyledLine`s (`Role`s, no colours). Both are required to be pure and run again when a session is resumed (`display.rs::tool_displays`), from the stored `ToolResult` including its `details`.
- Plugin events (`PluginEvent::ToolProgress` etc., `plugin_events.rs`) are the parent's; a subagent's inner events are not part of them.

## 4. Abort, timeouts, parallel calls

- **Abort.** Each tool call gets the run's `Cancel` as `ToolCx::cancel()` (`tool_exec.rs::call_tool`: `ToolCx::new(run.cancel().clone(), ..)`). On abort the call gets `CANCEL_GRACE` (5 s) to return; otherwise the Core gives up and records `aborted: the tool did not stop when asked` (`control.rs::within_grace`, `tool_exec.rs::DID_NOT_STOP`). The plugin must therefore terminate its child inside that window or the child outlives the call. A hard kill of `vx` leaves a child running unless the child watches its parent: *inference*, nothing in the repo does this for any process.
- **Timeout.** The Core has none for tools; the SDK states "A call has no timeout and must stop when `cx.cancel()` fires" (`crates/velox-sdk/src/tool.rs::Tool` docs; `protocol.md`: "Calls have no timeout"). Hooks have `[hooks] timeout`; tools do not. `bash` solves it with a required `timeout_seconds` argument (`bash.rs::BashArgs`). A subagent tool must impose its own deadline and has no turn limit to lean on: print mode has no `--max-turns`.
- **Parallel.** `ExecutionMode::Parallel` is the default; consecutive parallel calls of one assistant message run with `join_all` (`tool_exec.rs::groups`, `run_group`), results come back in call order, there is no concurrency cap, and a steer or abort skips only groups that have not started. The subprocess plugin serves calls concurrently (`crates/velox-sdk/src/serve.rs`, a `JoinSet` per call). So several scouts in one assistant message already run concurrently; any cap (pi uses 4 of 8) must live in the plugin.
- **Result size.** The Core never trims a tool result ("`text`: ... which the Core never trims or rewrites", `tool.rs::ContentBlock::Text`). A subagent plugin must cap what it returns itself, as `bash` does (`plugins/velox-plugin-shell/src/tail.rs`, `MAX_LINES`, `MAX_BYTES`).
- **Failure shape.** A failed call returns `ToolError` → `ToolResult::error` (`is_error: true`), which the model sees and can recover from (`sdk/src/tool.rs::ToolError`).

## 5. Usage and cost

- Usage lives on assistant messages: `AssistantMessage.usage: Option<Usage>` with `cost: Option<Cost>` filled by the provider from the model's rates (`protocol/src/message.rs::Usage`).
- The TUI footer adds cost from `MessageEnd` assistant messages as they arrive and from the replayed history on resume (`velox-terminal-ui/src/app.rs`, `footer.record`, around lines 996 and 1158). It also **overwrites** `context_used` with each message's usage (`footer.rs::Footer::record`), so a subagent's assistant message injected into the parent's stream would corrupt the parent's context gauge.
- A plugin has no call that adds usage or cost to the session. `ToolOutput.details` and `append_entry` are free-form and the Front-end reads neither for cost.
- Print mode prints no usage at all (see 1a), so a child process cannot report its own cost except through a new output format (`IDEAS.md` item 3 asks for exactly the model/usage envelope).
- Consequence: today a subagent's spend is invisible to the footer whichever way it runs. Making it visible needs a protocol or Front-end change: for example a `usage` field on `ToolResult`, or the Front-end summing `details` it understands. pi has the same limit and documents it ("Child usage is displayed in tool details but is not added to the calling session's usage totals").

## 6. Where a transcript could live

| Place | Fit | Evidence |
| --- | --- | --- |
| `ToolResult.details` | Stored in the session file as part of the tool-result message (`Message::ToolResult` flattens `ToolResult`, `message.rs`), never sent to the model (`plugins/velox-plugin-anthropic/src/request.rs::tool_content` reads `content` only), replayed to the plugin's `display_result` on resume. Cheapest; grows the session file and is discarded with the turn on amend. | `protocol/src/tool.rs`, `session/format.rs::Entry::Message` |
| `append_entry` plugin entries | Also in the session file (`Entry::Plugin`), replayed through `entries`, cut with the turns after an amend (`session/mod.rs::Session::append_plugin_entry` docs). Good for a small index (child id, agent, status); not for a large transcript. | `core_call.rs::CoreRequest::AppendEntry` |
| Files beside the session | `HostInfo.session_file` plus a directory named like it with a plugin extension, `<session>.<extension>`; the files plugin does this (`plugins/velox-plugin-files/src/checkpoint.rs::Checkpoints::beside`, `session_file.with_extension("checkpoints")`). A fork gets hard links to those files, so a plugin writes each file once or replaces it whole (`HostInfo.session_file` docs; `session/sibling.rs`). Good for a large transcript; the Core does not clean such a directory on amend (*inference*: nothing in `session/` touches plugin directories, so a plugin that needs them gone on amend has to do it itself). `session_file` is `None` for an ephemeral session. | `core_call.rs::HostInfo` |
| `HostInfo.data_dir` | A per-plugin directory that outlives sessions (`<data>/plugin-data/<plugin>`, created on demand: `calls.rs::host_info`). Not tied to a session, so needs its own cleanup. | `calls.rs::host_info` |

Where the **content** would come from is the bigger question. A `vx -p` child gives the plugin only the final text and `-v` stderr lines (name and the first 200 characters of the arguments, never results). A faithful transcript needs either structured child output (the `IDEAS.md` item), reading the child's own session file (needs the child *not* to use `--no-session` and a way to point `sessions_dir` at a plugin directory, which is a config key but needs a config file the plugin does not have, see section 2), or the Core-hosted route (1b), where the engine already has every `Event` and `Message`.

## 7. Gaps, as a list

| Need | Status today | Smallest thing that would give it |
| --- | --- | --- |
| Run a child and get its final answer | Works (`vx -p --no-session`) | nothing |
| Know which `vx` to run | `current_exe()` in a real run; wrong under tests and plugin binaries | a convention (env var, or `HostInfo` field) |
| Which config the parent used | Not exposed | `HostInfo.config_path` (minor protocol bump) |
| Child withholds the subagent tool | Plugin-local env var check | none needed |
| Child restricted to read-only tools | None; the plan is a prompt rule | out of scope for the scout and reviewer |
| Pass the agent's prompt | First user message, or env var plus `system_prompt` hook in the child | `--append-system-prompt`-style flag |
| Pass the parent's thinking level | No flag | `--thinking` flag |
| Turn limit | None in print mode | `--max-turns` flag, or a plugin deadline only |
| Structured progress from child | None | `vx -p --json` event stream (`IDEAS.md` 3), or the Core-hosted route |
| Usage and cost of the child in the footer | None, either route | field on `ToolResult` or a new `CoreRequest` |
| Transcript of the child | Only through `details` of what the plugin can see | structured child output or the Core-hosted route |
| Partial results to the tool card | Works | nothing |
| Abort reaches the child | Works if the plugin kills the child in 5 s | nothing |
| Tool deadline | Plugin's own | nothing |
| Parallel children | Works, uncapped | cap in plugin |

## Sources

All in this repository at `d0ba8b8`: `docs/adr/0001-plugin-loading.md`, `docs/user/protocol.md`, `CONTEXT.md` (**Run**, **Subagent**), `IDEAS.md`; `crates/velox-engine/src/{tool_exec,control,core,calls,load,prompt,display}.rs`; `crates/velox-protocol/src/{core_call,tool,message}.rs`; `crates/velox-plugin/src/{cx,plugin}.rs`; `crates/velox-sdk/src/{tool,builder,serve}.rs`; `crates/velox-agent/src/{print,cli,interrupt,session,config,credentials,plugins}.rs`; `crates/velox-engine/src/subprocess/mod.rs`; `plugins/velox-plugin-shell/src/{bash,tail}.rs`; `plugins/velox-plugin-files/src/checkpoint.rs`; `crates/velox-terminal-ui/src/{app,footer}.rs`; `justfile` (`layering`).
