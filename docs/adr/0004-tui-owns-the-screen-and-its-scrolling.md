# The TUI owns the alternate screen and scrolls the conversation itself

The TUI draws on the terminal's alternate screen and keeps the whole conversation in memory. The conversation scrolls in a viewport velox owns, above a dock (the editor or a question, and the footer) that stays at the bottom, so the user can scroll up and still write. The mouse is reported to velox, which scrolls with the wheel, Ctrl+U and Ctrl+D, and selects text itself. On exit the conversation is printed into the shell. This supersedes the main-screen and native-scrollback decisions of ADR 0002; its own line renderer, its rejection of ratatui and its reasons for plugin UI as styled lines stand.

## Why

- **A pinned editor needs velox to own the scrolling.** On the main screen the terminal scrolls its whole viewport, editor included, and nothing a program writes can pin a row of it.
- **It is how Pi does it.** Pi's default `fullscreen` mode (alternate screen, mouse capture, a scroll view over a fixed editor and footer) is the model; velox keeps the parts a user relies on and leaves its search and prompt jumps for later.
- **It deletes the hardest code.** Committed scrollback was immutable, so a width change meant wiping the screen and scrollback and replaying the conversation, with tmux's `scroll-on-clear` as a special case, a debounce for the terminal's reflow, and a wipe for `/new`, `/resume`, amend and the editor. The conversation is now a model drawn afresh, so a resize or a new theme redraws it, and nothing is wiped.

## Considered options

- **Keep the main screen and add an alternate-screen mode.** Rejected: two render paths, with plugin lines, the theme and every test written twice.
- **Stay on the main screen and make the editor jump back on a key.** Rejected: it does not pin anything.

## Consequences

- **The terminal's scrollback, search and selection are gone while velox runs.** Velox selects (drag, word, row) and copies through OSC 52, which a terminal or multiplexer may not pass on. Shift-drag is the terminal's own escape in most terminals.
- **Keyboard scrolling is Ctrl+U and Ctrl+D only**, half a screen each. Ctrl+U therefore no longer deletes to the start of the line in the draft, and `delete_to_line_start` has no default key.
- **Exit leaves the conversation in the shell**, wrapped to the terminal's width, in place of the screen that disappears.
- **Images show as a one-line placeholder.** Kitty and iTerm2 graphics cannot be redrawn as the viewport moves without sending the image again; showing them needs placement by image id, as Pi does. The graphics code is removed rather than kept dead. _Superseded by [ADR 0007](0007-tool-images-draw-as-kitty-unicode-placeholders.md): tool images draw as Kitty Unicode placeholders where the terminal supports them._
- **The inline renderer stays for the prompts that run before there is a conversation**: the setup wizard and the `-r` session picker. They are shell-style flows that leave their answers in scrollback, not part of the TUI.
- **The keyboard's Kitty flags are kept per screen**, so the terminal enters the alternate screen before it asks for them and leaves it after giving them back.
