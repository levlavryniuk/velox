# Changelog

What changed in each release of velox and its plugin SDK (`velox-protocol`, `velox-plugin` and
`velox-sdk`, released together at the same version). A minor release may break a setup that
worked, and every such break has a **Breaking** line that says what to do. A patch release never
breaks one. This promise starts at 0.3.0, and earlier releases are not listed.

## Unreleased

- Images in tool output now show in [foot](https://codeberg.org/dnkl/foot), drawn with sixel.
  Under tmux they still need Ghostty or kitty.
- The `approval` Extra offers "Allow for this session" and "Always allow" for commands joined
  with `;`, `&&`, `||`, `|` or line breaks, remembering each one. An allowed `cargo test` and
  `tail` now also cover `cargo test 2>&1 | tail`.

## 0.4.2

- `vx stats` is easier to read: numbers line up on the right, bars compare models, tools and weeks
  at a glance, and titles, bars and zeros are coloured in a terminal. A column that has no values,
  such as the cost of models without rates, is left out. `--json` is unchanged.
- In a [herdr](https://herdr.dev) pane the TUI reports to herdr: velox is listed by name with its
  state, and herdr reopens the session after a server restart. There is nothing to install or
  set, and velox inside tmux does not report.

## 0.4.1

- A code block in an answer ends with a **[copy]** button: a click copies the block exactly as
  the agent wrote it, without the indentation and wrapping a selection picks up. The agent is
  told to put text you are meant to copy in a code block.
- `bash` no longer loses what a command printed when the command exits at once.
- A favourite model listed twice in the config is a warning instead of an error that stops velox;
  the first entry counts.
- `vx stats` summarises the sessions of the working directory: what a session, a run and a turn
  usually cost and take in tokens and time, and the models, thinking levels, tools and skills
  they used. `--json` prints a row for every session, run, turn, tool call and plugin entry, to
  explore with other tools; `vx docs stats` describes the fields.
- Every entry of a session file says when it was written, in `timestamp`. Sessions written
  before have no times in `vx stats`, and an older velox still reads the new files.
- `Ctrl+R` (`recover_draft`) puts back the draft the last `Ctrl+C` cleared, ahead of what was typed
  since.

## 0.4.0

- **Breaking:** `SseParser::push` and `SseParser::finish` in `velox-sdk` return a `Result`, and
  refuse a line or an event over 16 MiB with `SseTooLong`, which converts to a `ProviderError`.
  A plugin that calls them adds `?`, or handles the error and abandons the stream.
- A plugin that sends a line over 64 MiB without a newline ends its connection instead of
  growing velox's memory.
- A second `vx plugin add` or `vx plugin update` that starts while one is running refuses with a
  message instead of deleting the first one's build.
- The `approval` Extra asks before a `bash` command runs or a file outside the project is read
  or written, and remembers an allow once, for the session, or in its config. Turn it on with
  `vx plugin enable approval`.
- `PluginBuilder::on_config` in `velox-sdk` hands the plugin's config to a closure at every
  handshake, for state that is no contribution, such as what a hook goes by.
- The TUI tells the terminal whether velox is working, waiting on a dialog, done or failed
  (the Program Status Protocol, OSC 7501), and rings the bell when a run ends or a dialog opens
  while the terminal is not focused, which marks the window in tmux.
- A skill can be attached from anywhere in a message, not only at its start: `fix the parser
  /review` sends the skill's instructions ahead of the text, and the TUI completes the name.

## 0.3.0

- **Breaking:** the plugin protocol is 7.0, and velox refuses a plugin that speaks 6.x. A user
  `Message` holds `content` blocks instead of `text`, so images can ride in it. A Rust plugin
  built against `velox-sdk` older than 0.2.15 speaks 6.x: set its `velox-sdk` dependency to
  `"0.3"` and build it again. A plugin that speaks the protocol directly sends
  `"protocol": "7.0"` and reads a user message's `content`; see `vx docs protocol`.
- The plugin SDK crates are released with every velox release, at the same version.
