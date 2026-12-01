# A subagent runs as a child `vx -p` process, supervised by a first-party plugin

A subagent needs its own context, the user's chosen model, and it must survive its own failures without taking the session down. We run each subagent as a child `vx -p` process that a first-party subagent plugin starts, watches and restarts. The Core keeps one Run per Core and gains no way to host a second one.

## Decision

- **One `subagent` tool, `{agent, task}`**, offered by the subagent plugin. `agent` is a schema enum of the agent definitions, which are Rust data in the plugin with each prompt in a `.md` file beside it. The call blocks until the subagent finishes; parallel subagents are parallel tool calls.
- **The child is `vx -p --json --session-file <path>`**, run in the session's working directory with the parent's config (`--config` from `HostInfo.config_path`), the agent's prompt appended to the usual system prompt (`--append-system-prompt`), and the agent's model and thinking level (`--model`, `--thinking`). It inherits credentials, context files, skills and every configured plugin. `VELOX_SUBAGENT=1` makes the subagent plugin in the child declare no tool, so there is no recursion. Read-only is a prompt rule, not enforced.
- **`--json` prints one line per message appended to the conversation**, in the session file's `Message` form; the exit code stays the outcome. The plugin reads it for progress and usage.
- **The child persists its own session** beside the parent's, at `<session>.subagents/<tool-call-id>.jsonl`, so it is the transcript and the point to resume from, and never shows in `/resume`.
- **The plugin supervises the child.** Transient provider errors are the child Core's own retries. A child that dies, or that appends no message for a while, is killed and started again on the same session file with a "continue" message, at most three times; the existing session repair answers its cut-off tool call. Usage, config and credential failures (exit 2) and auth errors fail at once. Abort sends SIGTERM to the child's process group, then SIGKILL within the Core's cancel grace, and never restarts. The child dies with its parent, so no orphan keeps spending.
- **Each agent's model and thinking level are the user's**, set in the plugin's `[[plugin]]` config or with the plugin's `/subagents` Command; unset means the session's active model and level. An unavailable configured model fails the call; it never falls back. `/subagents` uses two new general Core calls: `Models` (the available models) and `SetConfig` (rewrite the calling plugin's own `[[plugin]]` config, keeping formatting).
- **A parent crash is not resumed.** The orphaned call gets the session repair's error and the model may call the subagent again.

## Considered options

- **The Core hosts the run.** A new Core call would build a second Core in-process. It gives structured events and shared credentials for free, but needs a registry factory (first-party plugin instances are shared and remember one Core handle), a Core call that waits on a whole run, and a protocol major bump, and it puts the child in the parent's failure domain.
- **Plain `vx -p --no-session`.** Works today for the final answer only: no progress, usage, transcript or resume.
- **One tool per agent.** Tailored descriptions, but the tool list grows with every agent; one tool with an enum is the general mechanism.

## Consequences

- Each call starts a Core: first-party plugins load in-process, third-party ones start again.
- New CLI surface: `--json`, `--thinking` and `--append-system-prompt` for print mode, and a top-level `--session-file` that also opens a subagent's session in the TUI ([Decide how a subagent shows to the user](https://github.com/levlavryniuk/velox/issues/210)); a minor protocol bump for `HostInfo.config_path`, and the `Models` and `SetConfig` Core calls.
- A subagent's usage reaches the parent only through what the plugin reads from `--json`.

Research: [velox's seams for a subagent](https://github.com/levlavryniuk/velox/blob/research/subagent-seams/research/subagent-seams.md), [prior art](https://github.com/levlavryniuk/velox/blob/research/subagent-prior-art/research/subagent-prior-art.md). Map: [Subagents (scout and reviewer)](https://github.com/levlavryniuk/velox/issues/205).
