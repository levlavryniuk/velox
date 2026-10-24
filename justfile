# Workspace-wide clippy, warnings are errors.
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Everything CI's `lint` job runs; also the pre-commit hook.
ci:
    cargo fmt --check
    just clippy
    cargo machete
    just layering
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# What `cargo publish` would upload: the plugin SDK and the crates it depends on, each packaged and
# built from its package. Publish them in this order.
publish-check:
    cargo publish --dry-run -p velox-protocol -p velox-plugin -p velox-sdk

# Regenerate the wire schema published for plugin authors in other languages.
protocol-schema:
    cargo run -q -p velox-protocol --example schema > docs/protocol/schema.json

# The crate layering is a build rule, not a review item: core -> plugin -> protocol, sdk -> plugin
# -> protocol, and protocol is pure data.
layering:
    #!/usr/bin/env bash
    set -euo pipefail
    forbid() {
        if cargo tree -p "$1" -e normal --prefix none | awk '{print $1}' | grep -qx "$2"; then
            echo "layering violation: $1 must not depend on $2" >&2
            exit 1
        fi
    }
    forbid velox-core velox-sdk
    forbid velox-sdk velox-core
    forbid velox-plugin velox-sdk
    forbid velox-plugin velox-core
    forbid velox-protocol velox-plugin
    forbid velox-protocol velox-sdk
    forbid velox-protocol velox-core
    forbid velox-protocol tokio
    forbid velox-protocol futures-util
