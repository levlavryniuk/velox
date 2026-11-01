# OpenAI Codex OAuth and model catalogue

**Scope and freshness.** This records the current public `openai/codex` source, checked on 2026-06-05. The catalogue is account-dependent and mutable; it is evidence for velox's built-in snapshot, not a stable public API contract.

## OAuth flow

The Codex client uses the authorization-code flow with PKCE. Its authorization request goes to `https://auth.openai.com/oauth/authorize`, uses the public client ID `app_EMoamEEZ73f0CkXaXp7hrann`, and includes these scopes:

```text
openid profile email offline_access api.connectors.read api.connectors.invoke
```

It also sends `id_token_add_organizations=true`, `codex_cli_simplified_flow=true`, and the default `originator=codex_cli_rs`. The callback is `http://127.0.0.1:1455/auth/callback`; Codex uses registered port `1457` when `1455` is unavailable. [Codex login server](https://github.com/openai/codex/blob/main/codex-rs/login/src/server.rs) · [client ID and refresh endpoint](https://github.com/openai/codex/blob/main/codex-rs/login/src/auth/manager.rs) · [default originator](https://github.com/openai/codex/blob/main/codex-rs/login/src/auth/default_client.rs)

The authorization-code exchange is `application/x-www-form-urlencoded` and sends `grant_type=authorization_code`, `client_id`, `code`, `redirect_uri`, and `code_verifier`. ChatGPT token refresh goes to `https://auth.openai.com/oauth/token` as JSON with `grant_type=refresh_token`, `client_id`, `refresh_token`, and `refresh_reason`. The Codex source uses `proactive_expiry`, `scheduled`, `unauthorized_recovery`, or `forced` for the reason. [Shared OAuth client](https://github.com/openai/codex/blob/main/codex-rs/login/src/oauth/client.rs) · [refresh caller](https://github.com/openai/codex/blob/main/codex-rs/login/src/auth/manager.rs)

Credentials, authorization codes, and token-endpoint error bodies are secrets. OpenAI's client deliberately avoids logging them; velox should continue to do the same.

## Model catalogue

The current list-visible Codex models below are marked `supported_in_api: true` in the first-party catalogue. Each has a 272,000-token context window and accepts at least `low`, `medium`, `high`, and `xhigh` reasoning. Some also accept `max` and `ultra`, which velox cannot expose yet because its fixed thinking scale ends at `xhigh`.

| ID | Display name | Extra upstream efforts |
| --- | --- | --- |
| `gpt-6.1-sol` | GPT-6.1-Sol | `max`, `ultra` |
| `gpt-6-astra` | GPT-6-Astra | `max`, `ultra` |
| `gpt-6-sol` | GPT-6-Sol | `max`, `ultra` |
| `gpt-6-luna` | GPT-6-Luna | `max` |
| `gpt-5.6-sol` | GPT-5.6-Sol | `max`, `ultra` |
| `gpt-5.6-terra` | GPT-5.6-Terra | `max`, `ultra` |
| `gpt-5.6-luna` | GPT-5.6-Luna | `max` |
| `gpt-5.5` | GPT-5.5 | none |

Source: [Codex model catalogue](https://github.com/openai/codex/blob/main/codex-rs/models-manager/models.json).

## velox update

`velox-plugin-openai` now matches the observed flow: its OAuth request and Codex backend header identify as `codex_cli_rs`; it uses the current scopes and `127.0.0.1` registered callback ports; and it sends JSON refreshes with `proactive_expiry`. Its subscription model list is the eight current list-visible Codex models above. The provider retains older API-key-only rows because the Codex catalogue does not establish that those public Responses API models are retired.

## Live model listing

Codex does not rely on the bundled `models.json`. Its models manager calls `GET {base_url}/models?client_version=<codex version>` with the same bearer token and `ChatGPT-Account-ID` header as a Responses request, and decodes `{"models": [ModelInfo]}` (with an `ETag` header it uses for cache invalidation); the bundled file is only the fallback. [models endpoint client](https://github.com/openai/codex/blob/main/codex-rs/codex-api/src/endpoint/models.rs) · [models manager](https://github.com/openai/codex/blob/main/codex-rs/models-manager/src/manager.rs)

Each `ModelInfo` carries `slug`, `display_name`, `visibility` (`list` is what the picker shows), `context_window`, `input_modalities` and `supported_reasoning_levels`. It has no output limit and no prices. Every entry also has a `minimal_client_version`, and the `client_version` query parameter is how the backend hides models that need a newer client. That is why velox sends a Codex release number (`CODEX_CLIENT_VERSION` in `discovery.rs`, 0.166.0 when written); it must be raised when a model's `minimal_client_version` passes it.

The velox side: a subscription login lists the `list`-visible models from this endpoint, falling back to the built-in table when the call fails. `gpt-6.1-terra` (500,000-token window) was in the live catalogue but missing from the built-in table, which is what prompted this.

The behaviour of the live endpoint (response shape, whether `client_version` gates as described) is read from the Codex source, not yet checked against the service: run the ignored `live` test with a subscription credential to check it.

