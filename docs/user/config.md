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

## Favourite models

A favourite is a model you marked for cycling. In the model picker (`/model`, or Ctrl+L), Ctrl+F marks the model under the cursor or takes the mark off; the picker lists favourites first, then the other models. Ctrl+P and Ctrl+Shift+P stage the next and the previous favourite for your next message, wrapping round at either end, and Shift+Tab steps through the thinking levels of the model you are on. Velox saves a favourite in the config file as soon as you mark it, in the order you marked them; unmarking and marking again puts it last. There is no way to reorder them but editing the file.

```toml
[[favourite]]
model = "anthropic/claude-sonnet-4"
thinking = "high"   # optional

[[favourite]]
model = "ollama/llama3.2"
```

`model` is `provider_id/model_id`, once per favourite. `thinking` is the level you last asked of that model, which choosing it brings back (clamped to what the model supports, without forgetting what you asked); a favourite with none uses the top-level `thinking`, else `off`. A model that is not a favourite has no remembered level: choosing it keeps the level you have staged. Both keys are checked as strictly as the rest of the file, but a favourite that no provider offers right now is not an error: cycling skips it and the picker lists it as unavailable, so it is there again when its provider is.

Only velox's own saves touch the file, and each is made to the file as it is then: comments, formatting and your other settings stay, and what another velox or your editor changed meanwhile is kept. A file that does not load is never written over; the save fails and says why. Changes you make by hand are read by `/reload`.

## Plugin entries

Entries load in file order, which also orders hooks and system-prompt sections. `id` must match the plugin's handshake id. No `source` means a compiled-in first-party plugin: `files`, `shell`, `peers`, `web`, `anthropic`, `openai` or `openai-compat`. The `peers` Extra is opt-in: add `[[plugin]]` with `id = "peers"` (no config required), or enable it in `vx setup`. It needs `files` to publish file fingerprints. The `web` Extra is opt-in too, with `id = "web"`: it gives the model `web_read`, which reads a web page as Markdown, a PDF (from the web or on disk) as text, a text, JSON or XML response as served, and downloads an image for `read` to show. It needs `files`, because the model pages through a stored page with `read`. Its one config key is `allow_private`, a list of addresses, CIDR ranges and hostnames it may reach although they are not public (loopback, private, link-local and cloud-metadata addresses are refused otherwise); an unknown key or an entry that is none of the three fails the load.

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
