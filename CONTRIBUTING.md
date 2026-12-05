# Contributing to velox

velox has one maintainer, Levi, and one rule: **no pull request without a yes from Levi first.**
A pull request nobody agreed to is closed, so ask before you write code.

- **Bugs** go to [issues](https://github.com/levlavryniuk/velox/issues/new/choose), through the
  bug-report template. A go-ahead on the bug's issue is enough for a pull request that fixes it.
- **Ideas, features and proposed changes** go to
  [Discussions](https://github.com/levlavryniuk/velox/discussions). Open a pull request once one
  is agreed there.
- **Security problems** go through [SECURITY.md](SECURITY.md), never a public issue.

Bot pull requests, such as Dependabot's, are exempt from the rule.

## Making the change

You need a current stable Rust, [`just`](https://github.com/casey/just),
[`cargo-nextest`](https://nexte.st) and [`cargo-machete`](https://github.com/bnjbvr/cargo-machete).

```sh
git config core.hooksPath .githooks   # once per clone: the pre-commit hook runs `just ci`
just ci                               # fmt, clippy, unused dependencies, layering, rustdoc
just test                             # cargo nextest, then the documentation examples
just protocol-schema                  # regenerate docs/user/schema.json after wire-type changes
```

`just ci` and `just test` have to pass; never commit with `--no-verify`. Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org/), such as `fix(tui): keep the draft on
resume`. The code rules (lints, tests, naming) are in [AGENTS.md](AGENTS.md), and the vocabulary
is in [CONTEXT.md](CONTEXT.md).
