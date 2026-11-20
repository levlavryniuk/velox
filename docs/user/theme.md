# Theme

The TUI draws in the colours of a theme: a bundled one, with whatever personal overrides you put in `theme.toml`. Without the file it is Catppuccin, in the variant that suits your terminal. Pick another with `/theme` or in the setup wizard.

## The file

`~/.config/velox/theme.toml`, or the file `VELOX_THEME` names. `--config` and `VELOX_CONFIG` do not move it, and `config.toml` never holds colours, so print mode never reads it. A missing or empty file means the Catppuccin family. velox writes the file only when you [choose a theme](#choosing-a-theme), and then it changes `extends` and nothing else.

The file is read when the interactive front-end starts, before anything is drawn, and again on `/reload`. There is no file watching. A file that does not parse stops startup and names the file, line and column of every problem, with the choices that would have been valid.

### Reloading

`/reload` reads `theme.toml` again together with the keymap and the config, each on its own: one that fails never stops the others. A valid file applies at once to the live area and to everything drawn from then on. What is already in your scrollback keeps the colours it was drawn in, and velox does not clear or redraw it for the sake of a new theme.

A file that does not parse is reported with its problems and the theme in use stays, so a typo does not take the colours away mid-session. A missing file is the default theme.

`/reload` does not ask the terminal for its background again, so a theme family keeps the variant it was given at startup, and the background that velox gives back at exit is still the one it found before it changed anything.

## Choosing a theme

`/theme` opens a list of the bundled themes, and the setup wizard asks the same question as its last step, after the `peers` Extra. `/theme` works while the agent is working, as `/model` does: the run goes on and what it writes next is drawn in the new colours.

The list has a row for each variant, by family and with the dark variant before the light one: `Catppuccin Mocha`, `Catppuccin Latte`, `Dracula`, `Dracula Alucard`, and so on. Typing filters it by family and variant name. It opens on the variant you are using now, which for a family is the one your terminal's background chose.

- Each row ends with swatches of the theme's background, surface, text, accent, success, warning and error. The detail pane under the list shows the roles on the theme's surface, what choosing it saves (`extends = "catppuccin-latte"`), and what it does with the terminal's background and the card surface. Both are the theme **as you would get it**: your `[colors]` overrides are on top of every theme in the list. A colour that is the terminal's own, which is `default`, is labelled in the pane and shown as `··` in a row, not drawn.
- On a narrow terminal the swatches are cut from the right, and finally dropped, so that no label is cut.
- Moving the cursor only changes what the picker shows. Nothing is applied, saved, or sent to the terminal until you press Enter, and Esc leaves everything as it was.

Enter reads `theme.toml` again, checks it, and saves the variant you chose as `extends`, which pins that variant: it no longer follows your terminal's background. Only then is it applied, to the live area at once. Everything already in your scrollback keeps the colours it was drawn in. The overrides applied are the ones the file has now, so what you edited while the list was open counts.

Saving changes the value of `extends`, or adds the line when there is none, and nothing else: comments, spacing, your `[colors]` and any other content stay as they are. A missing file, and the directory above it, are created. A symlink is followed, so a file in your dotfiles repository stays one. The file is written beside itself and renamed over it.

If it cannot be saved, the theme in use stays and the reason is said:

- **The file is not valid.** The file, line and column of every problem are listed, and the file is not touched. Fix it, or choose again after `/reload` shows it is right.
- **The file changed while it was being saved.** velox compares the file with what it read just before it replaces it, and if it differs leaves it as it is, so your change is not lost. Choose again. A change in the instant between that check and the replacement cannot be told from outside, and is lost.
- **It could not be written.** The reason is the operating system's.

In the wizard, giving up on the theme question ends the wizard as normal, and with no file a fresh setup is the Catppuccin family. A file that is not valid is reported and the question is skipped. A theme that could not be saved is asked again. The wizard does not ask the terminal for its background, so it starts on the dark variant of a family.

`/theme` needs somewhere to save the choice: `VELOX_THEME`, or a home directory.

## Bundled themes

| Family | Dark variant | Light variant |
| --- | --- | --- |
| `catppuccin` (the default) | `catppuccin-mocha` | `catppuccin-latte` |
| `tokyo-night` | `tokyo-night-night` | `tokyo-night-day` |
| `gruvbox` | `gruvbox-dark` | `gruvbox-light` |
| `dracula` | `dracula-dark` | `dracula-light` (Alucard) |
| `nord` | `nord` | none |
| `rose-pine` | `rose-pine-main` | `rose-pine-dawn` |
| `one` | `one-dark` | `one-light` |
| `kanagawa` | `kanagawa-wave` | `kanagawa-lotus` |
| `everforest` | `everforest-dark` | `everforest-light` |
| `solarized` | `solarized-dark` | `solarized-light` |

A family with no light variant gives its dark one on every terminal. The colours are the upstream palettes'; the licences are credited in `crates/velox-terminal-ui/src/theme/bundled.rs`, next to how each palette's colours map to the keys below. Dracula and Nord have no tone between their text and their comments, so for those `muted` (Dracula Dark, Nord) or `dim` (Dracula Light) is the midpoint of the two nearest colours.

### Light and dark

When it starts, velox asks your terminal what its background colour is (the `OSC 11` query, which most modern terminals answer) and waits up to 150 ms for the answer. A background whose relative luminance is 0.5 or more is light, anything else is dark. A family then gives its light variant on a light terminal and its dark one otherwise, and the overrides in `[colors]` apply on top either way. A terminal that does not answer in time, or whose answer cannot be read, counts as dark.

A pinned variant ignores all this. So does a family with no light variant. velox asks once when it takes over the terminal at startup, so a change of your terminal's background later is picked up the next time you start velox. Terminal multiplexers may answer for themselves or not at all: under one, pin a variant if the family picks the wrong one.

## Format

An optional `extends` and an optional flat `[colors]` table. This is the whole format:

```toml
extends = "catppuccin"         # the default: a family, so Mocha or Latte by your terminal

[colors]
accent = "#f5c2e7"
error = "oklch(0.7 0.2 20)"
border = 238                   # a palette index
surface = "default"            # cards are not filled
```

- `extends` names a bundled theme, never another file, and there is no chaining. It names either a **family**, which leaves the choice between its dark and light variants to velox, or one **variant**, which pins that one. [Bundled themes](#bundled-themes) lists both.
- What you write in `[colors]` replaces that colour in the bundled theme and leaves the rest. Unknown keys, unknown names and values that are not colours are errors.

### Colours

Each value is one of:

| Written as | Means |
| --- | --- |
| `"#rrggbb"`, `"#rgb"` | an RGB colour |
| `"oklch(L C H)"` | an OKLCH colour: lightness from 0 to 1 or `70%`, chroma, hue in degrees. A colour outside the sRGB gamut is clipped to it |
| `"red"`, `"bright_red"` | one of the terminal's own 16 colours: `black`, `red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `white`, each also with a `bright_` prefix. They are lowercase |
| `238` | an entry 0 to 255 of the terminal's 256-colour palette. It is a TOML integer, not a string |
| `"default"` | the terminal's own foreground or background; for `surface`, no fill |

The terminal's own colours and palette entries follow your terminal's configuration, which is how a theme can follow it. RGB colours need a terminal that says it supports true colour with `COLORTERM=truecolor` (or `24bit`); without it velox approximates each one with the nearest of the 256-colour palette.

### Keys

The seven **roles** colour text by what it means. Plugins use roles too, so their output follows your theme.

| Key | Colours |
| --- | --- |
| `text` | ordinary text |
| `accent` | headings, names, keywords, the answer marker |
| `muted` | secondary information |
| `dim` | barely-there text |
| `success`, `warning`, `error` | something went well, needs attention, failed |

Two keys are not roles:

| Key | Colours |
| --- | --- |
| `surface` | what cards are filled with, edge to edge, padding included |
| `background` | the terminal's background, while velox has the terminal. See [The terminal's background](#the-terminals-background) |

A few named **parts** of the TUI have a colour of their own. Until you set one, it takes the colour its role ended up with, your overrides included:

| Key | Colours | Until set, as |
| --- | --- | --- |
| `prompt` | the `>` before your message, and before a picker's filter | `accent` |
| `pointer` | the `▸` on a picker's row and on a confirmation's answer | `accent` |
| `border` | rules and the separators between things: table lines, quote bars, the footer's dots | `muted` |
| `code_comment` | comments in code blocks | `dim` |
| `code_string` | strings in code blocks | `success` |
| `code_constant` | numbers and constants in code blocks | `warning` |
| `code_keyword` | keywords in code blocks | `accent` |

Bold, italic, underline and strikethrough are not themeable: they stay as they are.

## The terminal's background

The theme's `background` is the colour of the whole terminal, not just of what velox draws on. When velox starts it asks the terminal what its background is (see [Light and dark](#light-and-dark)), remembers it, and sets the terminal's background to the theme's with `OSC 11`. It gives the remembered background back:

- before your editor (`Ctrl+E`) or the pager has the terminal, so that they see your own background, not the theme's;
- before velox stops because it was asked to, for example by `kill -TSTP` or by your shell's job control;
- when velox exits, including when it is ended by `SIGTERM`, `SIGHUP` or a `SIGINT` from outside the terminal, and when it stops on an error or a panic.

When velox gets the terminal back from your editor, the pager or a stop, it asks for the background again, so a change you made meanwhile is respected, and a theme family chooses its variant again. The same goes for a `SIGCONT` that did not follow a stop of velox's own, which means something else stopped it: it takes the terminal again and draws everything again.

`Ctrl+Z` is not a stop in velox: in the TUI it is only a key, as raw mode makes every key. A stop comes from outside, and an editor or pager you suspend with `Ctrl+Z` suspends velox with it.

A `SIGTERM` or `SIGHUP` that comes while your editor or the pager has the terminal takes effect when it exits. A `SIGINT` that comes then is theirs: it is the Ctrl+C you pressed in the editor or the pager, which reaches every program of the job, and velox does not end because of it.

If velox could not learn the terminal's background, it gives back the terminal's default with `OSC 111` instead. That also discards a background that a program had set for itself.

### Transparency

`background = "default"` leaves the terminal's background alone. velox then writes nothing to change it, so a transparent or image background stays as it is. If a [reload](#reloading) changes a coloured background to `default`, velox gives the remembered background back once and leaves it from then on.

Cards are filled with `surface` whatever `background` is: for them to be transparent too, set `surface = "default"` as well.

A terminal palette colour has no value velox can send, so `background = "red"` or `background = 236` do the same as `"default"`: the terminal's background is left alone. Use a hex or OKLCH colour to set it.

### What this can and cannot do

Setting the background is best effort. A terminal that ignores `OSC 11` keeps its own background and velox draws its colours on it. Terminal multiplexers may keep the sequences to themselves, answer for themselves or pass them on only in part, and neither side says whether a set worked. velox sends it anyway and always tries to give the background back, but cannot promise it.

The signals are handled without writing to the terminal inside the signal handler: it only notes the signal, and everything else is done by velox afterwards. The background cannot be given back when velox is killed (`SIGKILL`), when the machine loses power, when the process aborts or when the connection to the terminal breaks. If your terminal is left with velox's background, this puts it back to the terminal's default:

```sh
printf '\033]111\033\\'
```

## What is not themed yet

The `vx -r` session picker uses your theme's colours but leaves the terminal's background alone, and the setup wizard draws in Catppuccin Mocha whatever your theme says: only its theme list shows the other themes' colours.

## Trying it on your terminal

The tests use a virtual terminal. `docs/manual-tests/theme.md` in the repository is a checklist for trying the theme, the background and `/theme` on a real terminal and in a multiplexer.
