# Research: pi 1.2.0 architecture as velox's reference

For [Survey pi's architecture as velox's reference](https://github.com/levlavryniuk/velox/issues/2).

## Scope and sources

Primary sources only: the installed pi **1.2.0** packages. All paths below are relative to
`~/.bun/install/global/node_modules/@earendil-works/` (`pi` resolves there: `readlink -f ~/.bun/bin/pi` →
`.../pi-coding-agent/dist/bundle/cli.js`). Abbreviations:

- `CORE` = `pi-agent-core/dist/` (agent loop; ~1.4k lines JS, 6 files)
- `AI` = `pi-ai/dist/` (providers, streaming types, OAuth)
- `CA` = `pi-coding-agent/dist/` (the product; ~64k lines JS including TUI mode) and `CA/docs/` (shipped docs)
- `TUI` = `pi-tui/dist/`

Note: `~/.pi/agent/npm/node_modules/@earendil-works/*` contains an **older 0.80.10** copy (a dependency of installed
extensions). It is NOT pi 1.2.0 and was not used as a source. Package names are `@earendil-works/pi-*`, not the old
`@mariozechner/pi-*` scope (the doc comment at `CORE/types.d.ts:307` still says `@mariozechner/agent`).
The shipped code is compiled `.js` + `.d.ts` (no TS sources), so line numbers refer to the compiled files.

Packages worth knowing about besides the four surveyed here: `pi-codemode`, `pi-mcp`, `pi-protocol`,
`pi-client` (0.84.3), `pi-telemetry`, `chord`. These are product extras and are not surveyed here.

---

## 1. Agent loop (`CORE/agent-loop.js`, `CORE/agent.js`)

### Layering

Two layers:

1. **`agentLoop` / `runAgentLoop` / `runLoop`** (`CORE/agent-loop.js:11,43,79`) – a pure, stateless function over
   `{messages, tools}` + a config of callbacks. Emits `AgentEvent`s through an `emit` callback and returns the new
   messages.
2. **`Agent`** (`CORE/agent.js:93`) – thin stateful wrapper: owns `state.messages`, `state.tools`, two message queues,
   an `AbortController`, and a listener set. Only one run at a time; a second `prompt()` while running throws
   (`agent.js:243-247`, `341-363`).
3. On top, **`AgentSession`** in `CA/core/agent-session.js` (3,605 lines) adds persistence, extensions, compaction,
   retry, model routing, and slash commands by **monkey-patching the Agent's hook fields** and chaining
   `previousFinishTurn`/`previousTransformContext` (e.g. `agent-session.js:323-324, 435-436, 523-545, 1331-1360`).

### Turn structure (`runLoop`, `agent-loop.js:79-208`)

```
agent_start, turn_start, [message_start/end for the prompt]
outer while(true):                       # follow-ups
  inner while(hasMoreToolCalls || pendingMessages):
     (if not first turn) prepareNextTurn → may swap context/model/thinking, runs compaction;  turn_start
     append prepared + pending (steering/follow-up) messages, emitting message_start/end
     prepareRequest hook (last chance to change context/model/thinking)
     streamAssistantResponse            # transformContext → convertToLlm → streamFn
     if stopReason error|aborted → finishTurn, turn_end, agent_end, RETURN        (:143-154)
     tool calls? → executeToolCalls (or fail them all if stopReason==="length")
     finishTurn hook (may "end" / "continue"), turn_end
     pendingMessages = getSteeringMessages()                                      (:186)
  followUps = getFollowUpMessages(); if any → pendingMessages = them; continue    (:192-198)
agent_end
```

- A **turn** = one assistant message + all its tool results (`turn_start`…`turn_end`). A **run** = `agent_start`…
  `agent_end`.
- Event model (`CORE/types.d.ts:452-492`): `agent_start/end`, `turn_start/end`, `message_start/update/end`,
  `tool_execution_start/update/end`. `message_update` wraps the raw provider `AssistantMessageEvent`.
- The loop works on an extensible `AgentMessage` union (LLM messages + app-defined custom messages) and only converts
  to LLM `Message[]` at the call boundary via `convertToLlm` (`agent-loop.js:260-275`, `types.d.ts:186`), preceded by
  an optional `transformContext`.
- The loop ends when the last tool batch has no calls (or every result in the batch sets `terminate: true`,
  `agent-loop.js:465-467`) and no steering/follow-up is pending. `finishTurn` can force `end` or one more `continue`
  request (`types.d.ts:225`).

### Tool-call execution

- Tool calls from **one assistant message** are executed together (`agent-loop.js:366-373`). Default
  `toolExecution: "parallel"` (`agent.js:145`); a single tool with `executionMode: "sequential"` forces the whole
  batch sequential (`agent-loop.js:368-369`).
- **Parallel mode** (`:411-464`): calls are *prepared* sequentially (arg preparation → TypeBox validation →
  `beforeToolCall`), then allowed ones run concurrently via `Promise.all`. `tool_execution_end` is emitted in
  completion order; the `toolResult` messages are emitted afterwards in assistant source order (`:453-459`).
- **Sequential mode** (`:374-410`): prepare → execute → finalize one at a time; breaks out of the loop if `signal.aborted`.
- Per-call pipeline: `prepareArguments` shim → `validateToolArguments` → `beforeToolCall` (can `{block, reason,
  terminate}`) → `tool.execute(id, args, signal, onUpdate)` → `afterToolCall` (can override content/details/isError/
  usage/terminate) (`:481-540, 568-639`).
- Nested tool calls from inside a tool go through `runToolCall` so the same hooks apply (`:559-567`).
- Concurrency safety for file writes is **not** in the loop; it is a tool-level `withFileMutationQueue(path, fn)`
  keyed per realpath (`CA/core/tools/file-mutation-queue.js:27-51`).
- Truncated output guard: if `stopReason === "length"`, **no** tool call from that message is executed; each gets a
  synthetic error result telling the model to re-issue (`agent-loop.js:163-165, 342-362`).

### Errors

- **Tool errors never throw out of the loop.** Unknown tool, bad args, blocked, thrown exception, hook exceptions all
  become `toolResult` messages with `isError: true` (`agent-loop.js:481-540, 584-593, 628-632`). Tools report
  failure by throwing or returning `isError: true`.
- **Provider errors** must not throw from `StreamFn`; they must be encoded as a terminal `error` event + final
  `AssistantMessage{stopReason:"error"|"aborted", errorMessage}` (`CORE/types.d.ts:7-17`). The loop then emits
  `turn_end` + `agent_end` and returns (`agent-loop.js:143-154`). Any exception that escapes the loop is converted
  into a synthetic failed assistant message by `Agent.handleRunFailure` (`agent.js:364-380`).
- **Retry** lives *above* the loop, in `AgentSession`: after `agent_end`, if the last assistant message is
  `stopReason:"error"` and `isRetryableAssistantError` matches (`CA/core/agent-session.js:3010-3015`), the failed
  message is durably omitted from model context, it sleeps with exponential backoff (`baseDelayMs` 2000, 3 retries,
  `CA/core/settings-defaults.js:18-19`; `AI/utils/retry.js:95-99`) and re-runs (`agent-session.js:3060-3095`).
  **Classification is a regex over the error message string** (`AI/utils/retry.js:3-60, 189-196`: "overloaded",
  "429", "502", "fetch failed", …). A second, separate retry layer lives in the provider adapters
  (`AI/utils/provider-retry.js`, honours `retry-after`, `x-should-retry`, caps server-requested waits at 60 s so
  the higher layer can surface them).
- **Context overflow** is not retried but compacted-and-retried once (see §6).

### Abort

- A single `AbortController` per run (`agent.js:341-353`); `Agent.abort()` aborts it (`:218`). The signal is passed to
  `streamFn` (`agent-loop.js:271-275`), `beforeToolCall`/`afterToolCall`, and `tool.execute`. Tools are responsible for
  honouring it.
- Provider stream aborted → final message `stopReason:"aborted"` → loop exits as with error (`:143-154`). In parallel
  mode, not-yet-started calls resolve to an "Operation aborted" error result (`:436-443`).
- `AgentSession.abort()` additionally cancels retry sleep, compaction and branch-summary, then awaits idle
  (`agent-session.js:1941-1952`). Docs: aborting "returns queued messages to the editor"
  (`CA/docs/how-pi-works.md:13`).

---

## 2. Steering and follow-up queues

- Two FIFO queues on `Agent` (`CORE/agent.js:60-86, 184-189`): `steer()` and `followUp()`. `PendingMessageQueue` has
  mode `"one-at-a-time"` (default for both, `agent.js:139-140`; settings `steeringMode`/`followUpMode`,
  `CA/core/settings-defaults.js:5-6`) or `"all"`.
- **Steering injection points** (all in `agent-loop.js`):
  1. At run start, before the first request (`:85`).
  2. **After the whole current turn finishes**, i.e. after the assistant message *and every tool result in its batch*
     (`:186`). The injected user message is appended before the *next* assistant request (`:116-121`).
  3. After `prepareNextTurn` (which may run compaction) as a catch-up poll (`:107-112`).
  The config doc states it outright: "Tool calls from the current assistant message are not skipped"
  (`CORE/types.d.ts:239-249`).
- **Consequences vs. velox's definition** ("after a tool call or a thinking chain"): pi has **no** mid-batch boundary
  (with parallel execution there is no "next tool call" at all), and **no** thinking-chain boundary — a thinking block
  is just content inside one atomic streamed assistant message; the loop sees events only through
  `message_update`, never polls the queue during streaming.
- **Follow-up** injection: only when the inner loop would otherwise stop (no tool calls, no steering)
  (`agent-loop.js:191-198`). Interactive: Enter while streaming = steer (`CA/modes/interactive/interactive-mode.js:2711-2720`);
  Alt+Enter = follow-up (`:3665-3674`); dequeue key restores queued items to the editor (`:3684-3690, 3875-3905`).
- `AgentSession.prompt()` while streaming *requires* `streamingBehavior: "steer"|"followUp"` and otherwise throws
  (`agent-session.js:1634-1647`). Extension slash commands run immediately even while streaming (`:1611-1620`).
  Messages typed during compaction are held in a separate UI queue and flushed after (`interactive-mode.js:314, 3911-3990`).
- Extensions can enqueue too: `pi.sendUserMessage(..., {deliverAs:"steer"|"followUp"})`, `pi.sendMessage(...,
  {deliverAs:"steer"|"followUp"|"nextTurn", triggerTurn})` (`CA/core/extensions/types.d.ts:1258-1272`).
- Run lifecycle gotcha: `agent_end` listeners are awaited and are part of the run; the agent is "idle" only after they
  settle; pi added `agent_before_settle` / `agent_settled` events to deal with work queued from `agent_end` handlers
  (`CA/docs/extensions.md:62-68`, `agent-session.js:1536-1560`).

---

## 3. Extension API (`CA/core/extensions/`, `CA/docs/extensions.md`)

### Loading

- An extension is a TS/JS module with a **default-exported factory** `(pi: ExtensionAPI) => void | Promise<void>`
  (`CA/core/extensions/types.d.ts:1518`; `CA/docs/extensions.md:15-30`). Compiled with **jiti** at runtime
  (`extensions/loader.js:461-490`), in-process, full OS permissions (`extensions.md:5`).
- Discovery order (`loader.js:663-700`): `<cwd>/.pi/extensions/` → `~/.pi/agent/extensions/` → explicit paths/`-e`/
  settings/packages. Directory entries: `package.json` `"pi".extensions` or `index.ts|js` (`loader.js:586-640`).
  Distribution via "pi packages" (npm/git) installing extensions+skills+prompts+themes (`CA/docs/packages.md`,
  `CA/core/package-manager.js`, 2.2k lines).
- The factory runs with a *transactional* API: `load.commit()` on success, `load.discard()` on throw
  (`loader.js:524-541`). Async factories are awaited before startup. Reload tears down and rebuilds the runtime.
- Project extensions are gated by a **project-trust** decision resolved first (`project_trust` event, `CA/docs/how-pi-works.md:47-49`).
- Inline "builtin" extensions (MCP, codemode, tool-search, llama) ship in `CA/extensions/` and are `replaceable`
  (`types.d.ts` `InlineExtension`). **The 8 core tools (read, bash, edit, write, grep, find, ls, powershell) are NOT
  extensions**: they are hard-wired factories in `CA/core/tools/index.js:10-80` and wrapped by
  built by `createAllToolDefinitions(cwd, …)` in `AgentSession._buildRuntime` (`agent-session.js:2933-2945`; overridable via `_baseToolsOverride`); default active set is read/bash/edit/write (`:2959-2961`).

### Events / hooks (`CA/core/extensions/types.d.ts:1187-1227`)

~38 events. Groups:
- Startup/resources: `project_trust`, `resources_discover`, `session_start`, `session_shutdown`, `session_info_changed`.
- Session ops: `session_before_switch|fork|compact|tree` (cancellable), `session_compact`, `session_compact_failed`, `session_tree`.
- Request pipeline: `context`, `context_with_system`, `before_provider_request`, `before_provider_headers`,
  `after_provider_response`, `provider_stream_event`, `cache_warming_decision`.
- Run lifecycle: `input` (transform/handle raw input), `before_agent_start` (inject message / modify prompt sections),
  `agent_start`, `agent_end`, `agent_before_settle` (can request one continuation), `agent_settled`, `turn_start`,
  `turn_end` (can append entries and `continue`), `message_start|update|end` (`message_end` may replace the
  message), `tool_execution_*`.
- Tools: `tool_call` (mutate input / `{block}`), `tool_result` (chained transforms), `user_bash`.
- Misc: `model_select`, `thinking_level_select`, `ui_prompt_start|end`, `mcp_servers_change`.

Dispatch semantics (`extensions/runner.js`): handlers run **sequentially in extension load order**; handler errors
are caught and reported without aborting (`runner.js:813-840`), **except** `tool_call`, where a throw blocks the
tool as fail-safe (`runner.js:957-972`, `CA/docs/extensions.md:263`). First `{block:true}` short-circuits.
Hook results are event-specific; there is no generic "middleware chain" type.

### Tool registration (`CA/core/extensions/types.d.ts:453-519`)

`pi.registerTool(ToolDefinition)`: `name`, `label`, `description`, `promptSnippet`, `promptGuidelines` (these feed the
system prompt), TypeBox `parameters`, optional `outputSchema`/`structuredContent`, `executionMode`,
`execute(id, params, signal, onUpdate, ctx)`, plus rendering `renderCall`/`renderResult` that return TUI `Component`s,
and a heavy loadout system (`exposure: direct|model-only|codemode|deferred|hidden`, `namespace`, `reachesTools`,
`prepareLoadout`, MCP-style `annotations`) (`extensions.md:153-183`). Tools cannot be unregistered, only hidden
(`extensions.md:161`). Active-tool selection via `pi.setActiveTools()`; changes are announced to the model by a
`system` message with `toolsAdded/toolsRemoved` (`agent-loop.js:219-255`).

### Commands, shortcuts, flags

`registerCommand(name, {description, handler(args, ctx)})`, `registerShortcut(keyId, …)`, `registerFlag(name, …)`
(`CA/core/extensions/types.d.ts:1230-1257`). Command handlers get an extended `ExtensionCommandContext` with `waitForIdle`, `reload`,
`newSession`, tree navigation; calling those from event handlers can deadlock so they are command-only
(`extensions.md:217-218`).

### UI API (`ExtensionUIContext`, `CA/core/extensions/types.d.ts:72-196`)

- Dialogs: `select`, `confirm`, `input`, `editor` (promises, optional timeout/signal).
- Non-blocking: `notify`, `setStatus(key,text)`, `setWidget(key, string[] | componentFactory, {placement})`,
  `setTitle`, `setWorkingMessage/Indicator`, `setHiddenThinkingLabel`.
- Deep TUI hooks: `custom(factory)` (own component with focus/overlay), `setFooter`, `setHeader`, `setEditorComponent`,
  `addAutocompleteProvider`, `onTerminalInput`, theme get/set, `pasteToEditor/getEditorText`.
- Renderers: `registerMessageRenderer(customType)`, `registerEntryRenderer`, `registerToolRenderer(resolver)`,
  `registerMarkdownTransformer`.
- **Portability finding**: only dialogs + `notify/setStatus/setWidget(string[])/setTitle/setEditorText` survive the
  RPC boundary; `custom()`, footer/header/editor components, renderers return `undefined`/no-op there
  (`CA/docs/rpc-extension-ui.md:13-30`). I.e. pi already has a de-facto "serializable UI subset"; everything else
  assumes the extension shares the JS heap with the TUI (components are plain objects with `render(width)`).
- Mode guard: `ctx.mode: "tui"|"rpc"|"json"|"print"` and `ctx.hasUI` (`extensions.md:245-254`).

### Provider registration

`pi.registerProvider(provider: Provider)` (native) or `registerProvider(name, ProviderConfig)` (legacy: `baseUrl`,
`apiKey` with `$ENV`/`!cmd` resolution, `api` name, `models[]`, `streamSimple`, `headers`, `oauth`, `refreshModels`),
`unregisterProvider`, `registerVirtualModel` (router that picks a physical model per request)
(`CA/core/extensions/types.d.ts:1358-1402`; `CA/docs/custom-provider.md`). Registered providers are queued during load, applied after
runner binding, and effective immediately afterwards (`custom-provider.md:70`). They compose with `models.json`
overrides (`CA/core/provider-composer.js`). See §7.

### Cross-extension and state

`pi.events` bus (`CA/core/event-bus.js`); `pi.appendEntry(customType, data)` for non-context persisted state;
`pi.sendMessage` for context-bearing custom messages; state recovered from `ctx.sessionManager.getBranch()` on
`session_start` (`extensions.md:225-238`).

---

## 4. Session format and branching (`CA/core/session-manager.js`, `CA/docs/session-format.md`)

- **JSONL, append-only, one file per session**: `~/.pi/agent/sessions/--<cwd-path>--/<ts>_<uuid>.jsonl`
  (`session-format.md:8-14`). Line 1 is a header `{type:"session", version:3, id, timestamp, cwd, parentSession?}`.
  Version 3 today; v1 (linear) → v2 (tree) → v3 migrations on load (`session-format.md:22-30`, `CA/migrations.js`).
- Every entry has `{type, id (8-hex), parentId, timestamp}` – a **tree**. `leafId` is in-memory only: the "current
  branch" is whichever leaf the manager points to (`session-manager.js:815-825, 1002, 1062`). After reload the leaf is
  the last-written entry.
- Entry types: `message` (any `AgentMessage`, incl. system messages that carry the prompt sections + tool
  declarations as patches), `model_change`, `thinking_level_change`, `usage`, `compaction`, `context_edit`,
  `branch_summary`, `custom`, `custom_message`, `label`, `session_info` (`session-format.md:62-207`).
- **Branching** = move `leafId` back to an earlier entry (`branch(id)`, `session-manager.js:1161-1168`) or
  `resetLeaf()` to re-edit the first message (`:1172-1177`); next append becomes a sibling. Nothing is deleted.
  `/tree` navigates and optionally LLM-summarizes the abandoned path into a `branch_summary` entry
  (`:1180-1203`; `compaction.md:169-198`). `/fork` / `/clone` copy a branch to a new file (`createBranchedSession`,
  `:1205+`).
- Persistence: the file is not created until the first user/assistant message exists (`_hasConversation`,
  `:788-793`), then every entry is a single `appendFileSync` (`_persist`, `:794-813`). No locking, no fsync, no
  index; resume reads the whole file (`_loadEntries`, `_buildIndex` `:717-752`).
- Context rebuild (`buildSessionContext`/`buildSessionProjection`, `session-format.md:224-248`): walk leaf→root,
  honour the *latest* compaction on the path (summary + entries from `firstKeptEntryId`), apply the latest
  `context_edit` per target, convert special entries to messages.
- `context_edit` (append-only "omit/replace this entry in future context") is how pi implements retry-omission and
  overflow recovery without rewriting history (`session-format.md:139-147`, `agent-session.js:3079-3080`).
- Stored but not part of the message tree for the model: `custom`, `usage`, `label`, `session_info`.

Relevance to amend-and-truncate: pi never destroys history; "edit an earlier message" is branch + new sibling, and
a lot of machinery (`parentId` walk, `leafId`, `branch_summary`, `context_edit`, `fromId`, multi-root, `label`,
branch-sensitive extension state recovery) exists only to support the tree.

---

## 5. Skills and context files

### Context files (`AGENTS.md`)

- Candidate filenames per directory, first hit wins: `AGENTS.override.md`, `AGENTS.md`, `AGENTS.MD`, `CLAUDE.md`,
  `CLAUDE.MD` (`CA/core/resource-loader.js:115-117`).
- `loadProjectContextFiles` (`resource-loader.js:165-195`): global `~/.pi/agent/` file first, then walk from `cwd` **up to
  the filesystem root**, collecting one file per directory, outermost-first order; dedup by path; skips a nested
  git worktree's duplicate of the main repo's file (`findShadowedContextFile`, `:145-163`).
- **Injection**: placed in the **system prompt**, as section `project_context`:
  `Project-specific instructions and guidelines:` + one `<project_instructions path="…">…</project_instructions>` per
  file (`CA/core/system-prompt.js:25-30, 99-100`). Override/extend the base prompt with `.pi/SYSTEM.md` /
  `APPEND_SYSTEM.md` (project then global; `resource-loader.js:945-960`). Disabled by `noContextFiles`.
- Extension hook `agentsFilesOverride` / `resources_discover` can change the set (`resource-loader.js:473`).

### Skills

- Format = Agent Skills spec: directory with `SKILL.md`, YAML frontmatter `name`, `description` (≤1024), optional
  `license`, `compatibility`, `metadata`, `allowed-tools`, `disable-model-invocation` (`CA/docs/skills.md:67-85`;
  validation `CA/core/skills.js:9-90`, `loadSkillFromFile` `:215-275`).
- Discovery (`skills.js:120-215`, `package-manager.js:2010-2065`): `~/.pi/agent/skills/`, `<cwd>/.pi/skills/`,
  `~/.agents/skills/`, and `.agents/skills/` in cwd and ancestors (stopping at repo root), plus settings/package paths.
  Recursion rule: if a directory contains `SKILL.md`, stop (take it, do not recurse); otherwise recurse into
  subdirectories (skipping dotdirs and `node_modules`), honouring `.gitignore`/`.ignore`/`.fdignore`
  (`skills.js:12, 120-215`). Bare root-level `*.md` with a description are also accepted (non-portable).
  Name collision: first wins + warning (`skills.js:316-345`); name falls back to directory name.
- **Injection**: only name/description/path go into the system prompt as an XML `<available_skills>` block in section
  `skills` (`skills.js:278-303`, `system-prompt.js:101-109`), with an instruction to load the file with the `read`
  tool (or `bash`) when the task matches. Skills with `disable-model-invocation` are excluded
  (`skills.js:279`). The prompt only includes skills if a read tool (`read`/`bash`) is active
  (`system-prompt.js:102-109`) – **skills depend on the file-read tool**.
- Explicit invocation: `/skill:name args` is expanded in `prompt()` into
  `<skill name=… location=…>References are relative to <dir>.\n\n<body without frontmatter></skill>\n\nargs`
  (`agent-session.js:1697-1721`).
- Prompt templates (`/name args` from `.pi/prompts/*.md`) are a separate feature (`core/prompt-templates.js`).

---

## 6. Compaction (`CA/core/compaction/compaction.js`, `CA/docs/compaction.md`)

- **Trigger**: `contextTokens > contextWindow - reserveTokens` (`compaction.js:173-177`; defaults `reserveTokens`
  16384, `keepRecentTokens` 20000, `:53-57`). Context size = last assistant `usage` when valid, else a **chars/4**
  estimate (`estimateTokens`, `:201-260`).
- **Where it is checked** (`compaction.md:37`, `agent-session.js:2340-2440, 536-545`):
  (a) before a new user prompt; (b) **between turns inside a run**, in `prepareNextTurn`, after tool results are
  appended and before the next request (steering is then re-polled); (c) after a run for overflow recovery. Skipped
  if the batch terminated the run. Manual `/compact [instructions]`.
- **Overflow recovery**: provider context-overflow error (`AI/utils/overflow.js`) or recoverable `length` stop →
  omit failed attempt via `context_edit`, compact, retry **once** as a fresh run (`compaction.md:85-98`).
- **Mechanism**: `prepareCompaction` finds a cut point walking back until `keepRecentTokens` are retained; valid cuts
  are user/assistant/bash/custom messages, never tool results (`findCutPoint` `:334`, `compaction.md:128-136`). Messages
  before the cut are serialized and summarized by an LLM call with a fixed Markdown template (Goal / Constraints /
  Progress / Key Decisions / Next Steps / Critical Context, `:379+`), passing the previous summary for iterative
  update, plus a second "turn prefix" summary when one user-turn exceeds the budget (`compaction.md:100-127`). File
  read/modified lists are accumulated in `details` (`:16-38`).
- **Result**: a `compaction` entry `{summary, firstKeptEntryId, tokensBefore, usage, details, systemMessage}` is
  appended; history is not deleted; context rebuild substitutes summary + kept tail (`session-format.md:123-137`).
- **Pluggability**: already extensible – `session_before_compact` can cancel or return its own
  `{summary, firstKeptEntryId, tokensBefore, details}` (`agent-session.js:2513-2535`), and `turn_end` /
  `agent_before_settle` handlers can append `compaction` entries (`agent-session.js:579-640`). The *policy*
  (threshold, when to check, retry-after-overflow) remains hard-wired in `AgentSession`.
- Summarization requests use the same retry policy and disable prompt-cache writes (`compaction.md:23`).

---

## 7. Provider abstraction (`AI/`)

### Model of a provider

- `Model` = `{id, name, api, provider, baseUrl, input[], cost, contextWindow, maxTokens, reasoning,
  thinkingLevelMap, compat, promptCache, inputLimits, headers, samplingParams}` (`AI/types.d.ts:632-660`).
  The generated catalog is `AI/models.generated.js` + `AI/providers/*.models.js`, ~45 `KnownProvider`s
  (`AI/types.d.ts:25`).
- **Two axes**: `api` (wire protocol: `anthropic-messages`, `openai-completions`, `openai-responses`,
  `azure-openai-responses`, `openai-codex-responses`, `google-generative-ai`, `google-vertex`, `mistral-conversations`,
  `bedrock-converse-stream`, `pi-messages`; `AI/types.d.ts:20`) and `provider` (a named catalog + auth + base URL on top
  of an api). `createProvider({id,name,baseUrl,auth:{apiKey,oauth},models,api})` (`AI/providers/anthropic.js:51-78`).
  Lots of providers are only a base URL + `compat` flags over `openai-completions`. `Api` is open (`string & {}`) so
  plugins can add protocols.
- Stream contract (`ProviderStreams`, `AI/types.d.ts:192`): `stream()` / `streamSimple(model, context, options)` returning
  an `AssistantMessageEventStream` (async-iterable `EventStream` with `.result()`, `AI/utils/event-stream.js`).
  `streamSimple` is the portable one (`reasoning: ThinkingLevel`, `toolChoice`, `thinkingBudgets`).
  Instrumentation hooks every adapter must call: `onPayload`, `onResponse`, `onProviderStreamEvent`
  (`custom-provider.md:139-146`).
- Input is a normalized `TranscriptContext` whose *system prompt and tool declarations live in `system`-role
  messages* (`toolsAdded`/`toolsRemoved` deltas, `sections` patches), not in `context.systemPrompt/tools`
  (`AI/types.d.ts:335,544`; `CORE/types.d.ts:8-9`; `custom-provider.md:124`). Adapters replay them; those that cannot
  represent mid-conversation system messages call `collapseSystemMessages`. This is pi 1.x's cache-friendly
  design (append prompt deltas rather than rewriting the prefix).
- Cross-provider replay: `AI/api/transform-messages.js` normalizes tool-call IDs (OpenAI Responses IDs are 450+ chars;
  Anthropic requires `^[a-zA-Z0-9_-]{1,64}$`), downgrades images for non-vision models, and handles thinking blocks
  from other models.

### Streaming event model (`AI/types.d.ts:564-615`)

`start{partial}` → per content block `text_start|delta|end`, `thinking_start|delta|end`, `toolcall_start|delta|end`
(each with `contentIndex` and the running `partial: AssistantMessage`) → exactly one `done{reason: stop|length|
toolUse|deferred, message}` **or** `error{reason: aborted|error, error: AssistantMessage}`. Rules for adapters:
`custom-provider.md:126-137` (balanced events, valid parsed tool args by `toolcall_end`, one terminal event, abort →
`aborted`).

- **Content blocks**: `TextContent{text,textSignature}`, `ThinkingContent{thinking,thinkingSignature,redacted}`,
  `ToolCall{id,name,arguments,thoughtSignature,namespace}`, `ImageContent` (`AI/types.d.ts:246-290`). Signatures are
  opaque provider replay data.
- **Tool-call streaming**: partial JSON is accumulated and parsed best-effort on each delta with a repairing parser
  (`AI/utils/json-parse.js`, used at `AI/api/anthropic-messages.js:583-588, 628`).
- `AssistantMessage` records `api, provider, model, usage{input,output,cacheRead,cacheWrite,reasoning,cost},
  stopReason (pending|stop|length|toolUse|error|aborted|deferred), errorMessage, thinkingLevel, responseId, diagnostics`.
  Cost is computed by pi from catalog rates.
- **Thinking**: abstract `ThinkingLevel = off|minimal|low|medium|high|xhigh|max` (`CORE/types.d.ts:300`); per-model
  `thinkingLevelMap` maps/disables levels; adapters translate to budget tokens or adaptive "effort"
  (`anthropic-messages.js:725-760, 974-1000`), clamped by `clampThinkingLevel`. Thinking with signatures (and
  `redacted_thinking`) is stored in the assistant message and replayed (`:530, 597, 1139-1142`).
- Extras beyond chat: image-generation models, "classifier" models, deferred (batch) responses with `DeferredHandle`,
  `websocket` transports, prompt-cache warming (`types.d.ts` `ProviderImages`, `ProviderClassifier`, `deferred`).

### Auth / OAuth (`AI/auth/types.d.ts`, `AI/auth/oauth/*`)

- A provider declares `auth: {apiKey?: ApiKeyAuth, oauth?: OAuthAuth}`. `ApiKeyAuth.resolve({ctx,credential})` tries
  stored credential → env vars (e.g. Anthropic: `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_OAUTH_TOKEN`, `ANTHROPIC_API_KEY`,
  workload identity federation, `AI/providers/anthropic.js:14-48`).
- `OAuthAuth{login(interaction), refresh(credential, signal), toAuth(credential)→{apiKey|headers|baseUrl}}`.
  Credentials `{access, refresh, expires, …}` stored by a `CredentialStore` with atomic `modify()`
  (`auth/types.d.ts`; coding-agent store at `~/.pi/agent/auth.json`, `CA/core/auth-storage.js`).
- **UI-neutral login**: `AuthInteraction.prompt({text|secret|select|manual_code})` + `notify({info|auth_url|
  device_code|progress})` — the host renders it (`auth/types.d.ts`; `custom-provider.md:87`).
- Flows present: PKCE + localhost callback server for Anthropic (`oauth/anthropic.js:11-19, 121-166`, port 53692,
  falls back to "paste the redirect URL"), GitHub Copilot and others via device code (`oauth/device-code.js`),
  OpenAI Codex/ChatGPT, Kimi, xAI, OpenRouter, etc. Short-lived tokens refreshed per request through
  `getApiKey(provider)` in the loop config (`agent-loop.js:270`, `CORE/types.d.ts:216`).
- Providers/OAuth modules are lazy-loaded (`*.lazy.js`, `AI/auth/oauth/load.js`) to keep startup cheap.

---

## 8. Other things pi does that influence velox's shape

- **Modes** share one `AgentSession`: interactive (5,963-line `interactive-mode.js`), print (145 lines), JSON event
  stream, RPC over JSONL stdin/stdout (`CA/modes/*`, `CA/docs/rpc.md`, `json.md`), and an SDK (`CA/core/sdk.js`,
  `CA/docs/sdk.md`). The event stream + JSONL RPC give a ready-made out-of-process protocol shape.
- **TUI** (`TUI/`, README): differential line rendering, CSI 2026 synchronized output, bracketed paste, Kitty/iTerm
  images, component interface `render(width): string[]`, overlays, main-screen and alt-screen renderers.
- **Settings** merge global+project JSON; **project trust** gates project resources (`trust-manager.js`).
- Bloat indicators in 1.2.0 (not minimalism): virtual models, codemode, tool-search, cache warmer, MCP, classifiers,
  image models, bug-report upload, telemetry, share, Windows PowerShell tool, `agent_before_settle`, `context_with_system`, …

---

## Implications for velox

Velox decisions: microkernel core; everything (providers, basic tools) a plugin; linear sessions with amend-and-truncate;
steering after next tool call or thinking chain; skills + AGENTS.md compatible.

### Keep

1. **Stateless loop + stateful wrapper split, event stream, `AgentMessage` ≠ LLM `Message` with a single
   `convert_to_llm` seam** (`agent-loop.js`, `types.d.ts:186`). It is small (~700 lines) and is exactly the kernel.
   Transliterating `runLoop` to async Rust with a `Stream<Event>` is straightforward.
2. **Tool pipeline**: prepare args → validate → `before_tool_call` (block) → execute with `AbortSignal`/cancellation
   token + progress callback → `after_tool_call` (rewrite); tool/hook failures always become error tool results, never
   propagate. Per-tool `sequential` opt-out and `terminate` hint are cheap and valuable.
3. **Provider error contract**: stream functions never fail out-of-band; errors are terminal events with a final
   message. Keep, but with a **typed error kind** (overloaded/rate-limited/auth/context-overflow/fatal + optional
   `retry_after`) instead of pi's regex on message text (`retry.js:189`).
4. **Stream event shape** (`start`, block `*_start/_delta/_end` with `contentIndex`, one terminal `done|error`, running
   `partial`) and content blocks incl. opaque thinking signatures/redacted thinking and streaming partial-JSON
   tool args. Keep thinking-level abstraction + per-model level map.
5. **Extension dispatch semantics**: ordered handlers, error isolation, but `tool_call`-handler failure ⇒ block
   (fail-safe). Keep the event names where they apply (`input`, `before_agent_start`, `context`, `tool_call`,
   `tool_result`, `message_end`, `turn_end`, `session_before_compact`) for pi-user familiarity.
6. **Skills & context files exactly as pi does** (cheap, well specified): `SKILL.md` discovery incl. `.agents/skills`,
   `.gitignore` handling, frontmatter validation, `<available_skills>` XML block (name/description/location),
   `/skill:name` expansion; `AGENTS.override.md > AGENTS.md > CLAUDE.md`, global-then-ancestors order, injected as
   `<project_instructions path=…>`. Note the dependency: skills need *some* file-read capability; since basic tools are
   plugins, the skills hint must be generated against "whatever tool declares it can read files" (cf.
   `system-prompt.js:102-109`, which hard-codes names `read`/`bash`).
7. **Compaction ideas**: threshold `ctx > window - reserve`, cut points never at tool results, iterative summary, keep
   recent N tokens, file-ops in details, one compact-and-retry on overflow, and checking *between turns inside a run*
   (`prepareNextTurn`) not just between prompts. Implement it as a plugin on a small core hook (`before_next_request`
   or `context`) as pi's `session_before_compact` already approximates.
8. **Provider = {api protocol, catalog+auth+baseUrl}** two-axis split, with `compat` flags so many OpenAI-compatible
   providers are data, not code. UI-neutral auth interaction (`prompt` + `notify`) and `modify`-style atomic
   credential store are the right OAuth abstraction for a plugin boundary. Keep refresh-per-request (`getApiKey`).
9. **Append-only JSONL for persistence** (one line per entry, append on each event, create file lazily on the first
   user message) – simple and crash-tolerant.
10. **One session core, many modes** (interactive/print/json/rpc) and a serializable UI subset (dialogs, notify,
    status, simple widget) — see below.

### Change

1. **Steering granularity.** pi only polls steering after the *whole* assistant message's tool batch
   (`agent-loop.js:186`) and never mid-stream; there is no "thinking chain" boundary at all. Velox needs: (a) poll
   after *each* tool call → this means either sequential execution (default) or, for parallel batches, define
   "next boundary" = first completion and mark not-yet-started calls as skipped with a synthetic result; (b) a
   thinking-chain boundary requires interrupting or segmenting the provider stream at `thinking_end`, which implies
   the partial assistant message (thinking + signature, no text yet) must be replayable. Provider-dependent
   (Anthropic needs the signature). The steering design has to settle this; it is the biggest functional departure
   from pi.
2. **Sessions: linear, no `parentId`.** Entries become a plain sequence. Amend = truncate the file after entry *k*
   (rewrite/`ftruncate` + append the edited user message; or write a tombstone/epoch marker if crash-safety demands
   append-only). This removes `leafId`, `branch`, `resetLeaf`, `branch_summary`, `createBranchedSession`, `/tree`,
   `label`, multi-root, and branch-sensitive state recovery. Keep the *typed entry* idea (`message`, `compaction`,
   `model_change`, `usage`, plugin `custom`) and `custom_message` vs `custom` (context-bearing vs not).
   Replace `context_edit` (needed only because history is immutable) with truncation; retry-omission simply drops the failed assistant message.
   Decide explicitly whether to keep pi's v3 file layout for import compatibility (flattening the active branch is
   trivial).
