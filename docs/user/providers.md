# Providers and credentials

Enable a provider plugin in config, then ask the user to log in with `/login` (or `vx login <provider>`, or `vx setup`). `/login` and `vx login` also offer Anthropic, OpenAI, OpenRouter, Ollama and another OpenAI-compatible endpoint when the config does not have them: choosing one enables its plugin in the config first. `vx models` lists what each provider offers and `vx doctor` checks the credentials. `/model` selects among loaded providers and `/thinking` selects a supported thinking level. A provider id may differ from its plugin id: `openai-compat` contributes one provider per configured endpoint.

## Anthropic (API key)

```toml
model = "anthropic/claude-sonnet-4-6"
[[plugin]]
id = "anthropic"
```

`/login` offers `$ANTHROPIC_API_KEY` if exported, or asks for a key. The Messages API model list is fetched in the background on every launch (the last one is cached), so new models do not need a velox release. Capability metadata determines thinking levels; older models use a token budget, newer ones effort levels.

Optional keys (these are the defaults):

```toml
[plugin.config]
base_url = "https://api.anthropic.com"
cache_retention = "short"            # short (5m), long (1h), none
stall_timeout_secs = 300             # how long the API may send nothing before a request fails

# Override built-in prices for a model and its dated snapshots; dollars per million tokens.
[plugin.config.prices.claude-sonnet-4-6.rates]
input = 3.0
output = 15.0
cache_read = 0.3
cache_write = 3.75
cache_write_1h = 6.0
```

Unknown model prices remain unknown, not zero. Prompt caching is enabled by default. Anthropic subscription auth is not part of the first-party plugin, binary or setup wizard.

## OpenAI (API key or ChatGPT subscription)

```toml
model = "openai/gpt-6.1-sol"
[[plugin]]
id = "openai"
```

`/login` offers an API key (including `$OPENAI_API_KEY` when exported) or a ChatGPT subscription that includes Codex. API keys use the Responses API at `api.openai.com`. Subscription login opens a browser and receives a callback at `127.0.0.1:1455`; when that port is busy, velox uses OpenAI's registered fallback, `127.0.0.1:1457`. On another machine paste the final redirect address into the login prompt. Tokens refresh automatically. This login is not an official OpenAI integration: velox signs in the way Codex CLI does and uses ChatGPT's Codex backend, not a documented public API, so it may stop working at any time. It reports no per-token cost. A subscription offers the models the Codex backend lists for the account, so new Codex models appear without a velox release; when the backend cannot be asked, velox falls back to a built-in list. An API key always uses the built-in list, because the public API reports model ids and nothing else; add newer models with `[[plugin.config.models]]`.

The model catalog is shipped with velox; the subscription has a smaller catalog than the API. Add new models or override existing ones in config:

```toml
[plugin.config]
base_url = "https://api.openai.com/v1"
subscription_url = "https://chatgpt.com/backend-api/codex"
auth_url = "https://auth.openai.com"
callback_port = 1455                  # OpenAI's registered callback port
stall_timeout_secs = 300              # how long the API may send nothing before a request fails

[[plugin.config.models]]
id = "gpt-9"                         # illustrative future model, not a service guarantee
context_window = 1000000
max_output = 128000
thinking_levels = ["low", "medium", "high"]
vision = true
cost = { rates = { input = 2.0, output = 8.0, cache_read = 0.5 } }
```

Thinking appears as the model's reasoning summary. Responses are sent with service-side storage disabled.

## OpenAI-compatible endpoints

Use `openai-compat` for Chat Completions endpoints such as Ollama, OpenRouter, vLLM or another compatible service. See `vx docs config` for complete TOML. Each endpoint has an `id`, `base_url`, optional `requires_api_key`, optional explicit `models` list and optional `stall_timeout_secs` (default 300). Discovery calls `<base_url>/models` with the stored credential when required. Discovered capability metadata is used when available. OpenRouter's pricing fields become input, output and cache-token cost rates, so velox can price streamed usage; its request, image, tool and other non-token charges are not included. Explicit model tables accept `id`, `name`, `context_window` and `max_output` and default to text-only, with no thinking levels or cost rates.

## Credential ownership

The Core stores credentials by provider id in `<data dir>/credentials.json`, mode 0600. Plugins receive their provider's credential with each request, never the file. Login may offer environment keys; ordinary requests have **no environment fallback**. A missing required credential makes print mode exit 2 and name `vx login <provider>`. `/logout` forgets it.

Prefer login rather than editing credentials. For a manually provisioned API-key file, its shape is:

```json
{"openrouter":{"api_key":"sk-or-..."}}
```

Protect it with `chmod 600`; never commit it, include it in prompts, or place it in config. An OAuth credential is provider-specific JSON; the Core reads only its optional Unix-seconds `expires_at`. Refresh is serialized across velox processes and writes the renewed credential back.

## Errors and retries

The Core retries rate-limit, overload and network failures only before the first content event. It respects the requested retry delay or exponential backoff bounded by `[retry] max_delay`. It refreshes a rejected credential once if the provider supports it. A request that gets nothing from the provider for its `stall_timeout_secs` fails as a network failure, under the same rules. A failure after content persists the partial assistant message and ends the run; no automatic replay of a partly delivered answer. Context overflow ends the run with a hint to start a new session; velox does not compact a conversation automatically.
