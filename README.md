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
```

stdout is only the final answer; stderr stays empty unless something is wrong, or `-v` asks for the tool calls. Exit codes: `0` ok, `1` the run or a plugin failed (stdout empty), `2` usage or config error (config errors name the file and line). Unknown config keys are errors.

A model can also be given as a table to set its limits: `models = [{ id = "llama3.2", context_window = 131072, max_output = 8192 }]`.
