# Dialogs are a closed set of kinds the front-end draws, and tools that need an answer are hidden where nobody can answer

A plugin that asks the user something sends a dialog: data of one of a fixed set of kinds that velox defines (select, confirm, input, secret, questionnaire). The front-end draws the whole dialog, holds all of the interaction state (cursor, ticks, typed text, tabs) and sends back one result. Each front-end declares the kinds it draws when it takes the Core's `Ui`. A tool declares the kinds it opens in its `asks`, and on every turn the Core leaves it out of the model's tool list unless the current front-end draws all of them. This builds on ADR 0001's "plugin UI is data that the core renders, not widgets"; it does not replace it.

## Why

- **Keys never cross the process boundary.** The user's keymap applies inside every dialog, and a keypress costs no IPC.
- **A front-end draws a kind whole or not at all,** so no dialog ever needs a fallback. MCP keeps its forms flat for the same reason, while Adaptive Cards nest and so need fallbacks that bubble up to a parent.
- **Hiding a tool beats declining its calls.** The model never asks a question nobody can see. Claude Code (`--permission-prompts none`), MCP Apps (`visibility`) and rpiv (`hasUI`) all filter the tool list this way.
- **Each front-end draws a kind its own way,** so the future web front-end can draw a questionnaire as a web page rather than as terminal lines.

## Considered options

- **Plugin-drawn UI, as in pi's `custom()`: keys go in and lines come out.** Rejected: keys cross the boundary and bypass the keymap, nothing a web front-end could draw comes out, and it breaks ADR 0001.
- **Small parts (choice list, text box, markdown, tabs) that the plugin combines into a flat form.** Rejected: the questionnaire's behaviour (advancing when a question is answered, the review tab, the preview beside or below the options depending on width) would either become generic form features or be lost.
- **Small parts with a live loop of events and view updates.** Rejected: the plugin would own the orchestration, every step would cost a round trip, and every front-end would have to reproduce the plugin's flow exactly.
- **Offering the tool anyway and answering for the user.** Rejected in favour of hiding it; see Why.

## Consequences

- **A plugin that needs a kind velox lacks has to wait for a newer velox.** A new kind is a minor protocol version. A kind only grows by optional fields that a front-end can leave undrawn; anything a front-end must draw becomes a new kind. A tool whose `asks` names a kind the Core doesn't know fails to load.
- **A dialog ends with exactly one outcome:** `answered`, `cancelled` (the user closed it, or the front-end went away while it was on screen), `not_shown` (it was never drawn) or `timed_out`. The plugin never sees intermediate state.
- **The tool list can change between turns** when a front-end attaches, detaches or declares different kinds. That invalidates the provider's prompt cache from the tools onwards. A call made after the tool list was built still runs, and its dialog comes back `not_shown`.
- **Print mode declares no kinds,** so tools that ask the user are hidden there, and every dialog a command or hook opens there comes back `not_shown`.
