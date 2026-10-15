# velox

A pi-inspired coding agent in Rust: a small core that runs the conversation, with every capability (tools, providers, UI, compaction) supplied by plugins.

## Language

### Runtime

**Core**:
The minimal, headless velox runtime: agent loop, session, and plugin host. Owns what plugins coordinate through or what must have a single owner; anything that could plausibly have alternatives is a plugin. Ships no tools and no providers of its own, and knows nothing about the terminal.
_Avoid_: kernel, engine, host app

**Front-end**:
What drives the core on the user's behalf and presents its events: the TUI or print mode. Front-ends are part of velox, not plugins.
_Avoid_: client, UI, shell

**Plugin**:
A unit of functionality the core loads, built against the velox plugin SDK; can contribute tools, commands, lifecycle hooks, UI, and providers.
_Avoid_: extension, package, addon

**First-party plugin**:
A plugin maintained alongside velox, bundled with it, and offered by the setup wizard.
_Avoid_: built-in, core plugin

**Third-party plugin**:
A plugin that isn't bundled with velox: installed separately and trusted by the user who installs it.
_Avoid_: external plugin, user plugin

**Provider**:
A plugin contribution that connects velox to an LLM service: its models, streaming, and auth. A plugin can contribute several.
_Avoid_: backend, model adapter

**Model**:
A selectable LLM offered by a provider, with its context window, cost rates, and supported thinking levels.
_Avoid_: engine

**Thinking level**:
How much reasoning effort the user asks of a model, from a fixed scale (off to xhigh); each model supports a subset.
_Avoid_: reasoning mode, effort

**Credential**:
The stored login for a provider (an API key or OAuth tokens), owned by the Core and handed to the provider per request.
_Avoid_: token, secret, auth file

**Setup wizard**:
The first-run flow where the user chooses a provider and first-party plugins.
_Avoid_: installer, onboarding

### Plugin contributions

**Tool**:
An action a plugin offers the model, which the model calls with arguments and which returns a result to it.
_Avoid_: function, skill, action

**Command**:
A slash-prefixed action a plugin offers the user (e.g. `/todo`), run on request even while the agent is working.
_Avoid_: slash command, action, shortcut

**Hook**:
A point where a plugin intercepts the agent's work and can change it or block it before it continues.
_Avoid_: middleware, interceptor, listener

**Plugin event**:
A notification that something happened in a session, which a plugin observes but can't change.
_Avoid_: hook, callback, signal

### Conversation

**Session**:
One linear conversation between the user and the agent, persisted and resumable; it never branches.
_Avoid_: thread, chat, tree

**Amend**:
Editing an earlier user message in a session, discarding every turn after it, and re-running the agent from the edited message.
_Avoid_: fork, branch, rewind

**Run**:
One activation of the agent, from accepted input until the model stops with nothing pending, or until it is aborted or fails. Only one run exists at a time.
_Avoid_: session, conversation, task

**Turn**:
One model request plus the tool calls it triggers. A run is one or more turns.
_Avoid_: step, iteration, message

**Steering**:
A message typed while the agent is working, injected into the run at the next boundary (after a tool call or a thinking chain).
_Avoid_: interrupt, follow-up

**Compaction**:
Shrinking a session's context as it nears the model's window; supplied by a plugin, not the core.
_Avoid_: summarization, truncation

### Instructions

**Skill**:
A `SKILL.md` instruction bundle the agent loads on demand; format-compatible with pi.

**Context file**:
A project instruction file such as `AGENTS.md`, discovered and given to the agent; compatible with pi.
_Avoid_: system prompt, rules file

### Modes

**Print mode**:
A non-interactive one-shot run that writes the result to stdout.
_Avoid_: headless, batch mode
