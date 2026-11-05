# Configuration

One global TOML file: `--config <path>` overrides `VELOX_CONFIG`, which overrides `~/.config/velox/config.toml`. There is no project config. Unknown keys are errors, with the file and line. Edit it as text, then ask the user to run `/reload`.

## Complete minimal config (local Ollama)

```toml
model = "ollama/llama3.2"
thinking = "off"

[[plugin]]
id = "files"

[[plugin]]
id = "shell"

[[plugin]]
id = "openai-compat"
[[plugin.config.providers]]
id = "ollama"
base_url = "http://localhost:11434/v1"
```

The model is `provider_id/model_id` (a model id may itself contain `/`). `thinking` is `off`, `minimal`, `low`, `medium`, `high` or `xhigh`, clamped to the nearest level the model supports. Both keys are optional, but a run needs a selected model. `--model` overrides the default and a resumed session's model. A resumed session otherwise uses its last model and thinking level. Choosing a model or level with `/model` or `/thinking` never rewrites these defaults.

## Top-level keys

| Key | Default / meaning |
|---|---|
| `model` | No default; selected by setup or the model picker. |
| `thinking` | `off` when no saved selection supplies it. |
| `data_dir` | `VELOX_DATA_DIR` takes precedence; otherwise OS data directory + `velox`. |
| (cache) | `VELOX_CACHE_DIR`, else `$XDG_CACHE_HOME/velox`, else `~/.cache/velox`; holds each provider's last model list in `models/<provider>.json`. Safe to delete. |
| `sessions_dir` | `<data dir>/sessions`. |
| `[retry] attempts` | 4 total attempts, including the first. 1 disables retries. |
| `[retry] base_delay` | `"2s"`; doubles between attempts without a service-provided delay. |
| `[retry] max_delay` | `"60s"`; upper bound on delay. |
| `[hooks] timeout` | `"10s"`; per-plugin `hook_timeout` overrides it. |

The OS data directory is `$XDG_DATA_HOME` or `~/.local/share` on Linux, `~/Library/Application Support` on macOS. Credentials are `<data dir>/credentials.json`; installed plugins are `<data dir>/plugins/<id>/`; linked builds share `<data dir>/plugins/.target/`.

```toml
# Put these before any [[plugin]] table.
data_dir = "/absolute/path/to/velox-data"
sessions_dir = "/absolute/path/to/sessions"
[retry]
attempts = 3
base_delay = "1s"
max_delay = "30s"
[hooks]
timeout = "15s"
```

## Plugin entries

Entries load in file order, which also orders hooks and system-prompt sections. `id` must match the plugin's handshake id. No `source` means a compiled-in first-party plugin: `files`, `shell`, `peers`, `anthropic`, `openai` or `openai-compat`. The `peers` Extra is opt-in: add `[[plugin]]` with `id = "peers"` (no config required), or enable it in `vx setup`. It needs `files` to publish file fingerprints.

```toml
[[plugin]]
id = "my-tool"
enabled = true                   # default; false keeps the entry but does not load it
hook_timeout = "5s"             # optional
source = { path = "/home/me/.config/velox/plugins/my-tool" }
[plugin.config]                 # arbitrary TOML, handed to this plugin as JSON
level = "strict"               # only if this plugin accepts it
```

A source is one of:

- `{ crate = "velox-plugin-lint", version = "0.2" }`: installed with cargo. Optional `git`, `rev`, `tag`, `branch`, `bin` select a repository/revision/executable. Prefer the CLI to write installed sources correctly.
- `{ path = "/absolute/path/to/crate", bin = "lint" }`: linked source, built at startup and reload. `bin` is optional for a crate with one executable. Paths must be absolute; TOML does not expand `~`.
- `{ command = ["python3", "/absolute/path/to/plugin.py"] }`: linked command, run as written in velox's working directory; no shell expansion. Cannot be combined with cargo or path keys.

```sh
vx plugin add velox-plugin-lint --version 0.2
vx plugin add --git https://example.com/lint.git --tag v1 --bin lint
vx plugin add --path /absolute/path/to/crate
vx plugin add --command python3 /absolute/path/to/plugin.py
vx plugin new my-tool                     # --dir overrides its source directory
vx plugin list
vx plugin update                          # optional id; linked plugins need no update
vx plugin remove my-tool                  # never deletes linked source
```

`add` checks the handshake before writing the entry. Without a terminal, missing required config fails without changing the config and names the missing fields. `update` builds installed plugins aside and rolls back a failed update. Removing a first-party plugin sets `enabled = false`. A failed linked build at startup is a load error; at reload the previous working plugins stay in use. `--command` consumes all remaining arguments, so give it last.

## OpenAI-compatible endpoints

The `openai-compat` plugin can contribute several providers. Each needs a unique `id` and a `base_url` including the API prefix (usually `/v1`):

```toml
[[plugin]]
id = "openai-compat"
[[plugin.config.providers]]
id = "openrouter"
base_url = "https://openrouter.ai/api/v1"
requires_api_key = true

[[plugin.config.providers]]
id = "local"
base_url = "http://localhost:8000/v1"
models = ["my-model", { id = "my-large-model", context_window = 131072, max_output = 8192 }]
```

Without `models`, velox calls `GET <base_url>/models`. Explicit model tables accept `id`, optional `name`, `context_window` (default 128000) and `max_output` (default 16384); they are text-only and declare no thinking levels or cost rates. `requires_api_key` defaults to false; when true, log in to that provider id with `/login` and the stored key is sent as a bearer token. There is no environment credential fallback at run time. See `vx docs providers` for the other provider configs and auth.
