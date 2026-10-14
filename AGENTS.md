# AGENTS.md

velox is a pi-inspired coding agent in Rust. It is in the **planning phase**: the plan lives in the GitHub issue labelled `wayfinder:map` (levlavryniuk/velox#1). Read the map before starting work.

## Working agreement

- **Never commit or push to `main`.** Work on a branch and open a PR to `main`. Only Levi merges.
- Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages (e.g. `feat(core): add session store`, `fix: handle empty input`, `docs: update CONTEXT.md`).
- Every PR body must include:
  - **Why, not just what**: the design reasoning, alternatives rejected, and trade-offs.
  - **A review guide**: where to start reading, what's risky, and what to question.
- This applies to everything, including docs, `CONTEXT.md`, and ADRs.

## Domain docs

- `CONTEXT.md` is the domain glossary. Use its terms exactly, and don't use the synonyms it lists under `_Avoid_`. Skills that say `GLOSSARY.md` mean this file.
- `docs/adr/` holds architecture decisions (created lazily). Surface any conflict with an ADR explicitly; don't silently override it.
- Research findings live on `research/*` branches, linked from their closed tickets on the map.
