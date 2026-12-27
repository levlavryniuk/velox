# Keybindings

Every key velox responds to can be rebound, added to or turned off in a personal `keybinds.toml`. Without the file, the defaults below apply. Run `/keymap` to see the keys in effect right now.

## The file

`~/.config/velox/keybinds.toml`, or the file `VELOX_KEYBINDS` names. `--config` and `VELOX_CONFIG` do not move it, and `config.toml` never holds keys, so print mode and other front-ends never read them. A missing file means the defaults, and velox never writes it.

The file is read once, before anything is drawn, by the interactive front-end, the `vx -r` session picker and the setup prompts alike. A file that does not parse stops startup and names the file, line and column of every problem. `/reload` reads it again and swaps the keymap in whole or not at all: a file with a problem keeps the keymap in use and says why, and `/keymap` shows that error until a reload succeeds. The keymap and `config.toml` reload independently, so a problem in one never stops the other.

## Format

One table per Focus (what is receiving keys). Inside it, an action's id maps to one key or a list of keys. This is the whole format:

```toml
[draft]
external_editor = "ctrl+e"

[input]
line_end = "end"                  # drops ctrl+e's old meaning, keeps end
word_left = ["alt+left", "alt+b"]

[app]
cycle_thinking = []               # disabled: no key does it

[[app.select_model]]
model = "anthropic/claude-sonnet-4"
level = "high"                    # optional
keys = "alt+1"

[[app.set_thinking]]
level = "high"
keys = "alt+h"

[[app.run_command]]
command = "todo"                  # without the slash
args = "list"                     # optional
keys = ["ctrl+t"]
```

- What you write for an action **replaces** its default keys. `[]` turns the action off. An action you do not mention keeps its defaults.
- A key you claim **takes** that key from the default action that had it, in the same Focus; that action keeps its other keys. Two claims of yours on one key in one Focus are an error.
- Many keys may do one action, never many actions one key.
- Disabling or rebinding an action removes every way to it: there are no hidden fallbacks.
- Each problem is reported with its place: an unknown Focus, an unknown action, a key that does not parse, an uppercase letter, a key that types text outside `confirm`, a malformed model, a bad thinking level, a duplicate claim.

### Parameterized bindings

`run_command`, `select_model` and `set_thinking` live in `[app]`, have no default keys, and are an array of tables, each with its own `keys`.

- `run_command` runs a reserved Command, a plugin's or a skill, as if you had typed `/command args` and pressed Enter, but leaves your draft and its history alone. A busy Command runner gives its usual notice.
- `select_model` stages `provider_id/model_id`, at `level` if you give one, for your next message, like choosing it in the model picker. `set_thinking` stages a thinking level.

A model or Command that is not there right now (a plugin is disabled, a provider unlisted) is not a mistake in the file: the key shows a notice and does nothing, and `/keymap` marks the binding unavailable.

## Keys

One stroke, written `modifier+modifier+key`.

