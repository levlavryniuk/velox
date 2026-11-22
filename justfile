# Workspace-wide clippy, warnings are errors.
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# The test suite: nextest runs each test in its own process, which `cargo test` does not, so
# tests that share process state cannot fail each other. nextest skips doc tests, so run those too.
test *args:
    cargo nextest run --workspace {{ args }}
    cargo test --workspace --doc

# Every local check: the pre-commit hook runs this. There is no hosted CI.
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

# Refuse a release action unless it starts from the clean, current main and creates a new tag.
release-preflight tag:
    #!/usr/bin/env bash
    set -euo pipefail
    fail() { echo "release-preflight: $1" >&2; exit 1; }
    [ "$(git branch --show-current)" = main ] || fail "run it from main (git switch main && git pull)"
    if [ -n "$(git status --porcelain)" ]; then
        git status --short >&2
        fail "the working tree is not clean: commit or stash the files above"
    fi
    git fetch --quiet origin main
    [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || fail "main is not at origin/main: git pull"
    ! git rev-parse --quiet --verify "refs/tags/{{ tag }}" > /dev/null || fail "{{ tag }} exists: bump the version"

# A published version cannot be deleted, so this asks before it uploads. Bump the version first
# with `just bump-sdk`. Publish the plugin SDK and its dependencies at the version in Cargo.toml,
# and tag it `sdk-v<version>`.
publish-sdk:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(cargo pkgid -p velox-sdk | sed 's/.*[#@]//')
    tag="sdk-v$version"
    fail() { echo "publish-sdk: $1" >&2; exit 1; }
    just release-preflight "$tag"
    just publish-check
    read -r -p "Publish velox-protocol, velox-plugin and velox-sdk $version to crates.io? [y/N] " answer
    [ "$answer" = y ] || fail "not published"
    cargo publish -p velox-protocol -p velox-plugin -p velox-sdk
    git tag "$tag"
    git push origin "$tag"

# Release the binary from main: confirm the bump, update all workspace versions, confirm the
# release, run checks, commit the version, push main, and publish versioned/latest tags.
release how:
    #!/usr/bin/env bash
    set -euo pipefail
    fail() { echo "release: $1" >&2; exit 1; }
    [ "$(git branch --show-current)" = main ] || fail "run it from main"
    if [ -n "$(git status --porcelain)" ]; then
        git status --short >&2
        fail "the working tree is not clean"
    fi
    git fetch --quiet origin main
    [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || fail "main is not at origin/main: git pull"

    version=$(scripts/bump-version {{ how }})
    tag="velox-agent-v$version"
    if git rev-parse --quiet --verify "refs/tags/$tag" > /dev/null; then
        fail "$tag already exists"
    fi
    echo "Will bump every crate to $version and release $tag from main."
    read -r -p "Proceed with version bump? [y/N] " answer
    [ "$answer" = y ] || fail "release cancelled before bump"

    cargo update --workspace --quiet
    git add Cargo.toml Cargo.lock crates/*/Cargo.toml plugins/*/Cargo.toml crates/velox-sdk/README.md
    echo "Version changes prepared for $version:"
    git diff --cached --stat
    read -r -p "Run checks, commit, push main, and publish $tag and latest? [y/N] " answer
    [ "$answer" = y ] || fail "release cancelled; version changes remain staged"

    just ci
    cargo build --release -p velox-agent --bin vx
    git commit -m "chore: release velox-agent $version"
    git tag "$tag"
    git tag --force latest
    git push origin main
    git push origin "$tag"
    git push --force origin latest
    echo "Released $tag and updated latest."

# Tag the binary source for `cargo install --git`, and move the `latest` tag to it so the install
# line in the docs never needs a version. Unlike `publish-sdk`, this only publishes git tags: the
# binary's runtime crates stay private until their public API is ready.
release-agent:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(cargo pkgid -p velox-agent | sed 's/.*[#@]//')
    tag="velox-agent-v$version"
    fail() { echo "release-agent: $1" >&2; exit 1; }
    just release-preflight "$tag"
    cargo build --release -p velox-agent --bin vx
    read -r -p "Tag the vx source as $tag? [y/N] " answer
    [ "$answer" = y ] || fail "not tagged"
    git tag "$tag"
    git tag --force latest
    git push origin "$tag"
    git push --force origin latest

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
    forbid velox-engine velox-sdk
    forbid velox-sdk velox-engine
    forbid velox-plugin velox-sdk
    forbid velox-plugin velox-engine
    forbid velox-protocol velox-plugin
    forbid velox-protocol velox-sdk
    forbid velox-protocol velox-engine
    forbid velox-protocol tokio
    forbid velox-protocol futures-util

save: build
    sudo cp ./target/release/vx /usr/bin/

build:
    cargo b --release