3. **Compaction on a linear log**: replace `firstKeptEntryId` + rebuild-by-walk with either an in-place
   `compaction` entry (summary + index of first kept) or physically rewriting the prefix. Amend-and-truncate across a
   compaction boundary needs a rule (truncating below a compaction entry must restore pre-compaction messages, so if
   those are physically dropped, amend can only target messages after the last compaction).
4. **Plugin boundary is a Rust problem, not a JS one.** pi's extension API assumes a shared JS heap: `ctx.ui.custom`
   takes a component factory, renderers return `Component`s, handlers mutate event objects by reference, tools are
   closures. None of this crosses a WASM/process/dylib boundary. Take the RPC subset (`rpc-extension-ui.md`) as the
   baseline UI API (dialogs, notify, status, widget-as-lines, set-editor-text) and add a *declarative* render
   description for tool call/result and custom messages (styled text blocks), rather than free-form components.
   Plugin API must be versioned data types, not "whatever TS types are".
5. **Provider registration should be one mechanism.** pi has two (native `Provider` vs legacy `ProviderConfig`), plus
   `models.json`, `registerVirtualModel`, built-in catalogs in the core package. In velox every provider (incl.
   Anthropic) is a plugin implementing `{models(), auth, stream()}`; shared wire-protocol code (e.g. OpenAI-compat,
   Anthropic-messages) can be a library plugin other provider plugins depend on, mirroring pi's "delegate to a built-in
   API implementation" (`custom-provider.md:110-118`). The model catalog lives with the provider plugin, not the core.
