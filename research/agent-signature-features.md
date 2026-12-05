# The feature each agent is chosen for, and whether velox has it

Researched 2026-12-05. Evidence for discussion, not a decision. "Draw" means a user-facing reason to pick the tool. Secondary sources (HN, Reddit, comparison blogs) are marked as such; where only the vendor's own docs support a claim, it says so.

| Agent | Signature feature | Primary source | Evidence users pick it for this | Velox |
| --- | --- | --- | --- | --- |
| Claude Code | Background sessions with an agent view (`claude agents`), plus cloud, scheduled and phone-continued sessions | <https://code.claude.com/docs/en/agent-view> | Weak: only a comparison saying you "hand over a whole task and review the result" (<https://sandlabs.com.au/blog/claude-code-vs-cursor>). Stronger draws are flat-rate subscription pricing (<https://octomind.run/blog/cursor-vs-claude-code>) and MCP | Missing (`IDEAS.md` #2 is the same bet) |
| Cursor | Tab next-edit prediction (editor only); for a terminal tool, cloud agents that use their own computer | <https://cursor.com/blog/tab-update>, <https://cursor.com/blog/agent-computer-use> | Strong for Tab: "the sole reason to pay $20" (<https://reddit.com/r/cursor/comments/1lxi7xl/whats_cursors_value_proposition_now>) | Tab can't be built in a CLI. Cloud agents missing |
| Codex CLI | OS-enforced sandbox (Seatbelt, bubblewrap) so it runs unattended without approval prompts | <https://developers.openai.com/codex/concepts/sandboxing> | "can complete tasks reliably without intervention whereas claude would have stalled asking permissions" (<https://news.ycombinator.com/item?id=47750069>) | Missing: `bash` runs `bash -c` directly (`plugins/velox-plugin-shell/src/bash.rs:120`) |
| Gemini CLI | Free tier with a Google login | <https://developers.googleblog.com/an-important-update-transitioning-gemini-cli-to-antigravity-cli/> | It ended for consumers on 2026-06-18, and it was pricing, not a feature | Nothing to copy |
| OpenCode | LSP diagnostics fed back to the agent after edits | <https://opencode.ai/docs/lsp/> | Reviews list it first (<https://blog.masoko.net/opencode-vs-claude-code>). Its docs call it "not always a net positive" and ship it off by default | Missing |
| Aider | Repo map: tree-sitter symbols ranked by a graph algorithm to fit a token budget | <https://aider.chat/docs/repomap.html> | Called its signature feature (<https://layer3labs.io/comparisons/claude-code-vs-aider>, <https://news.ycombinator.com/item?id=41002519>) | Missing |
| Amp | Threads as linkable objects: `@T-...` reads another thread, commits carry an `Amp-Thread-ID` trailer, handoff, export | <https://ampcode.com/docs/threads> | None found. The loud draw is Orbs, its cloud sandboxes (<https://kipt.me/guides/amp-vs-claude-code>) | Missing (no export, share or trailer) |
| Cline | Checkpoints in a shadow git repo, with Compare and restore of files only, task only or both | <https://docs.cline.bot/core-workflows/checkpoints> | None found. Its real draw is bring-your-own-model, which velox has | Mostly covered by amend |
| Windsurf | Persistent cross-session Memories | <https://docs.devin.ai/desktop/cascade> (only a passing mention) | "the feature no competitor has" (<https://similarlabs.com/blog/windsurf-review>). Stale: Copilot CLI has memory too | Missing |
| pi | A harness that rewrites itself and `/reload`s, plus `/export` and `/share` of sessions | <https://pi.dev> | Switcher posts (<https://caleb.software/posts/claude-to-pi.html>) | Self-extension exists. Export and share missing |
| Copilot CLI | GitHub-native: preconfigured GitHub MCP server, `/delegate` to a cloud agent that opens a draft PR | <https://docs.github.com/en/copilot/how-tos/copilot-cli/use-copilot-cli/overview> | Comparison blogs only (<https://api.kunavo.com/guides/copilot-cli-vs-claude-code>) | Missing |
| Warp | Full Terminal Use: the agent drives interactive programs (`psql`, `gdb`, `vim`) through a live PTY and can hand control back | <https://docs.warp.dev/agents/capabilities/full-terminal-use/> | None independent; the claim is Warp's own marketing | Missing: no PTY in the shell plugin |
| Zed | The agent edits the live buffer as a collaborator | <https://zed.dev/compare/cursor> | One HN comment (<https://news.ycombinator.com/item?id=46990390>) | Editor only |

## Patterns

- Claude Code, Cursor, Codex, Amp and Copilot CLI all converge on unattended or cloud work: start a task, leave, review later. Velox's planned daemon and web front-end (`IDEAS.md` #2, `CONTEXT.md` Daemon) are that bet.
- The strongest independent evidence for a single feature is for Tab (Cursor), the Codex sandbox, Aider's repo map and OpenCode's LSP feedback.

## Not verified

- Cursor's docs: every `cursor.com/docs` URL redirected to an unrelated site, so only its blog and changelog were read.
- No evidence that anyone picks Cline for checkpoints or Amp for threads.
- Gaps were checked by grep and doc reading only. Nothing was built or run.
