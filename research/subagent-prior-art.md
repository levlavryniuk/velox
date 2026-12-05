# How other coding agents do subagents

**Scope and freshness.** Written for [Research prior art for subagents](https://github.com/levlavryniuk/velox/issues/207), while designing velox's scout and reviewer subagents. Checked on 2026-12-01 against primary sources only: vendor docs, and the source or shipped artifact of each tool. Docs for these products change often, so each section names the version or commit it read. Where a primary source did not say something, the cell says "not found" rather than guessing. A sentence marked *inference* is my reading, not the source's claim.

## Short answer

- **Isolation.** Every tool gives the child a fresh context window and returns only its final message. Only pi's example isolates with a child **process**. The rest run the child inside the same process with its own message history; OpenCode, Amp and Codex keep it as a child session or thread, and Claude Code keeps a transcript file.
- **Tool contract.** Two shapes. One generic tool with an agent-type argument: Claude Code `Agent`, OpenCode `task`, pi `subagent`, Codex `spawn_agent` (plus wait, send, close). One tool per agent: Gemini CLI (each subagent *is* a tool of its name) and Amp's `finder`, `oracle`, `librarian` plugins. Only Codex splits start from wait; the others block the call by default, and Claude Code and OpenCode can also run in the background.
- **Definition format.** Markdown with YAML frontmatter and the prompt as the body is the common one (pi, Claude Code, OpenCode, Gemini CLI). Codex uses TOML. Amp uses code. The description is what the parent model reads to choose; Claude Code warns above 15,000 tokens of descriptions.
- **Read-only** is a tool allowlist or permission rule in every tool except pi's example, which says in the reviewer prompt: "Assume tool permissions are not perfectly enforceable; keep all bash usage strictly read-only." Codex says the same of its own: custom agent instructions "don't create a separate read-only sandbox".
- **Output contracts.** Scouts are told to return citations (paths and line ranges), not prose essays. Reviewers return findings with a location and a severity or priority, and some end with a verdict. Details below, with the exact prompts.
- **Cost and budgets.** Child usage is usually separate from the parent's display. Defaults to the parent's model unless the definition names one. Limits: Gemini CLI has `max_turns` (30 default) and `timeout_mins` (10 default); Claude Code and OpenCode have a per-agent turn cap; Gemini CLI gives one recovery turn when a limit hits; Claude Code returns output marked partial.

## 1. pi (example extension, pi-coding-agent 1.5.2)

Source: `~/.bun/install/cache/@earendil-works/pi-coding-agent@1.5.2@@@1/examples/extensions/subagent/` (`index.ts`, `agents.ts`, `agents/*.md`, `README.md`).

- **Isolation.** One `pi` process per call. Arguments built in `runSingleAgent` (`index.ts`): `--mode json -p --no-session`, `--model`, `--thinking` (only when the agent does not set a model), `--tools a,b`, `--append-system-prompt <tmpfile>`, then `Task: <task>` as the prompt. The child inherits the working directory (or a per-task `cwd`), credentials and config through the normal pi startup. `getPiInvocation` re-launches the same script or binary, falling back to `pi` on `PATH`.
- **Structured stream.** The parent reads the child's JSON-lines stdout and keeps `message_end` events for user, assistant and tool-result messages; it sums `usage` (turns, input, output, cache, cost) per assistant message and records `stopReason` and `errorMessage`.
- **Tool contract.** One tool, `subagent`, three modes in one schema: single `{agent, task, cwd?}`, parallel `{tasks: [...]}` (max 8, 4 concurrent), chain `{chain: [...]}` with a `{previous}` placeholder. Also `agentScope` (`user` default, `project`, `both`) and `confirmProjectAgents`. The tool description does not list the agents; an unknown or missing agent returns "Invalid parameters... Available agents: ...".
- **Result.** Single mode returns the last assistant message's first text part (`getFinalOutput` returns the first text block), truncated to 50 KB / 2,000 lines with "Full output preserved in tool details"; failures return `Agent <stopReason|status>: <stderr, error, signal and last output>`; parallel mode gives each task its own 50 KB budget. The tool's `details` carry every child message and the per-task usage.
- **Definition.** `agents/*.md`: frontmatter `name`, `description`, `tools` (comma list), `model`; body is the prompt. User agents from `~/.pi/agent/agents`; project agents from the nearest `.pi/agents` only with explicit scope, and an interactive confirm because "Project-local agents are repo-controlled prompts". When `model` is omitted the child inherits the dispatching session's model and thinking level.
- **Abort and failure.** `SIGTERM`, then `SIGKILL` after 5 s; exit code or signal and spawn errors become failed results; a `stopReason` of `aborted` or `error` marks the result.
- **Display.** Streams updates while running: status icon, the last 5-10 tool calls and text, then usage line `3 turns ↑in ↓out R W $cost ctx:n model`; Ctrl+O expands. No transcript beyond the tool `details`.
- **Cost.** README, Limitations: "Child usage is displayed in tool details but is not added to the calling session's usage totals."

### pi's scout (`agents/scout.md`: haiku, tools `read, grep, find, ls, bash`)

Prompt, in substance: "Quickly investigate a codebase and return structured findings that another agent can use without re-reading everything. Your output will be passed to an agent who has NOT seen the files you explored." Thoroughness quick/medium/thorough inferred from the task. Strategy: grep/find, read key sections not whole files, note types and dependencies. **Output contract:** `## Files Retrieved` (path with exact line ranges and a description), `## Key Code` (the actual types and functions in code blocks), `## Architecture` (how the pieces connect), `## Start Here` (which file first and why).

### pi's reviewer (`agents/reviewer.md`: sonnet, tools `read, grep, find, ls, bash`)

"Bash is for read-only commands only: `git diff`, `git log`, `git show`. Do NOT modify files or run builds. Assume tool permissions are not perfectly enforceable..." Strategy: run `git diff`, read modified files, check bugs, security, smells. **Output contract:** `## Files Reviewed` (path and lines), `## Critical (must fix)`, `## Warnings (should fix)`, `## Suggestions (consider)` (each `file:line - issue`), `## Summary` in 2-3 sentences. "Be specific with file paths and line numbers." No explicit verdict.

## 2. Claude Code (docs checked 2026-12-01; local binary 2.1.309)

Sources: `code.claude.com/docs/en/sub-agents`, `.../tools-reference`, `.../agent-sdk/subagents`, `.../agent-sdk/typescript` (Agent tool types), `.../costs`; the Explore prompt is read from the shipped binary (`strings` of `/opt/claude-code/bin/claude`).

- **Isolation.** In-process loop, own context window; "It doesn't see your conversation history, the skills you've already invoked, or the files Claude has already read." Inherits the tools and MCP tools of the parent (minus `AskUserQuestion`, `EnterPlanMode`, and `Agent` at the depth limit), extended-thinking config of the parent, and `CLAUDE.md`/`AGENTS.md` files (not for Explore, Plan), plus a git-status snapshot. System prompt is the agent's own prompt plus environment details, "not the Claude Code system prompt". `omitClaudeMd` drops the memory files.
- **Tool contract.** One generic tool `Agent` (formerly `Task`). Input: `description` (3-5 words), `prompt`, `subagent_type`, `model` (alias), `effort`, `run_in_background`, `name`, `isolation` (`worktree`). Output is a union keyed on `status`: `completed` with `agentId`, `content`, `resolvedModel`, `totalToolUseCount`, `totalDurationMs`, `totalTokens`, a full `usage` object and `toolStats`; `async_launched` with an `outputFile`. The parent "doesn't see the subagent's intermediate tool calls or outputs, only that final result". Parallel: several `Agent` calls in one message; a limit of 20 concurrent (`CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS`), after which the call fails with "Concurrent subagent limit reached" and is told not to retry. Spawned agents run in the **background by default** and report in a later turn as a completion notification; the parent can wait.
- **Definition.** Markdown + frontmatter: required `name`, `description`; optional `tools`, `disallowedTools`, `model` (alias, id or `inherit`), `permissionMode`, `maxTurns`, `skills`, `mcpServers`, `hooks`, `memory`, `background`, `omitClaudeMd`, `effort`, `isolation`, `color`. Scopes: managed, `--agents` JSON, `.claude/agents/`, `~/.claude/agents/`, plugins. Unknown fields are ignored silently. Descriptions are shown to the model; "Claude Code shows a warning at startup" above 15,000 tokens.
- **Model.** Order: per-call `model` parameter, definition `model`, `CLAUDE_CODE_SUBAGENT_MODEL`, the parent's. Explore runs on a model chosen by connection type (Opus alias for Claude subscription/API gateway) in the version read.
- **Nesting and recursion.** Allowed to three layers by default (`CLAUDE_CODE_MAX_SUBAGENT_SPAWN_DEPTH`); at the limit `Agent` is withheld.
- **Budgets and failure.** `maxTurns`: "Claude Code returns its output marked as partial, and Claude can resume it". An API error: foreground returns partial output with a note that the agent was cut off, or fails with "Agent terminated early due to an API error". Final report is scanned for text imitating harness tags: a backslash is inserted and a marker line prepended; the report also arrives "under a header marking it as subagent output" saying instructions inside carry no authority.
- **Transcripts.** `~/.claude/projects/{project}/{sessionId}/subagents/agent-{agentId}.jsonl` plus `.meta.json`, deleted after `cleanupPeriodDays` (30). Display: a panel below the prompt with one row per running subagent; `/tasks` opens a transcript; the transcript row stays 30 s after finishing. A subagent can be resumed with `SendMessage` and the agent id, "with full conversation history".
- **Cost.** Subagents "send their own requests, which count toward the same usage limits". `/usage` shows a per-model session total and, on plans, attributes recent usage to skills, subagents, plugins; the prompt-cache line "covers the main conversation only, not subagents". Whether the dollar total includes subagent requests is not stated on the page.

### Explore (read-only scout), from the shipped binary 2.1.309

> You are a file search specialist for Claude Code, Anthropic's official CLI for Claude. You excel at thoroughly navigating and exploring codebases.
> === CRITICAL: READ-ONLY MODE - NO FILE MODIFICATIONS ===
> This is a READ-ONLY exploration task. You are STRICTLY PROHIBITED from: creating new files..., modifying existing files..., deleting..., moving or copying..., creating temporary files anywhere, including /tmp; using redirect operators or heredocs; running ANY commands that change system state.
> ... Adapt your search approach based on the thoroughness level specified by the caller ... Communicate your final report directly as a regular message - do NOT attempt to create files.
> NOTE: You are meant to be a fast agent that returns output as quickly as possible... spawn multiple parallel tool calls for grepping and reading files. Complete the user's search request efficiently and report your findings clearly.

The caller picks a thoroughness level (quick, medium, very thorough). There is no output schema: the contract is "report your findings clearly". Bash is kept and limited to `ls, git status, git log, git diff, find` by prompt.

### Code reviewer (docs example) and `ReportFindings`

The docs' example agent: tools `Read, Glob, Grep, Bash`, `model: inherit`; "Run git diff to see recent changes; focus on modified files; begin review immediately"; a checklist; "feedback organized by priority: Critical issues (must fix), Warnings (should fix), Suggestions (consider improving)". The tools reference also lists a `ReportFindings` tool: "a structured list, with a file, summary, and failure scenario per finding" and an optional `category` slug, "so Claude Code can render them instead of printing them as text".

## 3. OpenCode (v1.18.30 source; agents docs checked 2026-12-01)

Sources: `anomalyco/opencode` at tag `v1.18.30`: `packages/opencode/src/tool/task.ts`, `task.txt`, `agent/prompt/explore.txt`; `opencode.ai/docs/agents/` (the V2 docs).

- **Isolation.** A child **session** (`sessions.create({ parentID, title, agent, permission })`) in the same process, "fresh context unless you provide `task_id`". The child's permissions are derived from the parent's and the agent's, and the tool adds denies for `task` (no recursion) and `todowrite`. `subagent_depth` (default 1) is checked by walking `parentID`.
- **Tool contract.** One tool, `task`: `description`, `prompt`, `subagent_type`, optional `task_id` (to resume), `command`, and (experimental) `background`. The result is rendered as `<task id=".." state="completed"><task_result>...</task_result></task>`; the model is told "The result returned by the agent is not visible to the user" and "The agent's outputs should generally be trusted". Failure is a thrown error: `Subagent failed (task_id: <id>): <message>`; abort calls `ops.cancel(childSession)`. The agent list with its tools is injected into the tool description (`task.txt`: "Available agent types and the tools they have access to: {agents}").
- **Result = last text part.** `result.parts.findLast(part.type === "text")?.text`.
- **Model.** The agent's configured model, otherwise the parent message's model and variant.
- **Definition.** `.opencode/agents/<name>.md` or `~/.config/opencode/agents/`: `description` (shown to the model), `mode` (`primary`, `subagent`, `all`), `model` (`provider/model#variant`), `permissions` (ordered allow/ask/deny rules on `read`, `edit`, `shell`, `subagent`, ...), `steps` (max model steps), `hidden`; the body is the system prompt, which "replaces the provider's base prompt" while project instructions and skills are still added. Built-in `explore` and `general` subagents; the V2 docs say subagents "always run in the background: the parent receives a report when a child goes idle".
- **Budget.** `steps`: "On the final step, OpenCode removes tools and asks the model to summarize in text." (docs, `steps`).
- **Display and transcript.** The child is a real session, so it persists and can be opened; the task card carries `sessionId` metadata.
- **Cost.** Not found in the sources read.

### Explore prompt (`explore.txt`, whole file)

"You are a file search specialist... Return file paths as absolute paths in your final response. For clear communication, avoid using emojis. Do not create any files, or run bash commands that modify the user's system state in any way. Complete the user's search request efficiently and report your findings clearly." The `task.txt` guidance to the parent is the most reusable text: when NOT to delegate (known path, specific symbol, 2-3 files), "Launch multiple agents concurrently whenever possible", "do not duplicate that work yourself", "your prompt should contain a highly detailed task description... and you should specify exactly what information the agent should return back to you in its final and only message", "Clearly tell the agent whether you expect it to write code or just to do research".

## 4. Codex CLI (docs checked 2026-12-01; local `codex-cli 0.163.0`)

Sources: `developers.openai.com/codex/subagents`; `openai/codex`: `codex-rs/core/src/tools/handlers/multi_agents_spec.rs` (commit 566f2cb), `codex-rs/core/src/agent/role.rs` (commit 2bc8554), `codex-rs/prompts/templates/review/rubric.md`.

- **Isolation.** An agent **thread** inside the session tree, managed by the multi-agent tool handler; "Subagents inherit your current sandbox policy" and permission mode; custom agents "inherit the parent's permissions, provider, and MCP servers" and cannot override them. `fork_context: true` copies the parent history into the child.
- **Tool contract.** Not one call but a lifecycle set: `spawn_agent` (`message` or `items`, `agent_type`, `fork_context`, `model`, `reasoning_effort`; returns `agent_id` and a nickname), `wait_agent` (final statuses keyed by agent id, with a timeout; "Returns empty status when timed out"), `send_input` (queue, or `interrupt: true`), `resume_agent`, `close_agent` ("Don't keep agents open for too long if they are not needed anymore"), `list_agents`. Statuses: `pending_init`, `running`, `interrupted`, `shutdown`, `not_found`, `{completed: <final message>}`, `{errored: <text>}`. A v2 adds `task_name`, `followup_task` and a mailbox-style `wait_agent`. `max_concurrent_threads_per_session` caps parallelism.
- **Definition.** `~/.codex/agents/*.toml` or `.codex/agents/*.toml`: required `name`, `description`, `developer_instructions`; optional `model`, `model_reasoning_effort`, `skills.config`, `features.*` switches to remove capabilities. Model resolution: explicit spawn value, then `[agents]` defaults, then the parent's.
- **Built-in roles** (`role.rs`): `default`, `explorer`, `worker`. The `explorer` role description is written for the parent: "Use `explorer` for specific codebase questions. Explorers are fast and authoritative... avoid exploring the same problem that explorers have already covered. Typically, you should trust the explorer results without additional verification... spawn up multiple explorers in parallel... Reuse existing explorers for related questions." `worker`: "Explicitly assign **ownership** of the task (files / responsibility)... tell workers they are **not alone in the codebase**."
- **Read-only.** By prompt: the docs' example agents say "Stay in exploration mode. Do not edit files. Trace the real execution path, cite files and symbols"; the docs say plainly "Custom agent instructions can ask an agent to avoid edits, but they don't create a separate read-only sandbox."
- **Display.** "The app surfaces each subagent thread so you can inspect its work and the summary returned to the main chat." Cost: "subagent workflows consume more tokens than comparable single-agent runs"; no attribution mechanism described.
- **Failure and abort.** `agents.interrupt_message` (default true) records a model-visible message when an agent turn is interrupted.

### Review rubric (`review/rubric.md`), the clearest reviewer contract found

Flag a bug only if it meaningfully affects accuracy, performance, security or maintainability; is discrete and actionable; **was introduced in the change** ("pre-existing bugs should not be flagged"); the author would likely fix it; does not rely on unstated assumptions; and "it is not enough to speculate that a change may disrupt another part of the codebase... one must identify the other parts of the code that are provably affected." Comment style: one paragraph, no code longer than 3 lines, state the scenario the bug needs, matter-of-fact tone, no flattery. "Output all findings that the original author would fix... If there is no finding that a person would definitely love to see and fix, prefer outputting no findings." Priority tags `[P0]`..`[P3]` in the title. **Output schema, exactly:** `{ findings: [{ title (≤80 chars, imperative), body, confidence_score, priority 0-3, code_location: { absolute_file_path, line_range: {start, end} } }], overall_correctness: "patch is correct" | "patch is incorrect", overall_explanation: 1-3 sentences, overall_confidence_score }`. "Correct implies that existing code and tests will not break, and the patch is free of bugs and other blocking issues. Ignore non-blocking issues such as style, formatting, typos, documentation." Line ranges "as short as possible... avoid ranges longer than 5-10 lines".

## 5. Amp (docs and first-party plugin sources checked 2026-12-01)

Sources: `ampcode.com/docs/models-and-subagents`; the plugin sources `ampcode.com/@amp/plugins/{finder,oracle,librarian}.ts`.

- **Isolation and contract.** Subagents "have their own context window" and "start with the instructions and context the main agent gives them rather than the full conversation"; they "can't communicate with each other, you can't guide them directly", and "the main agent receives their final summary rather than monitoring their step-by-step work". The built-in `Task` subagent runs the thread's own model and effort with skills for four read-only roles (search code, research another repository, review a change, plan). The older `finder`, `oracle` and `librarian` are now plugins, **one tool per agent**: `amp.registerTool({ name, description, inputSchema, execute })`, `execute` runs `runSubagent`: `agent.createThread({ parentThreadID })`, `appendUserMessage`, `waitForResponse({ timeoutMs })` and returns the concatenated text blocks; `ctx.signal`'s abort calls `thread.cancel()`. Timeouts: finder 10 minutes, librarian 20.
- **Definition.** Code: `amp.createAgent({ name, model, reasoningEffort, instructions, tools: { include, exclude }, display })`. The finder gets **only a shell tool**; the librarian gets shell tools plus web search and page reading. Models are per plugin: oracle on a strong model at `xhigh`, finder on a fast one at `low`, librarian medium.
- **Follow-ups.** A Task subagent given a new task continues "with its full earlier context", and "if the subagent is still working, it receives the new task right away as extra instructions".
- **Display.** A child thread, shown as its own subagent step in the thread. Cost: not found.

### Finder (scout) prompt and contract

Tool schema: one argument, `query`. Tool description: use for "complex, multi-step search tasks... by functionality or concepts", **not** for exact paths or symbols (use `rg`); "Formulate your query as a precise engineering request"; "State explicit success criteria so the agent knows when to stop"; "Use one Finder call for one cohesive discovery question". Child prompt: "Your goal is to return a list of relevant filenames with ranges. Your goal is NOT to explore the complete codebase to construct an essay of an answer." Maximise parallel first-turn searches across different axes (strings, symbols and callers, tests, types, config, synonyms); "complete the search within 3 turns"; "Prioritize source code" over docs; be exhaustive only when the query says "all". Read-only listed as exact forbidden commands. **Output:** "Ultra concise: a very brief summary (maximum 1-2 lines) and then the relevant files as markdown links" `[path#L{start}-L{end}](file://abs#L..)`, generous ranges with 5-10 lines of buffer, "Rank by relevance" (owners of the behavior first), and "**Say what you did not find**: ... name the main terms or directories you searched, instead of silently omitting it."

### Oracle (reviewer) prompt and contract

Zero-shot: "no one can ask you follow-up questions... Make your single response complete." "Read before you advise": "Do not opine on code you have not examined." "Only your last message is returned to the main agent." Review stance: infer the intent first; review by risk; "look for the code-judo move". For current changes: inspect `git diff` first, in order: does the diff solve the intended problem, what high-risk behavior changed, is there a simpler design, smallest evidence-backed next change. Evidence discipline: "Separate evidence from judgment"; "If 'probably', 'should', or 'seems' appears in a draft finding, either verify the claim or label it as an assumption." **Output:** "Lead with the conclusion"; for reviews "clearly distinguish findings that should change or veto the current ship... from useful follow-up work... Report only the highest-impact independent blockers, normally no more than three... For each blocker, give the impact, evidence, and smallest useful fix. If nothing should block the current decision, say `No blockers` directly and briefly name the highest-risk areas you checked." An effort signal for proposed changes (S, M, L, XL). The tool description tells the parent when **not** to call it ("Routine self-review... Codebase searches (use finder)") and what to put in the task: the diff or scope, the intended behavior, the files, "what to ignore", and that the oracle "has not seen this conversation". It also advises the oracle to treat a delegated report "as a lead, not a conclusion: spot-check the ranges it cites".

### Librarian

One more shape of scout: clones other repos shallow into `/tmp/amp-librarian/<owner>__<repo>`, answers with source-backed findings and "End with a `Local clones` list naming each repository, its checked-out revision, and its clone directory, so the main agent can read or search the clone directly." "Do not write commentary messages at all... return only the final answer."

## 6. Gemini CLI (docs and source on `main`, checked 2026-12-01)

Sources: `google-gemini/gemini-cli`: `docs/core/subagents.md`, `packages/core/src/agents/codebase-investigator.ts`, `local-executor.ts`.

- **Isolation and contract.** "Subagents are exposed to the main agent as a tool of the same name"; the executor builds an isolated `ToolRegistry`, clones each tool, and skips any tool whose `kind` is `Agent` ("We do not allow agents to call other agents."). The tool input is the definition's `inputConfig` (the investigator takes `objective`). A mandatory `complete_task` tool carries the final result as schema-validated JSON (`outputConfig`); if the model stops calling tools without it, the run ends in `ERROR_NO_COMPLETE_TASK_CALL`. The user can force one with `@name` ("the CLI injects a system note that nudges the primary model").
- **Definition.** `.gemini/agents/*.md` or `~/.gemini/agents/*.md`: `name`, `description`, `kind` (`local`/`remote`), `tools` (wildcards; omitted = all parent tools), `mcpServers`, `model` (default `inherit`), `temperature`, `max_turns` (default 30), `timeout_mins` (default 10). Built-ins: `codebase_investigator`, `cli_help`, `generalist`, `browser_agent`.
- **Budgets.** In `local-executor.ts`: a `DeadlineTimer` that **pauses while waiting for user confirmation**; on `TIMEOUT`, `MAX_TURNS` or a missing `complete_task`, `executeFinalWarningTurn` gives "one final chance to complete the task with a short grace period" (60 s): "You MUST call `complete_task` immediately with your best answer and explain that your investigation was interrupted. Do not call any other tools." Any other outcome is a failure.
- **Policy.** Policy-engine rules can name a `subagent`.
- **Model.** The investigator runs a flash model when the main model supports it, at temperature 0.1, `maxTurns: 50`, `maxTimeMinutes: 10`, read-only tools `ls, read_file, glob, grep`.
- **Display.** Activity events (`THOUGHT_CHUNK`, `ERROR`, tool activity) are emitted through `onActivity`; transcript and cost: not found.

### Codebase Investigator (scout) contract

Input `objective`: "A comprehensive and detailed description of the user's ultimate goal. You must include original user's objective as well as questions and any extra context." Prompt: "Your **SOLE PURPOSE** is to build a complete mental model of the code relevant to a given investigation"; a mandatory `<scratchpad>` with a checklist and a `Questions to Resolve` list that must be empty before finishing; "DO NOT: Write the final implementation code yourself." **Report schema:** `{ SummaryOfFindings: string, ExplorationTrace: string[] (actions and tools used), RelevantLocations: [{ FilePath, Reasoning, KeySymbols[] }] }`, returned to the parent as pretty-printed JSON. This is heavier than the others: it asks for root cause and "how to fix it" for bugs, and where to implement for features.

## 7. Patterns across the six (observations, not decisions)

| Question | pi | Claude Code | OpenCode | Codex | Amp | Gemini CLI |
| --- | --- | --- | --- | --- | --- | --- |
| Child runs as | `pi` process | in-process loop | child session | agent thread | child thread | in-process loop |
| Tool shape | one tool, 3 modes | one `Agent` tool | one `task` tool | `spawn`/`wait`/`send`/`close` set | one tool per agent | one tool per agent |
| Blocks parent | yes | background by default, can wait | foreground default (v1.18.30); V2 docs: background | no, parent waits explicitly | yes | yes |
| Final answer is | first text of last assistant message | last message | last text part | `completed` status text | text of last reply | `complete_task` JSON |
| Recursion | none (own tools) | to depth 3, configurable | `subagent_depth` 1, `task` denied | not found | Oracle calls finder/librarian | forbidden |
| Read-only by | tool list + prompt | tool list | permission rules | prompt (docs say no sandbox) | tool list (shell only) + prompt | tool list |
| Child prompt | appended to base | replaces base + env | replaces base; instructions still added | `developer_instructions` | `instructions` | `systemPrompt` |
| Default model | parent's | parent's (Explore differs) | parent's | parent's | thread's / per plugin | parent's (investigator: flash) |
| Turn/time limit | none | `maxTurns` | `steps` | not found | plugin timeout 10-20 min | 30 turns / 10 min + recovery turn |
| Usage shown | in `details`, not in totals | in tool result, counts to limits | not found | not found | not found | not found |
| Transcript | `details` only | `agent-<id>.jsonl`, 30 days | child session | thread, inspectable | child thread | not found |

Observations worth weighing when designing velox's subagents (all *inference* from the table above, not recommendations):
1. Every definition that is read by the model has a short `description` plus a longer prompt only the child sees; Claude Code measures and warns on the description budget.
2. Scout contracts converge on citations with line ranges plus a short orienting text, and on stating what was **not** found (Amp finder), or a schema (Gemini, pi).
3. Reviewer contracts converge on a finding = location + severity + one-paragraph reason, a bias against nits, and a pass/fail line (Codex's `overall_correctness`, Amp's "No blockers"). The sharpest rule is Codex's "introduced in this change" plus "provably affected".
4. Every tool tells the *caller* how to brief the child (OpenCode `task.txt`, Amp's tool descriptions, Codex's explorer description) because the child has not seen the conversation; that guidance lives in the tool description, not the child prompt.
5. A budget with a graceful last turn (Gemini, OpenCode's tool-less final step) is the one pattern here that recovers an answer after a limit.

## Not covered

Claude Code's own Agent tool description text (the equivalent of OpenCode's `task.txt`) was not recovered from the binary; OpenCode's is the closest primary text. Cost attribution for OpenCode, Codex, Amp and Gemini CLI is not stated in the sources read. Codex's thread-cap behaviour for nested agents was not read. No tool was run to observe behaviour; everything is from documents and source.

## Sources

- pi: `~/.bun/install/cache/@earendil-works/pi-coding-agent@1.5.2@@@1/examples/extensions/subagent/{index.ts,agents.ts,README.md,agents/*.md,prompts/*.md}`
- Claude Code: https://code.claude.com/docs/en/sub-agents · https://code.claude.com/docs/en/tools-reference · https://code.claude.com/docs/en/agent-sdk/subagents · https://code.claude.com/docs/en/agent-sdk/typescript · https://code.claude.com/docs/en/costs · shipped binary 2.1.309 (`/opt/claude-code/bin/claude`, prompt strings)
- OpenCode: https://opencode.ai/docs/agents/ · https://github.com/anomalyco/opencode/blob/v1.18.30/packages/opencode/src/tool/task.ts · `.../tool/task.txt` · `.../agent/prompt/explore.txt`
- Codex: https://developers.openai.com/codex/subagents · https://github.com/openai/codex/blob/566f2cb61220342871ea63afee2322490ecc5d0e/codex-rs/core/src/tools/handlers/multi_agents_spec.rs · https://github.com/openai/codex/blob/2bc85545b03e722b255ebfb3718eca9d04e34570/codex-rs/core/src/agent/role.rs · https://github.com/openai/codex/blob/main/codex-rs/prompts/templates/review/rubric.md
- Amp: https://ampcode.com/docs/models-and-subagents · https://ampcode.com/@amp/plugins/finder.ts · https://ampcode.com/@amp/plugins/oracle.ts · https://ampcode.com/@amp/plugins/librarian.ts
- Gemini CLI: https://github.com/google-gemini/gemini-cli/blob/main/docs/core/subagents.md · `.../packages/core/src/agents/codebase-investigator.ts` · `.../local-executor.ts`
