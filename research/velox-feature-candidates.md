# Three capabilities to consider for velox

- For [Find three promising capabilities for velox](https://github.com/levlavryniuk/velox/issues/96), part of [Velox improvements and feature discovery](https://github.com/levlavryniuk/velox/issues/95).
- Audited commit: `a5eb4b6a245a4bbba3dc9922f15fa3493f2d2649`.
- Researched and reviewed: 2026-10-26.
- Status: evidence for discussion, not feature approval or an implementation specification.

## Method and review corrections

A bounded primary-source pass compared current source/user documentation with official Anthropic and Claude Code documentation. A review pass then checked both ADRs, current tool/model contracts, and relevant closed issue decisions, which the first pass could not reach.

**These are three capabilities absent from the current product, not three unprecedented ideas.** Issue history shows that compaction has a shelved design, structured print output was deliberately excluded from v1, and file restoration was already a future idea. Those decisions are relevant evidence, not permission to reverse them. File mutex coordination and remote sessions from `IDEAS.md` are separate inputs and are not counted here.

The first pass preferred compaction, structured print output, then checkpoints. That ordering is only advice: the earlier reason for deferring compaction materially weakens its priority unless the workflow behind it has changed. Nothing in this report assigns implementation priority.

## 1. Automatic context compaction

**Scenario and value.** Preserve useful working context through a long coding session instead of ending on context overflow and asking the user to start another session. Compaction substitutes context; it must not delete history.

**Current gap.** [Provider documentation](https://github.com/levlavryniuk/velox/blob/a5eb4b6a245a4bbba3dc9922f15fa3493f2d2649/docs/user/providers.md#L79-L81) explicitly excludes automatic compaction from v1. [RunError](https://github.com/levlavryniuk/velox/blob/a5eb4b6a245a4bbba3dc9922f15fa3493f2d2649/crates/velox-engine/src/error.rs#L229-L239) exposes context overflow. `CoreRequest` in `crates/velox-protocol/src/core_call.rs` has no plugin-requested one-shot completion call. `Model::context_window` does exist (`crates/velox-protocol/src/model.rs:10-16`), and `ActiveModel` includes a Model (`core_call.rs:37` onward), so the model metadata is not the missing seam.

**Primary-source precedent.** Anthropic's [compaction overview](https://platform.claude.com/docs/en/build-with-claude/compaction), retrieved 2026-10-26, describes replacing older turns with a summary, with on-demand and threshold-triggered options. This establishes a real capability and its summary/latency trade-offs, not a requirement to copy a provider-specific API into velox.

**Prior decisions matter.** [Specify the compaction hook](https://github.com/levlavryniuk/velox/issues/18#issuecomment-6203755133) already resolved a detailed design: plugin-owned replacement strategy, Core-owned substitution/persistence/triggers, a compaction entry, and a general one-shot `complete()` call. It explicitly rejected using only a plugin-owned marker and the per-request `context` hook. [Choose the v1 first-party plugin set](https://github.com/levlavryniuk/velox/issues/20#issuecomment-6213379093) then deferred all compaction machinery because the usual workflow starts a new session near the limit. Reuse or explicitly revisit that design; do not silently supersede it with the first pass's context-hook-only sketch.

**Ownership and scope.** Plugin strategy; Core coordination where context substitution and credentials require a single owner. Medium-to-large scope if the shelved design is adopted. ADR 0001's serializable seam and equal first-/third-party contracts still apply. No ADR requires automatic compaction; its deferral is a closed issue decision.

**Downsides and alternatives.** Summaries can lose facts, add cost and latency, and require careful resume/amend semantics. Structural pruning is allowed by the existing design but is not automatically the right first implementation. Leaving the behavior unchanged is reasonable if restarting sessions remains the preferred workflow. Supplying a summary through an independent provider would add credential/configuration burden rather than avoid a design decision.

**Open decision.** Has the need changed enough to revive compaction? If yes, which parts of the shelved design remain valid, which replacement strategy is appropriate, and what measurable success would justify the added machinery? Classification as an Extra is a proposal, not an established requirement.

**Verification if selected.** Preserve full history; apply substitutions consistently to requests and plugin-visible context; validate tool-call/result pairs; test resume, amend before a compaction, cancellation, overflow retry bounds, and disabled-plugin behavior. This report implements none of these.

## 2. Structured print-mode results

**Scenario and value.** A local script runs `vx -p`, captures a session identity, and later resumes that exact session; it also wants machine-readable outcome/model/usage data instead of parsing prose or session filenames. No hosted CI is proposed.

**Current gap and deliberate contract.** [User guide](https://github.com/levlavryniuk/velox/blob/a5eb4b6a245a4bbba3dc9922f15fa3493f2d2649/docs/user/README.md#L33) says stdout is the final answer only. `crates/velox-agent/src/print.rs` collects the final assistant text, and `tests/print.rs:167` onward pins stdout/stderr behavior. The [Specify print mode resolution](https://github.com/levlavryniuk/velox/issues/19#issuecomment-6203867775) explicitly excluded JSON/JSONL and streaming from v1. This is a possible post-v1 extension, not a bug in text output. `vx models --json` supplies local precedent for an explicitly selected machine-readable mode.

**Primary-source precedent.** Claude Code's [programmatic-use documentation](https://code.claude.com/docs/en/headless), retrieved 2026-10-26, documents `text`, `json`, and `stream-json`; JSON includes result/session metadata and cost estimates. This demonstrates scripting value but does not establish that velox needs all three formats.

**Ownership and scope.** Front-end, mainly `velox-agent` CLI and print formatting. Small-to-medium scope for a final-result JSON mode; a streaming event contract is a separate, broader choice. The Core already exposes events and message usage; exact aggregation and session-identity semantics still need design. Neither ADR prohibits an opt-in structured mode.

**Downsides and alternatives.** A published schema creates a compatibility obligation. Preserve default text output; decide whether errors, aborted results, chained runs, and absent usage have structured representations. Doing nothing preserves a very small CLI contract. A final-result envelope may suffice without exposing raw internal events.

**Open decision.** Is there an actual scripted consumer? If so, final JSON or streaming events, which minimum fields, what failure/exit semantics, and what schema stability promise?

**Verification if selected.** Retain current text-mode tests; add exact structured-output/exit-code tests for successful, failed, aborted, ephemeral, resumed, and chained runs. Usage/cost scope must be explicit rather than inferred from a vendor's accounting convention.

## 3. File-change checkpoints associated with amend

**Scenario and value.** Retrying an earlier prompt should not accidentally leave the discarded approach's file edits in place. Whether the user wants file restoration coupled to Amend or a separate explicit command is unresolved.

**Current gap and prior idea.** [User guide](https://github.com/levlavryniuk/velox/blob/a5eb4b6a245a4bbba3dc9922f15fa3493f2d2649/docs/user/README.md#L62) explicitly says amend does not undo file changes. [Design session persistence with amend-and-truncate](https://github.com/levlavryniuk/velox/issues/9#issuecomment-6189605621) already records the idea of restoring AI file changes and redo, and warns that physical truncation loses redo data. This candidate is therefore a revived existing idea, not a novel discovery.

**Available evidence.** `Core::amend` in `crates/velox-engine/src/core.rs` truncates the session and publishes an Amend session-start reason afterward. Plugin entries are truncated along with later conversation entries. The file plugin's `write` and `edit` arguments include `path` before execution (`plugins/velox-plugin-files/src/write.rs:15-23`, `edit.rs:18-36`), so pre-tool interception can identify those paths. That alone does not solve ordering, restore safety, or snapshots for shell side effects.

**Primary-source precedent.** Claude Code's [checkpointing documentation](https://code.claude.com/docs/en/checkpointing), retrieved 2026-10-26, distinguishes code and conversation restoration. Its current Bash limitation is nuanced: files touched only by Bash are not tracked, but subsequent Bash edits to an already tracked file can be undone. Do not simplify this into a claim that all Bash changes are excluded.

**Ownership and scope.** Likely plugin snapshot policy/storage plus a Core-coordinated amend lifecycle if restoration is coupled to Amend. This is a design hypothesis, not an accepted division. Medium-to-large scope; destructive restoration, disk retention, edits by humans/other agents, symlinks, creation/deletion, and shell effects all matter. ADR 0001 still requires any contribution to work across the serializable plugin seam. A normal amend already triggers the replay behavior in ADR 0002; that ADR does not decide filesystem restoration.

**Downsides and alternatives.** Partial restores may falsely appear complete; restoring a file can overwrite human work. Git is still needed for durable version history. A separate explicit restore command could leave Amend unchanged. Redo is not implied by checkpoints and needs its own decision if wanted. No session branching is proposed.

**Open decision.** Is file restoration still wanted? Should it be explicit or part of Amend, what edits are covered, how are conflicting external edits handled, and is redo necessary? Updating domain language is warranted only after those semantics are agreed.

**Verification if selected.** Deterministic tests for restore range, writes/edits/create/delete, intervening external edits, failed restores, resume, snapshot retention, and honest treatment of untracked side effects.

## Alternatives not selected in this small pass

- File mutex coordination and remote sessions: already in `IDEAS.md`, so not counted again.
- Session branching: conflicts with the current definition of Session; not proposed.
- A broad competitor inventory or speculative Core expansion: outside the bounded research question.

## Validation and limits

The review pass read both ADRs, the relevant closed resolutions linked above, the current gap declarations, model metadata, file-tool arguments, and retrieved the three official external sources. Source citations target the audited commit; official external pages are mutable.

Executed at the baseline: `cargo test -p velox-agent --test print` — **35 passed**. Static evidence supports the absence of these capabilities; passing tests verify the existing contract, not a candidate implementation. No new tests or product code were written. No claim is made that these three candidates exhaust the ecosystem, are all novel, or should all be built.
