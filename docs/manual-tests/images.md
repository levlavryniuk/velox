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
