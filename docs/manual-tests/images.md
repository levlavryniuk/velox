# Images: manual smoke test

The automated tests fake the clipboard and the terminal, so they cannot say whether a real
clipboard hands over its image or a real terminal draws one. Before a release that touches image
paste or previews, run this checklist on Ghostty, on Ghostty under tmux (`allow-passthrough on`),
and on a terminal without graphics (for example Alacritty). Write down the terminal, its version,
and the multiplexer if any.

## Pasting

- [ ] Paste a screenshot with Ctrl+V: `[image 1]` appears at the cursor, and the model describes
      the image.
- [ ] Ctrl+V with text or nothing on the clipboard: nothing happens, and no message appears.
- [ ] Paste two images, delete `[image 1]`, send: only image 2 goes.
- [ ] Steer with an image during a run.
- [ ] Amend a message with images: the images come back, and a new paste takes the next number.
- [ ] Quit with an image in the draft and resume the session: the image is still there.
- [ ] Resume a session saved before images were supported: it opens.
- [ ] Under tmux, after a detach and reattach (a stale `WAYLAND_DISPLAY`): Ctrl+V does nothing and
      nothing hangs.

## Thumbnails

- [ ] Have the agent `read` an image: a Thumbnail appears in its card (the
      `[image png W×H]` line on a terminal without graphics).
- [ ] The third id diacritic draws right in Ghostty: the Thumbnail is the image, not another one
      or blank cells.
- [ ] Scroll a Thumbnail partly off the top: the rest of it stays in place.
- [ ] Resize the window in Ghostty: Thumbnails come back at the new size.
- [ ] Under tmux, detach and reattach with `focus-events` off: note whether the Thumbnails come
      back, and whether scrolling brings them back.
- [ ] Under tmux, let an image arrive while its window is hidden, then switch to it.
- [ ] Two velox panes, each with a Thumbnail: neither overwrites the other.
- [ ] Ctrl+O pager, a copy, and the conversation printed on exit all show `[image png W×H]`.
- [ ] foot, with `TERM` both `foot` and `xterm-256color`: the Thumbnail draws, scrolls partly
      off the top and the bottom row, leaves nothing behind, and survives a resize and a font zoom.
- [ ] `/new` and exit: the Thumbnails are freed (kitty: `kitten icat --clear` has nothing left to
      clear; Ghostty: memory does not keep growing across `/new`).
