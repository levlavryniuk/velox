# Kitty Unicode placeholders in Ghostty under tmux

For [Can velox draw images with Kitty Unicode placeholders in Ghostty under tmux?](https://github.com/levlavryniuk/velox/issues/219). Primary sources are cited inline. Sections 1 to 6 and the recommendation come from those sources; the last sections record a hands-on check on a real terminal.

## 1. The protocol ([Kitty graphics spec, Unicode placeholders](https://sw.kovidgoyal.net/kitty/graphics-protocol/#unicode-placeholders))

- **Transmit and place virtually in one step:** `ESC _G a=T,U=1,i=ID,f=100,q=2,c=COLS,r=ROWS;<base64> ESC \`. The spec allows combining `U=1` with `a=T`. The two-step form is `a=t` (store), then `a=p,U=1,i=ID,c=,r=`.
- **Chunking:** the first chunk carries all keys plus `m=1`. Later chunks carry only `m` (and optionally `q`). The last chunk has `m=0`. The spec's examples use 4096-character chunks.
- **Cells:** each cell is `U+10EEEE`, then a row diacritic, then a column diacritic, then an optional diacritic for the id's high byte. The image id is the foreground colour: `38;5;N` (8-bit) or truecolor (24-bit). The diacritic for index N is the Nth code point in [rowcolumn-diacritics.txt](https://sw.kovidgoyal.net/kitty/_downloads/f0a0de9ec8d9ff4456206db8e0814937/rowcolumn-diacritics.txt) (U+0305, U+030D, U+030E, U+0310, U+0312, …).
- **Omitting diacritics:** a cell may inherit from its left neighbour if the foreground and underline colours match. No diacritics means same row, column + 1.
- `q=2` suppresses every reply.

## 2. Ghostty: supported

- [`src/terminal/kitty/graphics_unicode.zig`](https://github.com/ghostty-org/ghostty/blob/51ed437c/src/terminal/kitty/graphics_unicode.zig) implements placeholder decoding (row, column and high-byte diacritics).
- The [1.4.0 release notes](https://ghostty.org/docs/install/release-notes/1-4-0) claim full Kitty graphics spec coverage. [Mitchell Hashimoto](https://hachyderm.io/@mitchellh/116359670905583974) says placeholders work under tmux. The exact version that first added placeholders was not pinned.
- No Ghostty-side placeholder bug was found. [superfile #1694](https://github.com/yorukot/superfile/issues/1694) says the transmit must be processed before the placeholder cells are drawn.

## 3. tmux

- **Wrapping:** `ESC P tmux; <payload with every ESC doubled> ESC \` ([input.c](https://raw.githubusercontent.com/tmux/tmux/master/input.c), `input_dcs_dispatch`). Only the transmit needs wrapping. The placeholder cells are ordinary text.
- **`allow-passthrough`** ([tmux.1](https://raw.githubusercontent.com/tmux/tmux/master/tmux.1)): the default is `off`. With `on`, passthrough works only when the pane is in the client's current window. `all` also passes from hidden windows ([screen-write.c](https://raw.githubusercontent.com/tmux/tmux/master/screen-write.c)). The hands-on check below used `on`.
- **Colour:** tmux downgrades truecolor foregrounds to the 256-colour palette unless the outer terminal has RGB ([tty.c](https://raw.githubusercontent.com/tmux/tmux/master/tty.c), `tty_check_fg`). Ghostty's terminfo has `Tc` ([ghostty.zig](https://github.com/ghostty-org/ghostty/blob/main/src/terminfo/ghostty.zig)). 8-bit ids (1–255, `38;5;N`) avoid the question entirely.
- **Survival:** tmux keeps the placeholder cells in its grid and redraws them, so window and pane switches keep the image. Two cases lose it:
  - A transmit sent while the pane is hidden (under `on`) is dropped.
  - Detaching leaves the alternate screen, which clears its images. Reattaching therefore needs a re-transmit (inferred).
- **Ids are global to the terminal**, not per pane. Re-transmitting an id replaces the image, so two velox processes in different panes using the same id overwrite each other.
- tmux master has its own Kitty image code ([image-kitty.c](https://raw.githubusercontent.com/tmux/tmux/master/image-kitty.c)), not in 3.8. It rejects `U=1` for unwrapped APC only, so passthrough bypasses it.

## 4. Detection

- **The spec's method:** send `a=q`, then DA1. A DA1 answer with no graphics reply before it means no support. `a=q,…,U=1` probes placeholders specifically.
- **Under tmux this misfires:** tmux answers DA1 itself ([input.c](https://raw.githubusercontent.com/tmux/tmux/master/input.c) `INPUT_CSI_DA`), and the wrapped query's reply goes to tmux, not the pane (inferred).
- **In practice:**
  - [yazi](https://yazi-rs.github.io/docs/image-preview) detects from environment variables and documents `allow-passthrough on` plus `update-environment TERM TERM_PROGRAM`.
  - Inside tmux, `TERM_PROGRAM=tmux` ([environ.c](https://raw.githubusercontent.com/tmux/tmux/master/environ.c)).
  - `tmux display -p '#{client_termname}'` and `tmux show -wv allow-passthrough` give the outer terminal and the passthrough setting.

## 5. Lifetime

- **Deleting:** `a=d,d=I,i=ID` frees an image and its data. Virtual placements are removed only by `d=i/I/r/R/n/N`.
- **Quota:** Ghostty's `image-storage-limit` defaults to 320 MB per screen ([config](https://ghostty.org/docs/config/reference)). Kitty also uses 320 MB and evicts images without placements first.
- **Resize:** the spec says nothing about it. A placement is sized `c×r` cells, so a different cell size needs a new placement (not verified in Ghostty).

## 6. Prior art

- `kitten icat --unicode-placeholder` ([man](https://man.archlinux.org/man/kitten-icat.1.en.txt)) is the reference client for multiplexers.
- yazi's `Kgp` driver uses placeholders and works in Ghostty and tmux.
- [ratatui-image's kitty backend](https://docs.rs/ratatu-image/latest/src/ratatu_image/backend/kitty.rs.html) is about 150 lines: `a=T,U=1,f=24,q=2`, u8 ids, `38;5;{id}`, with no DCS wrapping. velox does not use ratatui (ADR 0002), so reusing it isn't worth it.

## Recommendation

- **Write about 150 lines ourselves:** 8-bit ids in `38;5;N`; `a=T,U=1,f=100,q=2,c=,r=`; base64 chunks of at most 4096 characters; under tmux, wrap each APC in `ESC Ptmux;` with doubled ESC.
- **Id range:** allocate ids per velox process in a range unlikely to collide, and keep an id → image map. Expect at most 255 live images.
- **Gate on environment, not a query, under tmux:** Ghostty, Kitty or WezTerm by `TERM_PROGRAM`, or under tmux by `#{client_termname}`, and `allow-passthrough` being `on` or `all`. Otherwise fall back to the placeholder line.
- **Re-transmit** on reattach and on the first draw after the pane becomes visible again.
- **Size rows from the aspect ratio:** Ghostty fits the image inside the `c×r` box and keeps its aspect, so a box with the wrong shape leaves blank rows or columns.

## Hands-on check (Ghostty 1.3.1, tmux 3.8, `allow-passthrough on`)

A throwaway Python script transmitted a 240×180 PNG of a 4×3 grid of coloured blocks with white edges (so a misaligned row or column shows as a broken edge) and drew 24×12 placeholder cells for it, each row ending in `|`.

- **Draws:** a transmit wrapped in `ESC Ptmux;`, then U+10EEEE cells with row and column diacritics in `38;5;42`, shows the image.
- **Survives redraws:** the image comes back intact after scrolling it into history and back in copy mode, after a window switch, and after pane zoom and switch. `capture-pane -e` shows tmux keeps every cell with both diacritics and the colour.
- **One cell wide:** 24 placeholders and a `|` fit a 25-column pane, and the bars line up on screen.
- **Reattach:** the image is gone after detach and reattach, and comes back in place after a re-transmit without reprinting the cells.
- **Ids are terminal-global:** the same id shown in two panes with different images repaints both panes with the second image.
- **Aspect:** a 4:3 image in a 24×12 box is letterboxed, with blank rows above and below.

## Not checked

- tmux `tty-keys.c` reply handling.
- tmux's DCS buffer limit.
- Ghostty's behaviour on resize.
