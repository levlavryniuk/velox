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

# Publish them in this order: velox-protocol, velox-plugin, velox-sdk.
# Package and build the plugin SDK and its dependencies as `cargo publish` would, without uploading.
publish-check:
    cargo publish --dry-run -p velox-protocol -p velox-plugin -p velox-sdk

# Merge the PR it opens, then run `just publish-sdk`.
# Bump every crate (patch, minor, major or X.Y.Z) on a release/v<version> branch cut from main, and open a PR.
bump-sdk how:
    #!/usr/bin/env bash
    set -euo pipefail
    fail() { echo "bump-sdk: $1" >&2; exit 1; }
    [ "$(git branch --show-current)" = main ] || fail "run it from main"
    git fetch --quiet origin main
    [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || fail "main is not at origin/main"
    version=$(scripts/bump-version {{ how }})
    cargo update --workspace --quiet
    git switch --quiet --create "release/v$version"
    git add Cargo.toml Cargo.lock crates/*/Cargo.toml plugins/*/Cargo.toml crates/velox-sdk/README.md
    git commit --quiet -m "chore: bump the crates to $version"
    git push --quiet --set-upstream origin "release/v$version"
    gh pr create --base main --title "chore: bump the crates to $version" \
        --body "Bumps every crate to $version with \`just bump-sdk\`. After it merges, \`just publish-sdk\` publishes the SDK crates from main and tags \`sdk-v$version\`."
    git switch --quiet main
    echo "bump-sdk: opened the PR for $version. Merge it, then \`git pull\` on main and run \`just publish-sdk\`."

# A published version cannot be deleted, so this refuses to run from anything but a clean main that
# matches origin, and asks before it uploads. Bump the version first with `just bump-sdk`.
# Publish the plugin SDK and its dependencies at the version in Cargo.toml, and tag it `sdk-v<version>`.
publish-sdk:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(cargo pkgid -p velox-sdk | sed 's/.*[#@]//')
    tag="sdk-v$version"
    fail() { echo "publish-sdk: $1" >&2; exit 1; }
    [ "$(git branch --show-current)" = main ] || fail "run it from main (git switch main && git pull)"
    if [ -n "$(git status --porcelain)" ]; then
        git status --short >&2
        fail "the working tree is not clean: commit or stash the files above"
    fi
    git fetch --quiet origin main
    [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || fail "main is not at origin/main: git pull"
    ! git rev-parse --quiet --verify "refs/tags/$tag" > /dev/null || fail "$tag exists: bump the version"
    just publish-check
    read -r -p "Publish velox-protocol, velox-plugin and velox-sdk $version to crates.io? [y/N] " answer
    [ "$answer" = y ] || fail "not published"
    cargo publish -p velox-protocol -p velox-plugin -p velox-sdk
    git tag "$tag"
    git push origin "$tag"

# Regenerate the wire schema published for plugin authors in other languages.
protocol-schema:
    cargo run -q -p velox-protocol --example schema > docs/user/schema.json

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

save: build
    sudo cp ./target/release/velox /usr/bin/

build:
    cargo b --release