6. **System prompt assembly**: keep pi's named, ordered, individually replaceable *sections* (`preamble`, `tools`,
   `rules`, `project_context`, `skills`, `cwd`, … `system-prompt.js:68-121`) so plugins contribute `prompt_snippet` /
   `guidelines` per tool and sections; but build the prompt in the core from plugin contributions (no hard-coded
   "read/bash/edit/write" mention, no pi-docs section). Consider whether the `system`-message-delta transcript
   (`toolsAdded`/`sections` patches) is worth it: it exists for prompt-cache stability, and costs every provider
   adapter the burden of `collapseSystemMessages`. Start with a plain system prompt string + stable ordering; add
   deltas only if cache-miss measurements justify.
7. **Retry/queue policy** moves out of the 3.6k-line `AgentSession` into small, explicit core hooks: structured
   retry (backoff + abort-aware) in core or a default plugin, with provider-adapter retry reduced to honouring
   `retry-after` and surfacing long waits.
8. **Follow-up queue**: glossary only defines steering. pi's second queue (Alt+Enter, delivered when the agent
   would stop) is cheap; decide explicitly whether it is in scope (could be a core feature or a plugin using
   a "send message when idle" API).

### Drop

1. `AgentSession`-style god object with chained monkey-patched hooks (`previousFinishTurn`, `previousTransformContext`,
   `agent-session.js:523-545, 1331-1360`). Hook points should be a small fixed set in the kernel, composed by the
   plugin host, not wrapped by each feature. Pi's overlapping hooks `transformContext`, `prepareRequest`,
   `prepareNextTurn`, `finishTurn`, `context`, `context_with_system`, `turn_end`, `agent_before_settle`,
   `agent_settled` are heavily redundant: velox needs roughly `input`, `before_run`, `before_request` (the one
   place to change context/model/thinking, incl. compaction), `before_tool_call`, `after_tool_call`, `turn_end`,
   `run_end`, plus session/lifecycle events.
