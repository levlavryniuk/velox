# AGENTS.md

velox is a pi-inspired coding agent in Rust. Read [CONTEXT.md](CONTEXT.md) for the vocabulary and [docs/adr/](docs/adr/) for the architecture decisions before starting work.

velox is in active development and has no users to keep compatible with yet. Breaking changes are encouraged: when a cleaner design breaks the plugin protocol, the session format, config, or an API, make the break (bump the protocol major version where it applies) rather than adding shims, fallbacks, or deprecation paths.

## Working agreement

- **Never commit or push code to `main`.** Work on a branch and open a PR to `main`. Only Levi merges.
- Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages (e.g. `feat(core): add session store`, `fix: handle empty input`, `docs: update CONTEXT.md`).
- Every PR body must include:
  - **Why, not just what**: the design reasoning, alternatives rejected, and trade-offs.
  - **A review guide**: where to start reading, what's risky, and what to question.
- **Exception:** changes with no code (docs, `CONTEXT.md`, ADRs, research write-ups) skip the PR and go straight to `main`, still as Conventional Commits.

## Code quality

- **Once per clone:** `git config core.hooksPath .githooks`. The pre-commit hook runs `just ci` (fmt check, clippy, `cargo machete`, `cargo doc`).
- **`--no-verify` is forbidden.** Fix what the hook reports.
- **No hosted CI/CD. GitHub Actions and any other hosted pipeline are prohibited.** Do not add `.github/workflows/` or any CI/CD config. Checks run locally: `just ci` and the pre-commit hook. If a change seems to need a hosted pipeline, raise it with Levi instead of adding one.
- Lints live in the root `[workspace.lints]`; every crate sets `lints.workspace = true`.
- Suppress a lint only with `#[expect(lint, reason = "...")]` on the smallest item or statement. Never at module or crate level, and never `#[allow]`.
- Integration test files (`tests/*.rs`) start with `#![cfg(test)]`: clippy's `allow-*-in-tests` covers `#[test]` functions and `cfg(test)` items, not the helpers in between.
- Dead code fails the build. `#[expect(dead_code)]` is only for compiler false positives (e.g. `cfg`-specific code).

### Craft

- Write the best code you have ever written. Code is craft: name things so they explain themselves, keep functions small and single-purpose, and make the shape of the code match the shape of the problem.
- Fix a code smell the moment you introduce it (duplication, mysterious names, long functions, speculative generality, data clumps, feature envy). Don't leave it for a follow-up and don't wait for review to point it out.
- Leave the code base tidier than you found it. Fix small mess you pass on the way (a stale comment, an unclear name, a dead branch) in the same change, as long as it stays within the PR's reviewable size.
- Before committing, reread your own diff as a reviewer would and ask what you would flag.

## Domain docs

- `CONTEXT.md` is the domain glossary. Use its terms exactly, and don't use the synonyms it lists under `_Avoid_`. Skills that say `GLOSSARY.md` mean this file.
- `docs/adr/` holds architecture decisions (created lazily). Surface any conflict with an ADR explicitly; don't silently override it.
- Research write-ups live in [research/](research/).

## Agent skills

### Issue tracker

Issues live in GitHub Issues (`levlavryniuk/velox`). See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: one `CONTEXT.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.
