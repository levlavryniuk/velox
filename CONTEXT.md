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

**Program status**:
What velox is doing, as the TUI tells the terminal or multiplexer it runs in: idle, working, blocked, done or error.

**Plugin**:
A unit of functionality the core loads, built against the velox plugin SDK; can contribute tools, commands, lifecycle hooks, UI, and providers.
_Avoid_: extension, package, addon

**First-party plugin**:
A plugin maintained alongside velox, bundled with it, and offered by the setup wizard. Each is either a base plugin or an extra.
_Avoid_: built-in, core plugin

**Base plugin**:
A first-party plugin that velox needs to be useful at all (e.g. the basic tools), always enabled by the setup wizard.
_Avoid_: core plugin, essential, built-in

**Extra**:
A first-party plugin the setup wizard offers but doesn't require.
_Avoid_: battery, optional plugin, add-on

**Third-party plugin**:
A plugin that isn't bundled with velox: installed separately through velox's plugin commands and trusted by the user who installs it.
_Avoid_: external plugin, user plugin

**Linked plugin**:
A third-party plugin that velox runs from where its source lives rather than from an installed copy, so edits take effect on the next reload. Built from a local path or run as a launch command (the `command` of its source, not a slash **Command**); how an agent extends velox.
_Avoid_: dev plugin, local plugin

**Provider**:
A plugin contribution that connects velox to an LLM service: its models, streaming, and auth. A plugin can contribute several.
_Avoid_: backend, model adapter

**Model**:
A selectable LLM offered by a provider, with its context window, cost rates, and supported thinking levels.
_Avoid_: engine

**Thinking level**:
How much reasoning effort the user asks of a model, from a fixed scale (off to xhigh); each model supports a subset.
_Avoid_: reasoning mode, effort

**Selection**:
A model and thinking level chosen together for model requests.

**Staged selection**:
The selection the user has chosen for their next message but has not yet submitted with it.
_Avoid_: active model, working selection

**Working selection**:
The selection a Run uses for its requests until a later consumed message group supplies another selection.
_Avoid_: staged selection, next-request model

**Favourite**:
A model the user has marked for inclusion in their personal, ordered list for model cycling. It can carry a remembered thinking-level preference.
_Avoid_: scoped model, enabled model

**Credential**:
The stored login for a provider (an API key or OAuth tokens), owned by the Core and handed to the provider per request.
_Avoid_: token, secret, auth file

**Preset**:
A provider velox offers to set up without the user writing config: a first-party provider plugin, one well-known endpoint of `openai-compat`, or an endpoint of it that the user names. The setup wizard, `vx login` and `/login` all choose among the same presets, and choosing one enables its plugin in the config.
_Avoid_: template, profile

**Setup wizard**:
The first-run flow, re-runnable on demand, where the user chooses first-party plugins, logs in to providers, and picks a default model and a theme.
_Avoid_: installer, onboarding

**Peer**:
Another live session working in the same repository as this one; each session is a peer of the others.
_Avoid_: sibling, other agent

**Daemon**:
The process that hosts many sessions, each with its own core, and serves them over a network API to remote front-ends. Where it runs, and how it is secured, is the user's choice.
_Avoid_: server, backend

**Web front-end**:
The website that drives a daemon's sessions from any browser; a front-end like the TUI.
_Avoid_: web UI, dashboard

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

### Asking the user

**Dialog**:
A question a plugin or the Core puts to the user, of one of a fixed set of kinds (such as a confirm or a questionnaire) that the front-end draws whole and the user answers, cancels or lets time out. Each front-end says which kinds it draws.
_Avoid_: widget, modal, prompt

**Questionnaire**:
One to four questions the model puts to the user in a single tool call, each answered by choosing from the options it offers or by typing an answer, with an optional note. The user can submit it with some questions left blank.
_Avoid_: form, survey, dialog

**Decline**:
The user closing a questionnaire without submitting it. The model learns only that they declined, and the run goes on.
_Avoid_: cancel, dismiss, skip

### Web access

**Search backend**:
A free, keyless remote web-search service that the web plugin queries for the model. Never visible to the model or the user, and not a provider.
_Avoid_: provider, search provider, engine

**Hosted reader**:
A free, keyless remote service that fetches and extracts a public page when reading it directly came back blocked or incomplete. Used automatically and never visible to the model or the user.
_Avoid_: proxy, scraper, reader provider

### Conversation

