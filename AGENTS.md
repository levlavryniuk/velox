# AGENTS.md

velox is a pi-inspired coding agent in Rust. Read [CONTEXT.md](CONTEXT.md) for the vocabulary and [docs/adr/](docs/adr/) for the architecture decisions before starting work.

velox is in active development. Breaking changes are encouraged: when a cleaner design breaks the plugin protocol, the session format, config, or an API, make the break (bump the protocol major version where it applies) rather than adding shims, fallbacks, or deprecation paths. A break (a setup that worked stops working) bumps the minor version, never the patch, and gets a **Breaking** line in [CHANGELOG.md](CHANGELOG.md) that says what to do; add the line in the commit that makes the break.

## Working agreement

- You decide how to ship your work: commit directly, use a branch, or open a PR, whichever fits the change. A branch or PR is there when you want a second look or the change is large and risky; it is not required.
- Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages (e.g. `feat(core): add session store`, `fix: handle empty input`, `docs: update CONTEXT.md`).
- Tickets and research write-ups are public. Never put home paths or credentials in them, or anything about using a vendor's service against its terms.

## Code quality

- **Once per clone:** `git config core.hooksPath .githooks`. The pre-commit hook runs `just ci` (fmt check, clippy, `cargo machete`, `cargo doc`).
- **`--no-verify` is forbidden.** Fix what the hook reports.
- **Hosted CI is one workflow, `.github/workflows/ci.yml`.** It runs `just ci` on Linux and `just test` on Linux and macOS, on every PR and every push to `main`. Don't add or change workflows or other CI config without raising it with Levi.
- **A red `main` comes first.** After pushing to `main`, check the run (`gh run watch`). If it fails, fix it before any other work.
- **Workflow rules:** a read-only token, no secrets, `pull_request` and never `pull_request_target`, and every third-party action pinned to a commit SHA.
- **Run tests with `just test`** (cargo nextest, then doc tests), not `cargo test`: nextest runs each test in its own process. Extra arguments pass to nextest, e.g. `just test -p velox-plugin-web`; a failing single test file is `cargo nextest run -p <crate> --test <file>`.
- Lints live in the root `[workspace.lints]`; every crate sets `lints.workspace = true`.
- Suppress a lint only with `#[expect(lint, reason = "...")]` on the smallest item or statement. Never at module or crate level, and never `#[allow]`.
- Integration test files (`tests/*.rs`) start with `#![cfg(test)]`: clippy's `allow-*-in-tests` covers `#[test]` functions and `cfg(test)` items, not the helpers in between.
- Dead code fails the build. `#[expect(dead_code)]` is only for compiler false positives (e.g. `cfg`-specific code).

### Craft

- Write the best code you have ever written. Code is craft: name things so they explain themselves, keep functions small and single-purpose, and make the shape of the code match the shape of the problem.
- Fix a code smell the moment you introduce it (duplication, mysterious names, long functions, speculative generality, data clumps, feature envy). Don't leave it for a follow-up and don't wait for review to point it out.
- Leave the code base tidier than you found it. Fix small mess you pass on the way (a stale comment, an unclear name, a dead branch) in the same change, as long as it stays within a reviewable size.
- Before committing, reread your own diff as a reviewer would and ask what you would flag.

## Domain docs

- `CONTEXT.md` is the domain glossary. Use its terms exactly, and don't use the synonyms it lists under `_Avoid_`. Skills that say `GLOSSARY.md` mean this file.
- `docs/adr/` holds architecture decisions (created lazily). Surface any conflict with an ADR explicitly; don't silently override it.
- Research write-ups live in [research/](research/). A research branch is deleted when its ticket closes; a write-up that an ADR or doc cites lands on `main` first.

## Agent skills

### Issue tracker

Issues live in GitHub Issues (`levlavryniuk/velox`). See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: one `CONTEXT.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.
