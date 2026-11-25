# Theming: manual smoke test

The automated tests drive a virtual terminal, which cannot say whether a real terminal honours the
background sequences, or what a multiplexer does with them. Before a release that touches the
theme, run this checklist on a terminal you use, and again inside each multiplexer you support.
It checks that things draw and are given back, not any contrast threshold: velox does not measure
contrast.

Use a scratch theme file so your own is safe: `export VELOX_THEME=$(mktemp -d)/theme.toml`, then
`vx`. Write down the terminal, its version, and the multiplexer if any.

## On each terminal

- [ ] **Start.** velox starts, the terminal's background turns into the theme's, and text, cards and
      code blocks are readable.
- [ ] **A light terminal.** Set the terminal's own background to a light one and start velox with no
      theme file: it is Catppuccin Latte. With a dark one it is Mocha.
- [ ] **`/theme` list.** The rows show swatches in the right colours, the sample under the list
      follows the cursor, and `type` filters. Moving the cursor does not change the terminal's
      background. Esc changes nothing and creates no file.
- [ ] **Choosing.** Enter applies the theme at once, background included. The conversation above is drawn
      again in the new colours. The file now has `extends = "<variant id>"` and what else you had in it.
- [ ] **During a run.** Start a long answer, open `/theme` while it streams and choose: the run goes on
      in the new colours.
- [ ] **Transparency.** Put `background = "default"` in `[colors]` and `/reload`: the terminal's own
      background (an image, or transparency) is back and stays. Put the colour back: it is set again.
- [ ] **A narrow window.** Shrink the window to about 30 columns and open `/theme`: labels are whole,
      swatches are cut from the right.
- [ ] **Giving it back.** In each of these the terminal's background is the one it was before velox,
      not the theme's, while the program has the terminal, and the theme's again when velox does:
      `Ctrl+E` (the external editor), `Ctrl+O` (the pager), `kill -TSTP <pid>` then `fg`, and exit.
- [ ] **A signal.** `kill -TERM <pid>` and `kill -HUP <pid>` leave the terminal as it was before velox.
- [ ] **Recovery.** `kill -KILL <pid>` leaves velox's background; `printf '\033]111\033\\'` puts it
      back to the terminal's default.
- [ ] **No support.** On a terminal that ignores `OSC 11` (or with the background not queryable) velox
      still starts and draws its text and cards, and says nothing false.

## Inside a multiplexer (tmux, zellij, screen)

Multiplexers may answer the background query themselves, pass it on in part, or ignore it. Note which
for each, and check:

- [ ] velox starts, and the answer to the query never shows up as typed text in the editor.
- [ ] The theme's text and cards are drawn. Whether the background changed is noted, not required.
- [ ] After exiting, the background is as before. If not, write it down; the recovery command above is
      the documented fix.
- [ ] A theme pinned with `/theme` is what a family would not pick for the terminal behind the
      multiplexer: pin a variant if the family picks the wrong one.

## The setup wizard

- [ ] `vx setup` ends with the theme list, after the questions about the Extras, with the same swatches.
- [ ] Esc on it finishes the wizard and writes no theme file on a fresh machine.
- [ ] Choosing one writes `extends` to the file `VELOX_THEME` names, and leaves any comments in it.
