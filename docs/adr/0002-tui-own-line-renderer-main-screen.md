---
status: superseded by ADR 0004 (the main screen and its native scrollback); the own line renderer and the rejection of ratatui stand
---

# The TUI is our own line renderer on the main screen, not ratatui

The TUI renders with a renderer of our own, modelled on pi-tui and built on crossterm. Finished blocks are written once into the terminal's native scrollback. Only a live area at the bottom of the screen (streaming tail, running tools, widgets, the editor or a dialog, and the footer) is redrawn. Each redraw diffs that area line by line inside synchronized output (CSI 2026). There is no alternate-screen mode in v1. Ratatui is the obvious Rust choice and Codex proves it at agent scale, but we don't use its widgets or its `Terminal`.

## Why

- **Plugin UI is already lines.** Plugins hand the front-end styled lines as data (ADR 0001 forbids widget rendering across the plugin seam). A renderer whose internal model is the same styled lines needs no translation layer.
- **The live area's height has to change.** Dialogs, autocomplete, widgets, queued steers and parallel tool cards keep changing its height. Ratatui's `Viewport::Inline` fixes the height at init (ratatui#984), and Codex forked `Terminal` to get around this.
- **Control.** Owning the render path is velox's first motivation. We still use pulldown-cmark, syntect and unicode-width as libraries.
- **Native scrollback.** Main-screen mode keeps the terminal's own scroll, search and selection, which alt-screen agents lose.

## Considered options

- **Stock ratatui inline viewport + `insert_before`.** Proven and supported, but the fixed inline height conflicts with a live area whose height changes.
- **A Codex-style fork** (ratatui `Buffer` for the live area plus our own scrollback insertion). Proven, but we would maintain a fork of someone else's terminal abstraction and still translate plugin lines into widgets.
- **Alt screen, or both screens.** Free re-rendering, but it loses native scrollback, and supporting both means two render paths.

## Consequences

- **Committed scrollback is immutable.** Long tool output is committed as a preview, and the full text opens in `$PAGER`. A width change has the terminal re-wrap the screen and move the cursor out from under the renderer, so velox clears the screen and scrollback (`CSI 2J` + `CSI 3J`) and replays the conversation, re-wrapped, above the live area, as pi-tui does. Keeping scrollback is not an option: the terminal's re-wrap has already pushed rows into it, and tmux (`scroll-on-clear`, on by default) saves the whole screen into it on every clear, so any redraw on top shows the conversation twice. Like `/resume`, this wipes the shell output from before velox started. A height change redraws only the live area.
- **Amend, `/new`, `/resume` and the return from the external editor clear the screen and scrollback** (`CSI 2J` + `CSI 3J`) and replay the session from memory. The editor (`$VISUAL`/`$EDITOR`, run on the draft) has the terminal until it exits, and may draw on it, leave the alternate screen or resize it as it pleases, so velox trusts neither the cursor anchor nor the dimensions it had before; this holds for a failed launch after the terminal was handed off as well. This also wipes the shell output from before velox started, and multiplexers (tmux, zellij) may keep their own history anyway. We accept both.
- **We own diffing, wrapping, image protocols (Kitty/iTerm2, with a placeholder fallback) and per-terminal quirks.** The renderer needs its own tests.

Research: [Rust TUI options](https://github.com/levlavryniuk/velox/blob/research/rust-tui/research/rust-tui.md).
