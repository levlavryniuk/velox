# velox

A pi-inspired coding agent in Rust. A small headless Core owns the conversation; plugins supply tools, providers, commands, hooks and UI contributions. Front-ends are the interactive TUI and print mode.

## Start

Install from a checkout with `cargo install --path crates/velox`. Run `velox` in a terminal: the setup wizard enables the base `files` and `shell` plugins, offers a provider, asks you to log in if needed, and picks a default model. `velox setup` runs it again, preserving config it does not own. Linux and macOS are supported.

No config yet and no terminal? Run `velox setup` in a terminal first, or write the config described by `velox docs config`. Offline documentation never needs setup:

```sh
velox docs list
velox docs config
velox docs examples/rust-tool
```

The docs are embedded in the binary, not downloaded or extracted. Examples print their complete source files in fenced blocks with paths. `velox docs schema` prints the wire JSON Schema.

## Run

```sh
velox                                      # interactive TUI
velox -p "Explain this project"             # print mode
git diff | velox -p "Write a commit message"
velox -p -v "Add a test"                    # tool-call lines on stderr
velox -p -c "Now simplify it"               # continue this directory's latest session
velox --model anthropic/claude-sonnet-4-6    # override the configured model
velox -r                                   # pick a saved session
velox --session <id>                        # continue a specific session
velox -p --no-session "Say hello"           # do not persist
```

In print mode stdout is the final answer only. Failure leaves stdout empty. Exit codes: 0 success, 1 run or plugin failure, 2 usage/config/missing credential, 130 interrupted. Piped stdin comes before the prompt argument. Slash-prefixed text is literal except for skill invocations; plugin commands run only in the TUI. Dialogs in print mode return `cancelled`.

## Interactive commands

Type `/` for completion of reserved commands, plugin commands and skills. A reserved or plugin command hides a skill of the same name.

| Command | Purpose |
|---|---|
| `/model`, `/thinking` | Choose the model and thinking level for the next request. |
| `/login`, `/logout` | Store or forget a provider credential. Login stays a human act. |
| `/new`, `/resume` | Start a new session or select an earlier one of this directory. |
| `/amend` | Edit an earlier user message, discard everything after it, and run again. Also Esc twice on an empty editor. |
| `/reload` | Reload config, plugins, skills and context files. A failure keeps the old working state. |
| `/quit` | Exit. |

Input typed while the agent works is steering: it enters at the next tool-group or assistant-message boundary. Esc aborts a run. Amend aborts a running run before truncating the session; it does **not** undo file changes. `/new`, `/resume` and `/reload` wait for the run to finish.

Sessions are linear JSONL files under `<data dir>/sessions/`, grouped by working directory. One process may open a session at a time. A torn last line after a crash is dropped with a warning. Resuming restores its model and thinking level unless the CLI overrides the model.

## Extend

`velox docs sdk` describes Rust plugins. `velox docs protocol` describes raw stdio plugins in any language. Start with `velox plugin new my-tool`, edit the source under `~/.config/velox/plugins/my-tool/`, then ask the user to run `/reload`. A linked Rust plugin rebuilds incrementally. Plugins are trusted code, not sandboxed.

`velox docs skills` explains project instructions and skill discovery. The bundled `velox` skill is available as `/velox`, without installing any files.
