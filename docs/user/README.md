# velox

velox is a terminal coding agent written in Rust. A small headless Core runs the conversation; tools, providers, commands and hooks come from plugins, in Rust or any language that can speak the protocol. Inspired by [pi](https://pi.dev). Front-ends are the interactive TUI and print mode.

## Start

Install the latest release:

```sh
cargo install --locked --git https://github.com/levlavryniuk/velox --tag latest velox-agent
```

Run `vx` in a terminal: the setup wizard enables the base `files` and `shell` plugins, offers a provider, asks you to log in if needed, picks a default model, offers the opt-in `peers`, `web`, `questionnaire`, `subagents` and `approval` Extras (off by default), and ends by asking which [theme](theme.md) to draw in. `vx setup` runs it again, preserving config it does not own. `vx update` installs the latest release over the one you have (the same `cargo install` as above); `vx plugin list` then shows any Extra it brought. Linux and macOS are supported.

The `files` plugin gives the agent `read`, `write` and `edit`. `edit` and `write` refuse to change an existing file the session has not `read`, or that changed since the session last read or wrote it (a formatter, an editor, a peer); the agent has to `read` it again first. A new session, including `/resume` and `/amend`, starts with nothing read. Changes made through `shell` are not tracked for stale-write protection. The three open only regular files of at most 16 MiB: they refuse a directory, a device or a FIFO, and tell the agent to look into a bigger file with shell commands instead.

The `peers` Extra tells the agent when a file it has read or written changes: once per read, at a tool-result boundary or before the next run if the session was idle. It never starts a run. A notice names the Peer and its topic (the first line of its first user message) when the new content matches that Peer's `edit` or `write` journal; otherwise it says the change was not from a Peer's edit or write. The session's own `bash` changes are not announced unless another Peer's journal claims them. An unreadable path is named in the notice without preventing checks of other files. No files are locked, and a fresh `read` is still required before writing.

Each session gets a two-word handle in the footer, restored on resume. Tracking comes from session history, so amend drops discarded reads. Attribution groups sessions by checkout (worktrees stay separate), without requiring Peers to still be running. Journals live under `<data dir>/plugin-data/peers/journal/<repo-hash>/`; files untouched for 24 hours are pruned. Without a data directory, change notices still work but cannot name Peers. The Extra needs `files`; without it, it warns once and stays inactive. Enable it with `vx plugin enable peers`, `vx setup` or a `[[plugin]]` entry with `id = "peers"`.

The `web` Extra gives the agent `web_search` and `web_read`: it searches the web and reads pages, PDFs and images, through free third-party web services where it has to. It needs `files`. Enable it with `vx plugin enable web`, `vx setup` or a `[[plugin]]` entry with `id = "web"`; `vx docs config` says what it sends where and how to let it reach your own network.

The `questionnaire` Extra gives the agent `ask_user_question`: when a decision is yours to make, it puts one to four multiple-choice questions to you in one dialog. Each question also takes a typed answer and a note, and you can leave questions blank or decline them all. The terminal UI draws it in the editor's place, a tab per question: number keys answer, Type something takes your own words, and the cancel key pressed twice declines (see [Keybindings](keybinds.md)). The tool is offered only where the front-end draws questionnaires, so never in print mode. Enable it with `vx plugin enable questionnaire`, `vx setup` or a `[[plugin]]` entry with `id = "questionnaire"`.

The `subagents` Extra gives the agent `subagent`: it hands a broad search to a scout, or a review of a change to a reviewer, each a separate `vx` with its own context that sends back only its answer, so the reading stays out of your session. Subagents only read, and they spend on your model too, unless `/subagents` gives an agent a model of its own. Enable it with `vx plugin enable subagents`, `vx setup` or a `[[plugin]]` entry with `id = "subagents"`; `vx docs config` says more.

The `approval` Extra asks you before the agent runs a `bash` command or uses a file outside the project, so a prompt-injected file or web page can't run commands behind your back. You allow a call once, for the session, or always, or deny it; typing an answer instead denies it and tells the agent what you typed. In print mode and in subagents, where nobody can answer, only what its config allows runs. Enable it with `vx plugin enable approval`, `vx setup` or a `[[plugin]]` entry with `id = "approval"`; `vx docs config` says what an allow covers.

No config yet and no terminal? Run `vx setup` in a terminal first, or write the config described by `vx docs config`. Offline documentation never needs setup:

```sh
vx docs list
vx docs config
vx docs examples/rust-tool
```

The docs are embedded in the binary, not downloaded or extracted. Examples print their complete source files in fenced blocks with paths. `vx docs schema` prints the wire JSON Schema.

## Run

```sh
vx                                      # interactive TUI
vx -p "Explain this project"             # print mode
git diff | vx -p "Write a commit message"
vx -p -v "Add a test"                    # tool-call lines on stderr
vx -p -c "Now simplify it"               # continue this directory's latest session
vx --model anthropic/claude-sonnet-4-6    # override the configured model
vx -r                                   # pick a saved session
vx --session <id>                        # continue a specific session
vx -p --no-session "Say hello"           # do not persist
vx --session-file ./agent.jsonl          # use (or start) the session in this file
```

`--session-file <path>` uses the session in that file, wherever it is, and starts one there when it does not exist; in the TUI it opens like any resumed session. Such a file is not listed by `vx -r` or `/resume` unless it lives in the sessions directory. A session is open in one velox process at a time. Resuming one that another process has open (`vx -c`, `vx --session`, `vx -r`, `/resume`) starts a **fork** instead: a new session holding a copy of what the other has so far, with a warning that names it. The two then go their own ways and never write to the same file. The picker marks such a session `in use elsewhere`. Amending a fork cannot put back files that `edit` and `write` changed before the fork; the amend warning lists them.

In print mode stdout is the final answer only, and failure leaves it empty. With `--json`, stdout is instead one JSON line per message added to the conversation (user, assistant and tool result), in the session file's `Message` form, written as each is added, so a failed run leaves the lines of what it got done; the exit code is still the outcome. `--thinking <level>` sets the run's thinking level, clamped to what the model supports, and `--append-system-prompt <text>` adds text after the usual system prompt. Exit codes: 0 success, 1 run or plugin failure, 2 usage/config/missing or rejected credential, 130 interrupted. Piped stdin comes before the prompt argument. Slash-prefixed text is literal except for skill invocations; plugin commands run only in the TUI. Dialogs in print mode return `not_shown`, and tools that ask the user are not offered.

The TUI tells the terminal what it is doing with the [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status) (OSC 7501): `working` during a run, `blocked` while a plugin's dialog waits for you, `done` or `error` when the run ends, and `idle` at the start or after you abort. A terminal that shows it, such as Rex, can mark the tab; one that does not know it ignores it. When a run ends or a dialog opens while the terminal is not focused, velox also rings the bell, which is what marks the window in tmux. tmux drops the reports, and needs `focus-events on` for the bell.

In a [herdr](https://herdr.dev) pane the TUI also reports to herdr itself; there is nothing to install or set. herdr lists it as `velox` with its state: `idle`, `working` or `blocked`, where a run that ended or failed is `idle`. After a herdr server restart, herdr reopens the session that was open in the pane, which is the one `/new` or `/resume` last switched to, with the config file velox was started with. Other flags, such as `--model`, are not carried over: the session keeps the model it last used. A session that is not saved (`--no-session`) is not reopened. To stop herdr reopening sessions, set `resume_agents_on_restore = false` under `[session]` in herdr's config. velox inside tmux inside herdr does not report, since every tmux window would claim the same herdr pane, and neither does print mode, so a subagent leaves the pane's status alone.

## Providers from the command line

```sh
vx login [provider]       # log in; adds Anthropic, OpenAI, OpenRouter or Ollama to the config first
vx logout [provider]      # forget a stored credential
vx models [--provider id] [--json]
vx doctor                 # what is set up, what is wrong, and the command that fixes it
vx completions zsh        # also bash and fish; generate it again after the config changes
```

Without a provider name, `login` and `logout` ask you to choose. Without a terminal, `vx login anthropic` takes an exported `ANTHROPIC_API_KEY` and asks nothing; a login that needs a browser or a typed key needs a terminal. `vx models` lists each loaded provider's models with context window, thinking levels and cost rates; `--json` is for scripts.

Exit codes of these commands: 0 success, 1 something failed (`doctor` found a problem, a plugin did not load, a provider could not be reached), 2 usage, config or credential error (`models` exits 2 and names `vx login <provider>` when a provider needs a login).

## What your sessions took

```sh
vx stats                  # a summary of the sessions of this working directory
vx stats --json           # everything, as JSON lines for jq, DuckDB, pandas and the like
```

`vx stats` reads the saved sessions of the working directory and prints what a session, a run and a turn usually cost and take in tokens and time, then the models, the thinking levels, where the money went, the tools with their failed calls, the skills, how runs ended and each week. `--json` prints a row for every session, run, turn, tool call and plugin entry instead. [Statistics](stats.md) (`vx docs stats`) describes both, and what the numbers cannot see.

## Interactive commands

Type `/` for completion of reserved commands, plugin commands and skills. A reserved or plugin command hides a skill of the same name.

| Command | Purpose |
|---|---|
| `/model`, `/thinking` | Choose the model and thinking level for your next message. Choosing stages the selection, it does not change the run in progress; choosing a model is one step. |
| `/login`, `/logout` | Store or forget a provider credential. `/login` also lists the providers the config does not have yet, and enabling one writes it to the config and reloads. Login stays a human act. |
| `/new`, `/resume` | Start a new session or select an earlier one of this directory. |
| `/amend` | Edit an earlier user message, discard everything after it, and run again. Also Esc twice on an empty editor. |
| `/reload` | Reload config, plugins, skills and context files, `keybinds.toml` and `theme.toml`. A failure keeps the old working state; the keymap, the theme and the config reload independently. |
| `/keymap` | Show the keys in effect, Focus by Focus, in the pager. See `vx docs keybinds`. |
| `/theme` | Choose the colours velox draws in from the bundled themes, even while the agent works. The choice is saved in `theme.toml` and applies at once. See `vx docs theme`. |
| `/quit` | Exit. |

A model or thinking level you choose is **staged** for your next message: the footer shows it as `next: <model> (<level>)` beside the one in use until a run takes the message it was sent with, so a response never changes model halfway through. Messages you steer a run with carry the staged selection, are taken together at the next boundary, and the latest one's selection is used for them all. Choosing alone never submits, steers or interrupts, and a level the model cannot run shows as the nearest it can, with what you asked for beside it. `/new` keeps what is staged and `/resume` drops it.

Input typed while the agent works is steering: it enters at the next tool-group or assistant-message boundary. Esc aborts a run. Amend aborts a running run before truncating the session. It puts back the files that `edit` and `write` changed in the discarded turns (created files are deleted), and leaves alone any file changed outside the session since, such as by you, a peer or a formatter. It does not revert what `bash` did: the commands are listed in a warning instead. An amend cannot be undone. `/new`, `/resume` and `/reload` wait for the run to finish.

Sessions are linear JSONL files under `<data dir>/sessions/`, grouped by working directory. They are created readable by you alone (mode 0600, in directories only you can open), as are the `files` plugin's before-images and the `peers` journals, since they hold tool output and file contents. One process may open a session at a time. A torn last line after a crash is dropped with a warning. Resuming restores its model and thinking level unless the CLI overrides the model.

The TUI saves the unsent draft for each session after typing pauses for 400 ms, and restores it when that session is resumed, even if no message was sent yet. The draft, with any images pasted into it, is a private JSON `.draft` file beside the session file; submitting or clearing the draft removes it. Pressing Ctrl+C twice to quit keeps the draft that the first press cleared. The most recent edits can still be lost if power fails before the delay expires. Drafts are not saved with `--no-session`; a fork starts with its own empty draft rather than copying the open session's draft.

## Extend

`vx docs sdk` describes Rust plugins. `vx docs protocol` describes raw stdio plugins in any language. Start with `vx plugin new my-tool`, edit the source under `~/.config/velox/plugins/my-tool/`, then ask the user to run `/reload`. A linked Rust plugin rebuilds incrementally. Plugins are trusted code, not sandboxed.

`vx docs skills` explains project instructions and skill discovery. The bundled `velox` skill is available as `/velox`, without installing any files.
