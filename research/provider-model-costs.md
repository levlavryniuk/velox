# OpenRouter and OpenAI model-cost discovery

**Scope and freshness.** This records the official APIs and public docs needed to show the per-token prices of the models returned by `velox models`. It was checked on 2026-10-25. Prices are mutable, so a provider response is authoritative only at the time it is fetched.

## Decision

Use OpenRouter's Models API to discover OpenRouter rates at model-list time. Keep OpenAI API-key rates in velox's maintained catalog (with user overrides): the public OpenAI Models API deliberately returns identity/availability metadata only, not pricing. Do not try to obtain a precise per-request OpenAI charge synchronously; OpenAI exposes token usage in a response and organisation-level billing data separately.

## OpenRouter

### Model rates

`GET https://openrouter.ai/api/v1/models` returns each model's `pricing` object. The public endpoint worked without an Authorization header when checked. A single current model can be fetched with:

```text
GET https://openrouter.ai/api/v1/model/{author}/{slug}
```

The latter resolves aliases and returns 404 for a removed model or an unavailable variant. [OpenRouter Models guide](https://openrouter.ai/docs/guides/overview/models) · [Models API reference](https://openrouter.ai/docs/api/api-reference/models/get-models)

Every `pricing` value is a decimal string in USD **per token, request, or other unit**, according to the field. Convert token prices to velox's dollars-per-million-token `CostRates` by parsing the decimal exactly and multiplying by 1,000,000:

| OpenRouter field | velox `CostRates` field | Unit |
| --- | --- | --- |
| `prompt` | `input` | USD / input token |
| `completion` | `output` | USD / output token |
| `input_cache_read` | `cache_read` | USD / cached input token |
| `input_cache_write` | `cache_write` | USD / cached input token written |

The API may also return prices that velox cannot represent in `ModelCost`: `request`, `image`, `image_token`, `audio`, `audio_output`, `web_search`, and `internal_reasoning`. Applying only the four token fields would make `usage.cost` an estimate, not a complete invoice. If any non-zero unsupported charge applies, prefer not to promise an exact request cost.

`pricing.overrides` can change rates for a long prompt or a UTC time window. The response's top-level pricing applies under default conditions. velox can represent a `min_prompt_tokens` rule as a `CostTier`, but cannot correctly represent time-based rules or future unknown predicates; skip a rule with an unrecognised condition rather than applying it. [Pricing-object schema and override semantics](https://openrouter.ai/docs/guides/overview/models#api-response-schema)

`openrouter/auto` currently reports `prompt: "-1"` and `completion: "-1"`: it is dynamically routed, so it has no model-wide rate. Treat negative, absent, or unparseable rates as no `ModelCost`, never as a negative price.

### Current prices for the still-listed rows

The following was read from the live Models API and converted to USD per million tokens. Rows with a date suffix or `:batch` suffix from the supplied list no longer resolve in the current public catalog, so they need a historical table or no displayed price.

| Current OpenRouter id | Input | Output | Cache read |
| --- | ---: | ---: | ---: |
| `mistralai/mistral-nemo` | $0.029 | $0.030 | — |
| `openai/gpt-4o-mini` | $0.15 | $0.60 | $0.075 |
| `google/gemma-2-27b-it` | $0.65 | $0.65 | — |
| `openai/gpt-4o` | $2.50 | $10.00 | $1.25 |
| `mistralai/mixtral-8x22b-instruct` | $2.00 | $6.00 | $0.20 |
| `mistralai/mistral-large` | $2.00 | $6.00 | $0.20 |
| `openai/gpt-4-turbo` | $10.00 | $30.00 | — |
| `openai/gpt-3.5-turbo-0613` | $1.00 | $2.00 | — |
| `openai/gpt-3.5-turbo-16k` | $3.00 | $4.00 | — |
| `mancer/weaver` | $0.40 | $0.75 | — |
| `undi95/remm-slerp-l2-13b` | $0.35 | $0.65 | — |
| `gryphe/mythomax-l2-13b` | $0.08 | $0.11 | — |
| `openai/gpt-4` | $30.00 | $60.00 | — |

The listed `alai/mistral-nemo` has been renamed or retired; the current catalog id is `mistralai/mistral-nemo`. The historical ids `openai/gpt-4o-mini-2024-07-18`, `openai/gpt-4o-2024-05-13`, `openai/gpt-4o:batch`, and `openai/gpt-4-turbo:batch` returned 404 from single-model lookup on the check date.

### Actual OpenRouter charge

For an authoritative completed-generation amount, retain the generation id and call:

```text
GET https://openrouter.ai/api/v1/generation?id=gen-...
Authorization: Bearer $OPENROUTER_API_KEY
```

The result's `data.total_cost` is the total in USD; it also reports the routed provider and native token counts. This is preferable to recalculating a request involving images, tools, routing, or price overrides. [Generation metadata endpoint](https://openrouter.ai/docs/api/api-reference/generations/get-generation)

## Direct OpenAI API

`GET https://api.openai.com/v1/models` and `GET /v1/models/{id}` require bearer authentication but provide only id, owner, creation time, and availability metadata. There is no model-pricing field or model-pricing endpoint. This is visible in OpenAI's generated first-party SDK type: [`Model`](https://github.com/openai/openai-node/blob/main/src/resources/models.ts) contains `id`, `created`, `object`, `owned_by`, and optional `shutdown_date` only.

Consequences for velox:

1. Maintain the API-key price table from [OpenAI's API pricing page](https://platform.openai.com/pricing), as `velox-plugin-openai` already does, and permit config overrides.
2. Use the Responses API's usage counters (`input_tokens`, cached-input details, and `output_tokens`) with that table for an estimated per-request amount. The public response has no USD-cost field.
3. Keep `cost: None` for ChatGPT/Codex subscription models: subscription access is not charged per token and its backend reports no token price.
4. For reconciled organisation spend, an organisation administrator can query `GET /v1/organization/costs?start_time=...`; this endpoint is for aggregated billing, not the cost of one just-finished response. The companion `GET /v1/organization/usage/completions` returns grouped usage. Both require an Admin API key, as shown by the official SDK's [`Usage`](https://github.com/openai/openai-node/blob/main/src/resources/admin/organization/usage.ts) resource.

## Implementation seam

`plugins/velox-plugin-openai-compat/src/discovery.rs` already deserializes OpenRouter-specific `context_length`, `architecture`, and `top_provider` from `GET {base_url}/models`, but drops `pricing` and sets `cost: None`. Add an optional OpenRouter pricing deserializer at that seam and map only valid, representable fields into `ModelCost`. It must stay optional because this plugin also supports ordinary OpenAI-compatible servers whose `/models` response has no pricing.

This solves the `openrouter/...` rows. It cannot solve the direct `openai/...` rows dynamically: their blank costs are correct for newly listed models until a curated price is added or the user provides a config override.
