# Thumbnails in foot are sixel strips

foot draws sixel and no Kitty graphics. Sixel is painted at the cursor, which ADR 0007 avoided because velox's viewport scrolls. Cutting a Thumbnail into strips one cell row high removes that obstacle: each strip is written after its row's text, as part of the row, so the renderer's row diffing scrolls, clips and erases images with no extra bookkeeping. This extends ADR 0007, and replaces its "no question to the terminal" for terminals the environment does not place.

## Decision

- **Only foot.** It reports a cell's exact pixel size, and an image no taller than a cell never scrolls its screen; strips depend on both. Another sixel terminal joins once both are checked for it.
- **foot is asked its name.** It sets no variable that names it, and `TERM` is often overridden (Omarchy sets `xterm-256color`). When `TERM` is not `foot` or `foot-extra` and no other terminal is recognised, velox sends XTVERSION followed by DA1 at start, outside tmux. Every terminal answers DA1, so the wait ends at once.
- **Not under tmux.** tmux keeps sixel only in builds with it enabled, which velox does not try to work out.
- **256 colours per image**, chosen from the image (NeuQuant). Pixels less than half opaque show the background.

## Consequences

- A row's strip is sent again whenever the row is rewritten, so a scroll step resends every visible image. That is cheap locally and may not be over a slow connection.
- There are no image ids and nothing to free: the images go with the cells they are in.
