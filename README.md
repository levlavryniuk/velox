# velox

A pi-inspired coding agent in Rust: a small headless Core, everything else is a plugin.

Planning lives in the `wayfinder:map` issue. Vocabulary: [CONTEXT.md](CONTEXT.md). Agent rules: [AGENTS.md](AGENTS.md).

## Try it (work in progress)

velox is being built slice by slice. Today `velox -p` sends a prompt to an OpenAI-compatible endpoint or to Claude, lets the model read, write and edit files with the `files` plugin and run commands with the `shell` plugin, and prints the final answer.

The first time you run `velox` in a terminal with no config, the setup wizard starts: pick a provider (OpenRouter and Ollama need no config; any other OpenAI-compatible endpoint asks for its URL), pick how to log in (an API key or a subscription), log in, and choose the default model and thinking level. `velox setup` runs it again whenever you like; it starts from your current choices and rewrites only what it owns (the `files` and `shell` entries, the provider's entry, `model` and `thinking`), so your comments and other entries stay as they are. One provider is enough to start; add more later with `/login` or in the config. Without a terminal (a script, `velox -p | cat`), a missing config exits `2` and points to `velox setup`.

The wizard writes `~/.config/velox/config.toml` (override with `VELOX_CONFIG` or `--config`), which you can also write by hand, here for a local [Ollama](https://ollama.com):

```toml
# The active model, as provider_id/model_id, and how hard it thinks (off, minimal, low, medium,
# high or xhigh; a model that does not support the level gets the nearest one it does).
model = "ollama/llama3.2"
thinking = "off"

# Plugins load in file order.
# `files` gives the model its read, write and edit tools.
[[plugin]]
id = "files"

# `shell` gives the model `bash`. Each plugin also adds a section to the system prompt, in this order.
[[plugin]]
id = "shell"

[[plugin]]
id = "openai-compat"

# One provider per endpoint. Without `models`, velox asks the endpoint (`GET <base_url>/models`).
[[plugin.config.providers]]
id = "ollama"
base_url = "http://localhost:11434/v1"
```

```sh
velox -p "Say hello in five words"
git diff | velox -p "Write a commit message for this"   # stdin comes first, then the argument
velox -p --model ollama/llama3.2 "hi"                  # model for this run only (must be listed)
velox -p -v "Add a --verbose flag to src/main.rs"      # -v: one stderr line per tool call
velox -p -c "Now add a test for it"                    # -c: continue the latest session of this directory
```

stdout is only the final answer; stderr stays empty unless something is wrong, or `-v` asks for the tool calls. Exit codes: `0` ok, `1` the run or a plugin failed (stdout empty), `2` usage or config error (config errors name the file and line). Unknown config keys are errors.

An endpoint that wants an API key says so with `requires_api_key = true` in its provider table; velox then sends the stored key as a bearer token (see [Credentials](#credentials-and-retries)).

`models` is optional: leave it out and velox lists what the endpoint serves (with the stored key, when `requires_api_key` is set), taking the context window, output limit and image support from the endpoint when it says. Name models yourself to offer only those. A model can also be given as a table to set its limits: `models = [{ id = "llama3.2", context_window = 131072, max_output = 8192 }]`.

## Claude

The `anthropic` plugin talks to Claude through the Messages API with an API key. Enable it and pick a model:

```toml
model = "anthropic/claude-sonnet-4-6"

[[plugin]]
id = "anthropic"
```

and log in with `/login`, which offers the key in `$ANTHROPIC_API_KEY` if you have exported one and asks for it otherwise. It is stored under the provider id in the credential store described below.

The model list is fetched from the API when velox starts, so new Claude models need no velox release; `anthropic/<id>` is any id the API lists. The API reports no prices, so velox ships a table of them, which the optional `[plugin.config]` keys can adjust (these are the defaults):

```toml
[plugin.config]
base_url = "https://api.anthropic.com"   # a proxy or gateway
cache_retention = "short"                 # "short" (5 minutes), "long" (1 hour) or "none"

# Cost rates in dollars per million tokens, replacing the built-in ones for a model and its
# dated snapshots. A model in neither table has no cost.
[plugin.config.prices.claude-sonnet-4-6.rates]
input = 3.0
output = 15.0
cache_read = 0.3
cache_write = 3.75
cache_write_1h = 6.0
```

Prompt caching is on by default. Thinking follows what the API says each model accepts (an effort level where it takes one, a token budget otherwise); there is no way to pick a level yet.

## OpenAI

The `openai` plugin talks to OpenAI models through the Responses API, and you log in with either an API key or your ChatGPT subscription (the plan Codex is included in):

```toml
model = "openai/gpt-6.1-sol"

[[plugin]]
id = "openai"
```

`/login` offers the choice. An API key (the one in `$OPENAI_API_KEY` is offered if you have exported it) goes to `api.openai.com`. The subscription signs in with your browser: velox shows a link, and the browser returns to `127.0.0.1:1455` when you are done. If that port is busy, velox uses OpenAI's registered fallback, `127.0.0.1:1457`. On a machine with no browser, open the link elsewhere and paste the address it ends up at into the prompt. Tokens renew themselves. The subscription goes to ChatGPT's Codex backend, which is not a documented public API and may change; its models cost nothing per token, so velox shows no cost for them.

OpenAI lists no model capabilities, so the model list is a snapshot built into velox (the subscription offers fewer models than the API). A model released after velox is added in the config; so are different endpoints (these are the defaults):

```toml
[plugin.config]
base_url = "https://api.openai.com/v1"                    # a proxy or gateway, for an API key
subscription_url = "https://chatgpt.com/backend-api/codex"
auth_url = "https://auth.openai.com"                      # the subscription's sign-in service
callback_port = 1455                                      # OpenAI's registered callback port

# Adds a model, or replaces the built-in one with the same id. Cost is dollars per million tokens.
[[plugin.config.models]]
id = "gpt-9"
context_window = 1000000
max_output = 128000
thinking_levels = ["low", "medium", "high"]   # none for a model that does not reason
vision = true
cost = { rates = { input = 2.0, output = 8.0, cache_read = 0.5 } }
```

Thinking levels follow what each model accepts, and the model's reasoning summary is shown as its thinking. Conversations are never stored on OpenAI's side.

## Credentials and retries

A provider that needs a key gets it from velox's credential store, `<data dir>/credentials.json` (the data dir is described under Sessions). Plugins never read the file; velox hands each provider its credential with every request. `velox setup` and `/login` write it for you. Without `/login` (print mode has none), write the file by hand, owner-readable only (`chmod 600`):

```json
{ "openrouter": { "api_key": "sk-or-..." } }
```

The keys are provider ids. Without a stored credential, `velox -p` exits `2` with `no credential for <provider>: run velox setup or /login in the TUI`. There is no environment-variable fallback at run time.

velox, not the provider, retries a request that fails with a rate limit, overload or network error. It does so only before the model has started answering, waiting the delay the service asked for or else doubling `base_delay`, never longer than `max_delay`. A key the provider rejects is renewed once, if the provider can renew it. Tune it with the optional top-level `[retry]` section (these are the defaults):

```toml
[retry]
attempts = 4        # tries per request, the first included; 1 never retries
base_delay = "2s"
max_delay = "60s"
```

When a request fails for good, the part of the answer that arrived is kept in the session as a message that ended in error, and the run fails. A conversation that no longer fits the model's context window ends the run with a hint to start a new session.

## Third-party plugins

A `[[plugin]]` entry with a `source` is a third-party plugin: velox starts the executable `<data dir>/plugins/<id>/bin/<bin>` as a subprocess and speaks the [plugin protocol](docs/protocol/README.md) to it over stdio. `<bin>` is the `bin` key of the source, else its `crate`. `velox plugin add` installs plugins there. A source can also be [linked](#linked-plugins).

```toml
[[plugin]]
id = "my-lint"
source = { crate = "velox-plugin-lint" }   # also: version, git, rev, tag, branch, bin
[plugin.config]                            # handed to the plugin at startup
level = "strict"
```

The `id` must be the one the plugin reports. A plugin that exits or breaks the protocol is disabled for the rest of the session, and its calls fail with the reason. velox kills the process when it exits.

### Managing them

```sh
velox plugin add velox-plugin-lint --version 0.2          # from crates.io
velox plugin add --git https://example.com/lint.git --tag v1 --bin lint
velox plugin update [id]    # build again from the saved source; no id updates them all
velox plugin remove <id>    # a first-party plugin is turned off instead (`enabled = false`)
velox plugin list           # id, source, installed version, enabled or not
```

`add` needs `cargo` and a config (run `velox setup` first). It runs `cargo install` into a root of its own, `<data dir>/plugins/<id>/`, so nothing lands in `~/.cargo/bin`. It then starts the plugin, checks that it speaks this velox's protocol, prints what it contributes (providers, tools, commands, hooks), asks for any config the plugin cannot start without, and appends the entry to the end of the plugin list. If a step fails, the install is deleted and the config is left as it was. `--bin` names the executable when the crate has several; without it, the crate's own or the only one is used. Without a terminal, a plugin that needs config fails and names the fields.

`update` builds the new version aside and starts it with the config the entry has, so a build that does not work leaves the old one in place. After a velox upgrade that changes the protocol's major version, a plugin that fails to load needs `velox plugin update`. `/reload` picks up what these commands change.

### Linked plugins

A linked plugin runs from where its source lives, so you edit it, run `/reload`, and the new version is live. Nothing is copied into the data directory, and `update` has nothing to do.

```sh
velox plugin new my-lint                                   # write a Rust plugin to ~/.config/velox/plugins/my-lint and link it
velox plugin add --path ~/code/my-lint [--bin lint]        # link a crate you already have
velox plugin add --command python3 ~/code/lint.py          # any executable that speaks the protocol
```

```toml
[[plugin]]
id = "my-lint"
source = { path = "/home/me/code/my-lint" }                # an absolute path; `bin` picks one of several executables

[[plugin]]
id = "py-lint"
source = { command = ["python3", "/home/me/code/lint.py"] }
```

A `path` is a crate that velox builds with `cargo build` every time it starts and on `/reload`, into one target directory (`<data dir>/plugins/.target`) that all linked plugins share, so the SDK compiles once and a rebuild only compiles what changed. If the build fails, the reload fails with cargo's errors and the plugin that was running keeps running; at startup, a plugin that does not build stops velox, so turn it off with `enabled = false` until it does. A `command` is run as written, with no build, in the directory velox runs in, so give absolute paths. It can be written in any language: it has to answer the [plugin protocol](docs/protocol/README.md) on stdin and stdout. `add` starts the plugin and checks the handshake before it writes the entry, and `remove` deletes only the entry, never your source.

`plugin new` needs a name of lowercase letters, digits, `-` and `_`; it is the plugin's id, its crate's and its executable's. `--dir` writes the crate somewhere else. If the first build fails, the crate is kept and `velox plugin add --path` links it once it builds. Relative paths in `--command` are not resolved against the config, and `--command` takes everything after it, so put it last.

## Sessions

Every run is saved as a session, one JSONL file per session, so a later run can pick up the conversation:

- `-c` continues the latest session of the current directory (a new one if there is none), `-r` lets you choose one of them, `--session <id>` continues a specific one (the id is in the file name), and `--no-session` keeps a run out of any file.
- A resumed session uses the model and thinking level it last used; `--model` overrides the model.
- A session is open in one velox process at a time; a second one is refused.
- A last line cut short by a crash is dropped with a warning on stderr.

Files live in `<data dir>/sessions/<working directory>/`. The data dir is `VELOX_DATA_DIR`, else `data_dir` in the config, else `$XDG_DATA_HOME/velox` (`~/.local/share/velox`; `~/Library/Application Support/velox` on macOS). `sessions_dir` in the config moves just the sessions.

## Skills and context files

velox reads both the way [pi](https://github.com/earendil-works/pi) does, and puts them in the system prompt after the plugins' sections.

- **Context files** (`AGENTS.md`): from each directory between the filesystem root and the working directory, plus `~/.config/velox/`, global first and the working directory last. In each directory the first of `AGENTS.override.md`, `AGENTS.md`, `CLAUDE.md` wins.
- **Skills** (`SKILL.md`, [Agent Skills format](https://agentskills.io)): `<cwd>/.velox/skills`, `.agents/skills` in the working directory and its ancestors up to the git root, `~/.config/velox/skills`, then `~/.agents/skills`. When two skills share a name, the earlier location wins and a warning names both.

Only each skill's name, description and path go into the prompt; the model loads the file with a plugin's `read` tool (or `bash`). Without either, skills are left out and velox warns. A skill with `disable-model-invocation: true` is not listed.

You can invoke a skill yourself by typing `/skill-name` and what you want done: velox sends the skill's instructions, then your text, as your message. This works for every skill, including the ones the model may not pick, and in print mode.

## Commands

Typing `/` in the interactive mode completes the commands: velox's own, the ones plugins add, and the skills. Completion is fuzzy, and Tab takes the highlighted one.

| Command | What it does |
|---|---|
| `/model` | Pick a model from every loaded provider, with its details beside the list, then its thinking level. Applies from the next request and is saved in the session. |
| `/thinking` | Pick the thinking level of the model in use. |
| `/new` | Start a new session; the screen is cleared and the old session stays in its file. |
| `/resume` | Pick an earlier session of this directory (one open in another velox is marked) and replace the screen with it. |
| `/amend` | Pick an earlier message of yours (newest first) and edit it; submitting discards that message and everything after it, then runs the agent again from the edit. Works while the agent is running, which it aborts. `Esc` `Esc` on an empty editor does the same. The discarded messages are removed from the session file and cannot be brought back. File changes the agent made are not undone. |
| `/login` | Pick a provider, and a way to log in when it has several, then answer what the provider asks: an API key (typed as dots; the one in the environment is offered first), or a page to sign in at, which velox opens in the browser. The credential is stored and the provider's models are listed again. `Esc` gives up. |
| `/logout` | Pick a provider you are logged in to and forget its credential. |
| `/reload` | Read the config again and run every plugin's handshake again: new tools, commands, models and skills apply from the next run. If anything fails, the old config and plugins are kept. |
| `/quit` | Leave velox. |

`/model`, `/thinking`, `/amend`, `/login` and `/logout` work while the agent is running; the first two apply to its next request. `/new`, `/resume` and `/reload` wait for it to finish. A plugin cannot take these names. When two plugins offer the same command, the one first in the config keeps it and a warning names both. A command that matches nothing is sent to the model as text, and print mode, which has no editor to complete in, takes only skills this way.
