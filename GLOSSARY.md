# Glossary

**Core**: The minimal velox runtime: agent loop, session, TUI shell, and plugin host. Ships no tools and no providers of its own.

**Plugin**: A unit of functionality loaded by the core, built against the velox plugin SDK. Can contribute tools, commands, lifecycle hooks, UI, and providers. Even the basic tools are plugins.

**First-party plugin**: A plugin maintained alongside velox and offered by the setup wizard.

**Provider**: A plugin that connects velox to an LLM service (models, streaming, auth). The core knows no provider by itself.

**Setup wizard**: The first-run flow that lets the user choose a provider and first-party plugins.

**Session**: One linear conversation between the user and the agent, persisted and resumable. Never branches.

**Amend**: Editing an earlier user message in a session; every turn after it is discarded and the agent runs again from the edited message.

**Steering**: A message typed while the agent is working, injected into the run at the next boundary (after a tool call or a thinking chain).

**Compaction**: Shrinking a session's context when it nears the model's window. Provided by a plugin, not the core.

**Skill**: A `SKILL.md` instruction bundle the agent loads on demand; format compatible with pi.

**Context file**: A project instruction file such as `AGENTS.md`, discovered and given to the agent; compatible with pi.

**Print mode**: Non-interactive one-shot run (`velox -p "…"`) that writes the result to stdout.