- Modifiers are `ctrl`, `alt`, `shift` and `super`, in any order and case. They must match **exactly**: `ctrl+e` does not fire on Ctrl+Alt+E.
- Keys are letters, digits and symbols as they are (`"!"`), `enter`, `escape`, `tab`, `backspace`, `delete`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`, `insert`, `space`, `f1` to `f12`.
- Letters are lowercase, and shift is spelled out: `shift+e`, never `"E"`. BackTab is `shift+tab`.
- Keys match literally, with no keyboard-layout translation. Whether `shift+1` or `ctrl+shift+1` ever arrives depends on what your terminal reports.
- A key that types text (no modifier, or only `shift`) can be bound only in `confirm` and `questionnaire`: elsewhere it would break typing and filtering. While you write an answer in a questionnaire, such a key types before the questionnaire sees it. Pasted text never passes through keybindings.
- Releasing a key does nothing anywhere. A key held down repeats as presses, which count neither towards nor against a second press.
- Some actions need two presses: `clear_or_quit` quits on the second, `amend` opens the Amend picker on the second, and in a questionnaire `dialog.cancel` declines the questions on the second. A press counts when it is a fresh press of any of the action's keys right after the first; any other key in between starts over, and does what it always does.

## Routing

A key is looked up in the Focuses of what is on screen, innermost first.

| Surface | Focuses, innermost first |
|---|---|
| Main draft | `completion` (only while candidates show), `draft`, `input`, `app`, `conversation` |
| Plugin form, setup prompt form | `input`, `dialog`, `conversation` |
| Model picker | `model_picker`, `picker`, `dialog`, `conversation` |
| Other pickers (`vx -r` too) | `picker`, `dialog`, `conversation` |
| Yes or no question | `confirm`, `dialog`, `conversation` |
| Questionnaire | `questionnaire`, `dialog`, `conversation` |
| Questionnaire, writing an answer in Type something | typing first, then `input`, `questionnaire`, `dialog`, `conversation` |
| Questionnaire, writing a note | typing first, then `input`, `dialog`, `conversation` |
| Setup waiting, nothing open | `dialog` |

An action that has nothing to do **declines**, and the key goes on to the next Focus out; an action that acts keeps the key. That is how Esc closes candidates, then leaves Amend, then aborts a run, how Up and Down move through candidates, then history, then rows of text, and how Ctrl+U clears a picker's filter and, once there is nothing to clear, scrolls. Declining is built into each action and is not configurable. A dialog is modal: it hides the `app` Focus, so a model key cannot fire behind a question, but the conversation behind it still scrolls. The setup prompts have no conversation, so `conversation` keys do nothing there. If no action takes a printable key, it is typed where there is text to type in.

In a questionnaire, the digits `1` to `9` are fixed rather than actions: a digit acts on the row of that number as `choose` (one answer) or `toggle` (several) would, and the digit of the Type something row moves there. While you write in that row, every key that types goes into the text first, digits and `n` included, and Up on its top line or Down on its bottom line leaves it. In a note, `input.submit` and `dialog.cancel` both close the note and keep what you wrote, so Esc there never starts a decline; empty the note to remove it.

## Default keys

This table is checked against the built-in defaults by a test. Actions marked `—` have no key by default (`/thinking` covers `open_thinking`; Ctrl+U scrolls, so `delete_to_line_start` is yours to bind).

| Focus | Action | Default keys | What it does |
|---|---|---|---|
| `completion` | `up` | `up` | Move up the candidates |
| `completion` | `down` | `down` | Move down the candidates |
| `completion` | `accept` | `tab` | Take the candidate under the cursor |
| `completion` | `dismiss` | `escape` | Hide the candidates until the text changes |
| `completion` | `accept_command_name` | `enter` | Take a command name that is only partly typed |
| `draft` | `external_editor` | `ctrl+e` | Edit the draft in your own editor |
| `draft` | `attach_image` | `ctrl+v` | Attach an image from the clipboard |
| `draft` | `amend` | `escape` | Leave Amend; on an empty idle draft, pressed twice in a row, open the Amend picker |
| `draft` | `recover_draft` | `ctrl+r` | Put back the draft the last clear took |
| `draft` | `history_prev` | `up` | Recall an older message, from the top row of the draft |
| `draft` | `history_next` | `down` | Recall a newer message, from the bottom row of the draft |
| `input` | `submit` | `enter` | Send the draft |
| `input` | `newline` | `shift+enter`, `alt+enter`, `ctrl+j` | Start a new line |
| `input` | `left` | `left` | Move left |
| `input` | `right` | `right` | Move right |
| `input` | `up` | `up` | Move up a row |
| `input` | `down` | `down` | Move down a row |
| `input` | `word_left` | `alt+left`, `ctrl+left`, `alt+b` | Move a word left |
| `input` | `word_right` | `alt+right`, `ctrl+right`, `alt+f` | Move a word right |
| `input` | `line_start` | `home`, `ctrl+a` | Move to the start of the line |
| `input` | `line_end` | `end` | Move to the end of the line |
| `input` | `delete_back` | `backspace` | Delete the character before the cursor |
| `input` | `delete_forward` | `delete` | Delete the character after the cursor |
| `input` | `delete_word_back` | `ctrl+w`, `alt+backspace` | Delete the word before the cursor |
| `input` | `delete_to_line_start` | — | Delete to the start of the line |
| `input` | `delete_to_line_end` | `ctrl+k` | Delete to the end of the line |
| `app` | `clear_or_quit` | `ctrl+c` | Clear the draft and leave Amend; pressed twice in a row, quit |
| `app` | `interrupt` | `escape` | Abort the run, else cancel the running command |
| `app` | `page_tool_output` | `ctrl+o` | Open the last tool output in the pager |
| `app` | `open_models` | `ctrl+l` | Open the model picker |
| `app` | `open_thinking` | — | Open the thinking level picker |
| `app` | `cycle_model_next` | `ctrl+p` | Stage the next favourite model |
| `app` | `cycle_model_prev` | `ctrl+shift+p` | Stage the previous favourite model |
| `app` | `cycle_thinking` | `shift+tab` | Stage the next thinking level |
| `conversation` | `scroll_up` | `ctrl+u` | Scroll the conversation up half a screen |
| `conversation` | `scroll_down` | `ctrl+d` | Scroll the conversation down half a screen |
| `model_picker` | `toggle_favourite` | `ctrl+f` | Mark the model under the cursor as a favourite, or take the mark off |
| `picker` | `up` | `up`, `ctrl+p` | Move up |
| `picker` | `down` | `down`, `ctrl+n` | Move down |
| `picker` | `page_up` | `pageup` | Move a page up |
| `picker` | `page_down` | `pagedown` | Move a page down |
| `picker` | `choose` | `enter` | Take the entry under the cursor |
| `picker` | `delete_back` | `backspace` | Delete the last character of the filter |
| `picker` | `clear_filter` | `ctrl+u` | Clear the filter |
| `confirm` | `yes` | `y`, `shift+y` | Answer yes |
| `confirm` | `no` | `n`, `shift+n` | Answer no |
| `confirm` | `toggle` | `left`, `right`, `tab`, `shift+tab` | Move to the other answer |
| `confirm` | `choose` | `enter` | Give the answer under the cursor |
| `questionnaire` | `up` | `up`, `ctrl+p` | Move up a row |
| `questionnaire` | `down` | `down`, `ctrl+n` | Move down a row |
| `questionnaire` | `next_tab` | `tab`, `right` | Go to the next question, then to Submit |
| `questionnaire` | `prev_tab` | `shift+tab`, `left` | Go to the previous question |
| `questionnaire` | `choose` | `enter` | Answer with the row, finish a multi-select question, or submit |
| `questionnaire` | `toggle` | `space` | Tick the row of a multi-select question, or take the tick off |
| `questionnaire` | `note` | `n` | Write a note on the question, or on all of them from Submit |
| `dialog` | `cancel` | `escape`, `ctrl+c` | Give the question up |

Three defaults may surprise you. Ctrl+E opens the external editor rather than moving to the end of the line (End does that). Ctrl+Enter does not submit, because modifiers match exactly. Ctrl+U scrolls the conversation up, as in vim, rather than deleting to the start of the line; bind `delete_to_line_start` to a key if you want that.

## Scrolling and the mouse

Velox draws on the terminal's alternate screen and scrolls the conversation itself, so the editor and footer stay at the bottom while you read above them. Ctrl+U and Ctrl+D scroll half a screen up and down, wherever the cursor is in the draft and while a question or picker is open, and typing does not move the view. Scrolling back to the end follows the latest again, as does sending a message or clicking **↓ Jump to latest**. The mouse wheel scrolls too, and the scrollbar can be dragged.

Because the terminal no longer owns the scrollback, velox selects text itself: drag, double-click for a word, triple-click for a row. A selection is copied when you let go, through the terminal's clipboard support (OSC 52; tmux needs `set-clipboard on`). Most terminals let you hold Shift while dragging to use their own selection instead. When velox exits, the whole conversation is printed into your shell's scrollback.

A selection copies rows as they are drawn, indented and wrapped. To copy text exactly, click **[copy]** under a code block: it copies the block as the agent wrote it, through the same clipboard support. The agent is told to put text you are meant to copy, such as a message it wrote for you, in a code block.

## Images in tool output

In Ghostty, kitty and foot, an image in a tool result (a picture the agent `read`s, including one `web_read` downloaded) is drawn small inside its tool card: at most 12 rows tall and no wider than the card, in the image's own shape and never larger than its pixels. It scrolls and redraws like text. Ghostty and kitty draw it with Kitty Unicode placeholders, foot with sixel in 256 colours. There is no setting. Velox knows Ghostty and kitty from the environment (`TERM_PROGRAM=ghostty`, `TERM=xterm-kitty` or `KITTY_WINDOW_ID`), and foot from `TERM=foot` or else from the name the terminal gives when asked at start. Under tmux only Ghostty and kitty show images: velox asks tmux for the outer terminal and needs `allow-passthrough on` (or `all`); set `focus-events on` too, so that images that arrived while the window was hidden come back when you return to it. Every other terminal, the Ctrl+O pager, copied text and the conversation printed on exit show `[image png W×H]` instead.

## The external editor

`external_editor` (Ctrl+E) opens your unsent draft in `$VISUAL`, or else `$EDITOR`; nothing is configured in velox. The value is split into words the way a shell would, without running one, so `code --wait` and quoted paths work. The draft is written as `draft.md` in a private directory of the OS temp directory, and the editor must block until it exits. Closing it normally puts the text back in the input without sending it; an editor that fails, a deleted file or text that is not valid UTF-8 leaves your draft as it was and says where a copy is. Ctrl+C belongs to the editor while it runs.

## Pasting images

`attach_image` (Ctrl+V) reads an image from the system clipboard (Wayland, X11 or macOS) and puts an `[image N]` token in the draft at the cursor. The image is converted to PNG and scaled to at most 1568 px on its longest side, like a file the agent reads. Numbers count up from 1 and never change or get reused within a draft. A token is plain text: move it, edit it or delete it, and an image whose token is gone is not sent. A token with no image behind it is sent as text. Sending, steering and amending carry the images, each right after its token, and the draft keeps them across a restart.

Ctrl+V does nothing, with no message, when the clipboard holds no image, cannot be read, or takes longer than 2 seconds. Your terminal's own paste key still pastes text. On Linux only `image/png` is read, so a source that offers only JPEG pastes nothing.

## Terminal limits

Velox reports what it is told; it cannot detect what a terminal or a multiplexer swallows. The defaults work wherever the terminal reports the key. Nothing is validated against this, and unreachable bindings are yours to change.

- **`shift+enter`** needs a terminal that reports it (Kitty protocol or modifyOtherKeys). Elsewhere it arrives as a plain line feed, which is why `ctrl+j` is also a `newline` default.
- **`ctrl+shift+<letter>`**, such as `cycle_model_prev` (`ctrl+shift+p`), arrives as the plain Ctrl letter without enhanced key reporting, for example in tmux without `extended-keys`. There, Ctrl+P cycles forward.
- **`super`** reaches velox only with the Kitty keyboard protocol, and often not even then, because the operating system takes it first.
- **`alt+`** keys need your terminal to send Option as Meta (macOS Terminal and iTerm2 have a setting for it) before they arrive.
- **Legacy aliases:** without enhanced reporting a terminal sends Tab, Enter, Escape and Backspace as the same bytes as Ctrl+I, Ctrl+M, Ctrl+[ and Ctrl+H, so those pairs cannot be told apart.
- **Multiplexers** take their prefix key first (Ctrl+B in tmux, Ctrl+A in screen) and may take others; velox never sees them. Defaults avoid prefixes except `line_start`'s Ctrl+A, which also has `home`.
- Setting `tmux`'s `extended-keys` option on makes it forward the enhanced reports above, `allow-passthrough on` lets images in tool output through, and `focus-events on` brings them back after you switch windows or reattach.

### What is promised

Unix only (macOS and Linux). Defaults work where the terminal reports the key, except that `shift+enter` and `ctrl+shift+p` degrade as above. The external editor works with any editor that waits until you are done and looks after its own terminal. There is no promise for Windows, for graphical editors without a wait flag, for `super` bindings, or for arbitrary key combinations.