2. Tree machinery listed above; `/fork`/`/clone`/`/tree`; `branch_summary`; `context_edit`; `labels`.
3. Tool loadout system: `exposure` modes, `namespace`, `reachesTools`, `prepareLoadout`, hidden declarations,
   codemode, tool_search (`extensions.md:153-183`). MCP/codemode/tool-search can come back later as plugins; keep only
   `active tools` + `executionMode`.
4. Trio of non-chat model types (image, classifier), virtual models, deferred responses, websocket transports,
   prompt-cache warming, telemetry package — out of scope for the core.
5. `jiti`-based dynamic TS loading and the pi package manager (npm/git installs of mixed resources) — replaced
   by velox's own plugin distribution (a separate decision), though **trust gating before loading project
   resources** (`project_trust`) is worth keeping.
6. Hard-wired built-in tools in the core (`CA/core/tools/*`) — velox already decided they are plugins. Reuse their
   *designs*: truncation helper (50KB/2000 lines, `tools/truncate.js`), `withFileMutationQueue`, pluggable
   `operations` (fs/exec abstractions for remote execution, `createReadToolDefinition(cwd,{operations})`),
   `renderCall`/`renderResult` split, `promptSnippet`/`promptGuidelines`.

### Open questions

- Steering mid-stream (thinking-chain boundary): cut the stream or wait for `thinking_end` while continuing to
  stream? How is the partial assistant message persisted/replayed per provider?
- Plugin ABI (WASM component / subprocess + JSON-RPC / dylib): determines how closures like tool `execute`,
  event handlers that mutate events, and UI renderers are expressed. pi's RPC protocol + `pi-protocol` package (CBOR,
  framing, 0.84.3) hint at the direction pi itself is moving (client/server split).
- Amend vs compaction/summary interaction, and whether amend must also roll back on-disk side effects (it
  cannot; pi doesn't either).
- Parallel tool execution default vs steering semantics (see Change 1).
