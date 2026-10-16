# Workspace-wide clippy, warnings are errors.
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Everything CI's `lint` job runs; also the pre-commit hook.
ci:
    cargo fmt --check
    just clippy
    cargo machete
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