**Session**:
One linear conversation between the user and the agent, persisted and resumable; it never branches.
_Avoid_: thread, chat, tree

**Amend**:
Editing an earlier user message in a session, discarding every turn after it, reverting the file changes those turns made through `edit` and `write`, and re-running the agent from the edited message.
_Avoid_: fork, branch, rewind

**Fork**:
A new session started from a copy of another session's history, when a session is resumed while another velox process has it open. It starts with what plugins kept beside the original (such as before-images for an amend), and the two sessions then diverge and never write to the same session file; a session itself still never branches.
_Avoid_: branch, duplicate

**Draft**:
The unsent text and pasted images in a session's main input, kept separately from its conversation and restored when the session is resumed.
_Avoid_: prompt, message

**Run**:
One activation of the agent, from accepted input until the model stops with nothing pending, or until it is aborted or fails. Only one run exists at a time.
_Avoid_: session, conversation, task

**Turn**:
One model request plus the tool calls it triggers. A run is one or more turns.
_Avoid_: step, iteration, message

**Steering**:
A message typed while the agent is working, injected into the run at the next boundary (after a tool call or a thinking chain).
_Avoid_: interrupt, follow-up

**Agent notice**:
A message a plugin leaves for the agent rather than the user, taken at the next boundary; it never starts a run or keeps one going.
_Avoid_: memo, system message, steer

**Context**:
The messages sent to the model for the next request: the session's history after any compaction has been substituted in. History is never lost to compaction; only the context shrinks.
_Avoid_: prompt, window, transcript

**Compaction**:
Shrinking a session's context as it nears the model's window, by substituting part of the history; supplied by a plugin, not the core.
_Avoid_: summarization, truncation

**Subagent**:
An agent the model delegates one task to, running with its own context apart from the session's and handing back only its final answer.
_Avoid_: worker, child agent, helper

**Scout**:
The subagent that gathers evidence from the codebase or the web and hands back a short digest with its sources cited.
_Avoid_: researcher, explorer, finder

**Reviewer**:
The subagent that reviews a change against what it was meant to do and hands back findings and a verdict.
_Avoid_: critic, oracle, review agent

### Instructions

**Skill**:
A `SKILL.md` instruction bundle the agent loads on demand; format-compatible with pi.

**Context file**:
A project instruction file such as `AGENTS.md`, discovered and given to the agent; compatible with pi.
_Avoid_: system prompt, rules file

### Keyboard

**Key action**:
A named front-end behaviour a keybinding can trigger, such as moving to line end or opening the external editor; some take a target, such as a specific model or Command. Never a Command or a Tool itself.
_Avoid_: action, shortcut, hotkey

**Keybinding**:
One single-stroke key combination mapped to one key action within one focus.
_Avoid_: shortcut, hotkey

**Focus**:
The part of the front-end currently receiving keys, such as the draft, a picker, or a confirmation dialog; keys are matched from the innermost focus outward.
_Avoid_: context, mode, scope

**Keymap**:
All keybindings in effect: velox's defaults with the user's personal overrides applied.
_Avoid_: key config, bindings

### Appearance

**Role**:
What a run of styled text means (text, accent, muted, dim, success, warning, error), which plugins and the front-end both use; never a colour itself.
_Avoid_: colour, style, highlight

**Theme**:
The colours the TUI draws in, one for each role and for a few named parts of the TUI that otherwise take a role's colour: a bundled theme with the user's personal overrides applied.
_Avoid_: colour scheme, palette, skin

**Theme part**:
A named piece of the TUI that a theme colours on its own, such as the prompt marker, a border or the card surface. A foreground part takes a role's colour until the theme sets it; the background and the card surface take a colour of their own.
_Avoid_: element, component, token

**Bundled theme**:
A theme shipped inside velox, such as Catppuccin Mocha, that the user picks in the setup wizard or with `/theme`.
_Avoid_: preset, built-in theme, default theme

**Theme family**:
The bundled themes that share one look, such as Catppuccin's Mocha and Latte: a dark theme and, where the original has one, a light one. Naming a family leaves the choice between them to the terminal's background.
_Avoid_: theme group, variant set

**Thumbnail**:
A tool-output image drawn small inside its tool card, in a terminal that can draw it; elsewhere the image shows as a one-line placeholder.
_Avoid_: inline image, preview image, picture

### Modes

**Print mode**:
A non-interactive one-shot run that writes the result to stdout.
_Avoid_: headless, batch mode
