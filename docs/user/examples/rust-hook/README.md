# Rust hook plugin

A tool-call hook that blocks every `bash` call and lets other tools through unchanged. It demonstrates a fail-safe guard, not a sandbox: the user still trusts all plugin code and other tools may have side effects.

```sh
cargo build -p velox-example-hook
velox plugin add --path "$(pwd)/docs/user/examples/rust-hook"
```

Ask the user to run `/reload`. With `shell` enabled, a model's `bash` calls now receive an error result with the hook's reason; the command is not executed. Remove or disable `example-hook` when finished.

For a standalone copy, replace the relative SDK dependency with the matching published `velox-sdk` version and remove `[lints] workspace = true`. Keep the files at the shown paths, preferably under `~/.config/velox/plugins/example-hook/`.
