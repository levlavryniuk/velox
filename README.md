# velox

A pi-inspired coding agent in Rust: a small headless Core, everything else is a plugin.

Planning lives in the `wayfinder:map` issue. Vocabulary: [CONTEXT.md](CONTEXT.md). Agent rules: [AGENTS.md](AGENTS.md).

## Try it (work in progress)

velox is being built slice by slice. Today `velox -p` sends a prompt to a keyless OpenAI-compatible endpoint, lets the model read, write and edit files with the `files` plugin and run commands with the `shell` plugin, and prints the final answer. There is no setup wizard yet, so the config is hand-written.

`~/.config/velox/config.toml` (override with `VELOX_CONFIG` or `--config`), here for a local [Ollama](https://ollama.com):

```toml
# The active model, as provider_id/model_id.
model = "ollama/llama3.2"

# Plugins load in file order.
# `files` gives the model its read, write and edit tools.
[[plugin]]
id = "files"

# `shell` gives the model `bash`. Each plugin also adds a section to the system prompt, in this order.
[[plugin]]
id = "shell"

[[plugin]]
id = "openai-compat"

# One provider per endpoint; models are listed by hand for now.
[[plugin.config.providers]]
id = "ollama"
base_url = "http://localhost:11434/v1"
models = ["llama3.2"]
```

```sh
velox -p "Say hello in five words"
git diff | velox -p "Write a commit message for this"   # stdin comes first, then the argument
velox -p --model ollama/llama3.2 "hi"                  # model for this run only (must be listed)
velox -p -v "Add a --verbose flag to src/main.rs"      # -v: one stderr line per tool call
velox -p -c "Now add a test for it"                    # -c: continue the latest session of this directory
```

stdout is only the final answer; stderr stays empty unless something is wrong, or `-v` asks for the tool calls. Exit codes: `0` ok, `1` the run or a plugin failed (stdout empty), `2` usage or config error (config errors name the file and line). Unknown config keys are errors.

A model can also be given as a table to set its limits: `models = [{ id = "llama3.2", context_window = 131072, max_output = 8192 }]`.

## Third-party plugins

A `[[plugin]]` entry with a `source` is a third-party plugin: velox starts the executable `<data dir>/plugins/<id>/bin/<bin>` as a subprocess and speaks the [plugin protocol](docs/protocol/README.md) to it over stdio. `<bin>` is the `bin` key of the source, else its `crate`; `velox plugin add` (not built yet) installs plugins there, so for now you put the executable in place yourself.

```toml
[[plugin]]
id = "my-lint"
source = { crate = "velox-plugin-lint" }   # also: version, git, rev, tag, branch, path, bin
[plugin.config]                            # handed to the plugin at startup
level = "strict"
```

The `id` must be the one the plugin reports. A plugin that exits or breaks the protocol is disabled for the rest of the session, and its calls fail with the reason. velox kills the process when it exits.

## Sessions

Every run is saved as a session, one JSONL file per session, so a later run can pick up the conversation:

- `-c` continues the latest session of the current directory (a new one if there is none), `--session <id>` continues a specific one (the id is in the file name), and `--no-session` keeps a run out of any file.
- A resumed session uses the model it last used; `--model` overrides it.
- A session is open in one velox process at a time; a second one is refused.
- A last line cut short by a crash is dropped with a warning on stderr.

Files live in `<data dir>/sessions/<working directory>/`. The data dir is `VELOX_DATA_DIR`, else `data_dir` in the config, else `$XDG_DATA_HOME/velox` (`~/.local/share/velox`; `~/Library/Application Support/velox` on macOS). `sessions_dir` in the config moves just the sessions.

## Skills and context files

velox reads both the way [pi](https://github.com/earendil-works/pi) does, and puts them in the system prompt after the plugins' sections.

- **Context files** (`AGENTS.md`): from each directory between the filesystem root and the working directory, plus `~/.config/velox/`, global first and the working directory last. In each directory the first of `AGENTS.override.md`, `AGENTS.md`, `CLAUDE.md` wins.
- **Skills** (`SKILL.md`, [Agent Skills format](https://agentskills.io)): `<cwd>/.velox/skills`, `.agents/skills` in the working directory and its ancestors up to the git root, `~/.config/velox/skills`, then `~/.agents/skills`. When two skills share a name, the earlier location wins and a warning names both.

Only each skill's name, description and path go into the prompt; the model loads the file with a plugin's `read` tool (or `bash`). Without either, skills are left out and velox warns. A skill with `disable-model-invocation: true` is not listed.
