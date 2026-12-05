# Workspace-wide clippy, warnings are errors.
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# nextest runs each test in its own process, which `cargo test` does not, so tests that share
# process state cannot fail each other. It skips doc tests, so those run after it.
# The test suite: extra arguments pass to nextest.
test *args:
    cargo nextest run --workspace {{ args }}
    cargo test --workspace --doc

# Every local check: the pre-commit hook runs this.
ci:
    cargo fmt --check
    just clippy
    cargo machete
    just layering
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# Package the plugin SDK and its dependencies as `cargo publish` would, without uploading.
publish-check:
    cargo publish --dry-run -p velox-protocol -p velox-plugin -p velox-sdk

# Refuse a release unless it starts from the clean, current main.
release-preflight:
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

# Bumps every crate, runs the local checks, pushes main, and once hosted CI passes on that
# commit publishes the SDK crates, tags `v<version>` and moves `latest`. The crates go up before
# the tags move, so `vx plugin new` from `latest` always finds its SDK.
# Release velox at the next patch, minor or major version, or at X.Y.Z.
release how:
    #!/usr/bin/env bash
    set -euo pipefail
    fail() { echo "release: $1" >&2; exit 1; }
    just release-preflight
    version=$(scripts/bump-version {{ how }})
    tag="v$version"
    # Until the push, a failure leaves main as the preflight found it.
    discard() { git reset --quiet --hard origin/main; fail "$1; the bump to $version is discarded"; }
    trap 'discard interrupted' INT TERM
    if git rev-parse --quiet --verify "refs/tags/$tag" > /dev/null \
        || git ls-remote --exit-code --tags origin "refs/tags/$tag" > /dev/null; then
        discard "$tag exists"
    fi
    cargo update --workspace --quiet || discard "cargo update failed"
    just ci || discard "just ci failed"
    git add Cargo.toml Cargo.lock crates/*/Cargo.toml plugins/*/Cargo.toml crates/velox-sdk/README.md
    git commit --quiet -m "chore: release $version" || discard "the commit failed"
    # cargo refuses to package uncommitted files, so the dry run waits for the commit.
    just publish-check || discard "the publish dry run failed"
    git show --stat --format=%s HEAD
    read -r -p "Push $version to main, then publish the SDK crates and tag $tag once CI passes? [y/N] " answer || true
    [ "$answer" = y ] || discard "cancelled"
    trap - INT TERM
    git push --quiet origin main || discard "the push failed"

    commit=$(git rev-parse HEAD)
    unreleased="main carries $version, unpublished and untagged: fix main, then release the next patch"
    run=""
    for _ in $(seq 60); do
        run=$(gh run list --workflow ci.yml --commit "$commit" --event push --json databaseId \
            --jq '.[0].databaseId // empty' || true)
        [ -n "$run" ] && break
        sleep 5
    done
    [ -n "$run" ] || fail "no CI run started for $commit. $unreleased"
    echo "Waiting for CI on $commit (gh run watch $run)"
    state=""
    until [ "${state%% *}" = completed ]; do
        sleep 30
        state=$(gh run view "$run" --json status,conclusion --jq '"\(.status) \(.conclusion)"' || true)
    done
    [ "$state" = "completed success" ] || fail "CI has not passed on $commit (gh run view $run). $unreleased"

    cargo publish -p velox-protocol -p velox-plugin -p velox-sdk \
        || fail "cargo publish failed: publish whichever of velox-protocol, velox-plugin and velox-sdk $version crates.io lacks, then tag $tag and move latest by hand"
    git tag "$tag"
    git tag --force latest
    git push --quiet origin "$tag"
    git push --quiet --force origin latest
    echo "Released $version."

# Regenerate the wire schema published for plugin authors in other languages.
protocol-schema:
    cargo run -q -p velox-protocol --example schema > docs/user/schema.json

# core -> plugin -> protocol, sdk -> plugin -> protocol, and protocol is pure data.
# Enforce the crate layering as a build rule, not a review item.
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
