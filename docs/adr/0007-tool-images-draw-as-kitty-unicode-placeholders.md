# Tool images draw as Kitty Unicode placeholders

ADR 0004 left images as a one-line placeholder, because graphics placed at a cursor position cannot be redrawn as velox's viewport scrolls. Kitty's Unicode placeholders remove that obstacle. The image is sent once, out of band, and drawn by ordinary text cells (U+10EEEE with row and column diacritics, the image id in the foreground colour), which velox scrolls, diffs and redraws like any other text. tmux stores those cells and redraws them too. So a tool-output image (`read`, `web_read`) shows as a Thumbnail in its tool card, in Ghostty and kitty, directly or under tmux. This supersedes the image consequence of ADR 0004; its other decisions stand.

## Decision

- **Support is an allowlist, read from the environment:** Ghostty (`TERM_PROGRAM=ghostty`) or kitty (`TERM=xterm-kitty`, `KITTY_WINDOW_ID`). Under tmux, the outer terminal comes from `#{client_termname}`, and `allow-passthrough` must be `on` or `all`. Every other terminal keeps the `[image png W×H]` line. There is no config switch.
- **What is sent:** a thumbnail scaled down to the box's pixel size. It goes out in the first frame in which its rows are visible, written before those rows, wrapped in `ESC Ptmux;` under tmux. A record of what was sent decides what still needs sending. Clearing that record re-sends whatever is visible, and velox clears it on a resize, on SIGCONT and on focus-in (`?1004` is on while velox holds the alternate screen).
- **Ids:** a random high byte per process (the third diacritic) and a low byte per image (`38;5;N`). That gives 255 live images per process and a 1-in-255 chance that two velox panes collide. When ids run out, the image drawn least recently gives up its id.
- **Box:** at most 12 rows × the card body's width, shaped to the image's aspect from the cell pixel size (`TIOCGWINSZ`; tmux reports it since 3.1). Cells are assumed twice as tall as wide when the size is unknown. An image is never drawn larger than its own pixel size.
- **Cleanup:** exit, `/new` and `/resume` delete every id velox sent. Under tmux, leaving velox's alternate screen does not free them.
- **Text views keep the placeholder line:** the conversation printed into the shell on exit, the Ctrl+O pager and copied text. Selection does not reverse image rows, because that would change the colour that carries the id.

## Considered options

- **Ask the terminal (`a=q` plus DA1).** Rejected: tmux answers DA1 itself, and Konsole answers yes to the query but ignores `U=1` and prints the placeholder characters.
- **Send the full image when the tool result arrives.** Rejected: large passthrough writes through tmux, more terminal memory, and a `/resume` would send images nobody scrolls to.
- **24-bit ids in truecolor.** Rejected: tmux downgrades truecolor foregrounds when the outer terminal lacks RGB. The third diacritic gives enough ids on 8-bit colour.

## Consequences

- WezTerm, iTerm2 and sixel terminals show no Thumbnails. WezTerm can join the allowlist once its placeholder support ships.
- tmux users need `allow-passthrough on`. `focus-events on` is recommended, so returning to a window re-sends images that arrived while it was hidden.
- Two velox panes in one terminal can still, rarely, show each other's image.

Research: [Kitty Unicode placeholders in Ghostty under tmux](https://github.com/levlavryniuk/velox/blob/research/kitty-unicode-placeholders/research/kitty-unicode-placeholders.md). Decision: [How does a tool-output image become a thumbnail preview?](https://github.com/levlavryniuk/velox/issues/222). Map: [Map: paste images and preview them in the TUI](https://github.com/levlavryniuk/velox/issues/218).
