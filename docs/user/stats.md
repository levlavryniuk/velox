# Statistics

`vx stats` reads the saved sessions of the working directory and says what they took. Nothing is collected for it apart from the time each session entry was written: the numbers are what the providers reported, as the session files hold them. It covers one working directory, the one you run it in.

```sh
vx stats                  # a summary, as tables
vx stats --json           # everything, as JSON lines for jq, DuckDB, pandas and the like
```

## The summary

A bar compares the rows of a table by their first number: turns, calls, runs, sessions, or dollars under "Spent on". A dash is a value nobody reported, and a column nobody reported anything for is left out, as `cost` is when no model has cost rates. The colours are your terminal's own; they are left out when the output is piped or `NO_COLOR` is set.

- **The spread** of each measure per session, per run and per turn: the median, the mean, the 90th percentile and the maximum. The median and the percentile are values that occurred. Costs leave out what no provider priced, and times leave out what is not dated.
- **Models**: turns, input and output tokens, and cost. `input` counts every token the model read, and `cached` is the share of them read from the cache.
- **Thinking levels**: turns, output and reasoning tokens, and cost at each level.
- **Spent on**: where the money went, by kind of token, and on the models that tools called, as a subagent's do.
- **Tools**: calls, the ones that failed, the median length of a result in characters, and what the models a tool called cost.
- **Skills**: how often you attached each one to a message, and how often the model loaded it by reading its `SKILL.md`. A loaded skill is named after its directory.
- **How runs ended**, going by why the last answer stopped. `during tool calls` is a run that was aborted while its tools ran, or a velox that was killed.
- **Weeks**: sessions, runs, active time and cost. A session counts in the week it started in, in UTC.

## The export

`vx stats --json` prints one JSON object per line. Each is a row of one `type`, and rows name the rows they belong to: `session` is the session's id, and `run`, `turn` and `call` count from 1 within the row above. A session's row comes first, then each run's, followed by its turns and their tool calls, then what plugins stored.

```sh
vx stats --json > stats.jsonl
jq -s 'map(select(.type == "tool_call")) | group_by(.tool) | map({tool: .[0].tool, calls: length})' stats.jsonl
```

```python
import pandas as pd
rows = pd.read_json("stats.jsonl", lines=True)
turns = rows[rows.type == "turn"]
turns.groupby("model").cost.describe()
```

A field is `null` when nobody said: an entry that is not dated, a request whose provider reported no usage, a model without cost rates, a tool call that got no result. Times are RFC 3339 in UTC, durations are seconds, costs are dollars, and `_chars` fields count characters.

### Tokens and cost

Every row but a plugin's has these fields. On a turn they are the request's, on a tool call those of the models the tool called, and on a run or a session the sum over its turns, tools left out.

| Field | Meaning |
|---|---|
| `input_tokens` | Input tokens that were neither read from the cache nor written to it. |
| `cache_read_tokens` | Input tokens read from the cache. |
| `cache_write_tokens`, `cache_write_1h_tokens` | Input tokens written to the cache, with the default and the one-hour retention. |
| `total_input_tokens` | The four above together: every token the model read. |
| `output_tokens` | Output tokens, reasoning included. |
| `reasoning_tokens` | The part of the output spent on reasoning, when the provider says. |
| `cost_input`, `cost_cache_read`, `cost_cache_write`, `cost_output` | What each kind cost. |
| `cost` | The four together. |

### `session`

| Field | Meaning |
|---|---|
| `started`, `ended` | When the session was created, and when its last entry was written. |
| `active_seconds` | How long its runs took together. |
| `runs`, `turns`, `tool_calls`, `failed_tool_calls`, `user_messages`, `plugin_entries` | How many of each it holds. |
| `models` | The models that answered in it, as `provider/model`. |
| `largest_context_tokens` | The most tokens its context held after an answer. |
| `tools_cost`, `total_cost` | What the models its tools called cost, and that with `cost`. |

### `run`

| Field | Meaning |
|---|---|
| `started`, `ended`, `seconds` | When its first and its last message were written, and the time between. |
| `request_seconds`, `tools_seconds` | The sums of its turns'. |
| `model`, `thinking`, `stop_reason`, `answer_chars` | Those of its last turn; `answer_chars` is its `text_chars`. |
| `turns`, `tool_calls`, `failed_tool_calls` | How many of each it holds. |
| `user_messages`, `prompt_chars`, `images` | Your messages in it, their length as you typed them, and the images attached. |
| `agent_notices` | The agent notices plugins left in it. |
| `skills_attached`, `skills_loaded` | The names of the skills you attached, and of those the model loaded. |
| `largest_context_tokens` | The most tokens the context held after one of its answers. |
| `tools_cost`, `total_cost` | As on a session. |

### `turn`

| Field | Meaning |
|---|---|
| `at` | When the answer was complete. |
| `request_seconds` | From the entry before the answer to the answer: the request, its retries included. |
| `tools_seconds` | From the answer to the results of its tool calls, which are written together. |
| `model`, `thinking` | The model that answered, and the thinking level selected. |
| `stop_reason` | `stop`, `length`, `tool_use`, `error` or `aborted`. |
| `text_chars`, `thinking_chars` | The length of the answer's text, and of the reasoning it showed. |
| `tool_calls` | How many tools it called. |
| `context_tokens` | `total_input_tokens` and `output_tokens`: what the context held after the answer. |

### `tool_call`

| Field | Meaning |
|---|---|
| `tool` | The tool's name. |
| `args`, `args_chars` | The arguments in brief, and their full length as JSON. |
| `failed` | Whether the call failed. |
| `result_chars`, `result_images` | How much text the model got back, and how many images. |
| `details` | What the tool reported about the call, in brief: an exit code, a path, a line count. |
| `skill_loaded` | The skill the call loaded, when it read a `SKILL.md`. |

In brief means the fields that hold a number, a boolean or a string, with a string cut to 200 characters; lists and nested objects are left out.

### `plugin_entry`

What a plugin stored in the session with `append_entry`, such as a `file_change` of the `files` plugin for each file `edit` or `write` changed.

| Field | Meaning |
|---|---|
| `run` | The run it was stored during; `null` before the first. |
| `at` | When it was stored. |
| `plugin`, `kind` | The plugin, and what it calls this kind of entry. |
| `data` | What it stored, in brief. |

## What it cannot see

- **Times before velox dated entries.** A session written by velox 0.4.0 or older has only its start time, so its durations are `null` and the summary leaves them out.
- **How long one tool call took.** The results of a turn's calls are written together, so `tools_seconds` is the time of all of them.
- **Where a run ends.** A session file does not mark it: a message of yours after an answer starts a run in these numbers, a steer included.
- **What `/amend` discarded.** It is gone from the file, with what it cost.
- **A fork's own share.** A fork holds a copy of the session it started from, so that part counts twice.
- **A subagent's turns.** Its session is kept beside the parent's and is not read; what it cost is on the `subagent` tool call.
