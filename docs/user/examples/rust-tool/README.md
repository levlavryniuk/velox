# Rust tool plugin

A typed `hello` tool. The SDK derives its parameter schema from `HelloArgs`, deserializes validated arguments and turns the output into a tool result.

In this checkout:

```sh
cargo build -p velox-example-tool
velox plugin add --path "$(pwd)/docs/user/examples/rust-tool"
```

Its plugin id is `example-tool`, not its crate/executable name. Ask the user to run `/reload`, then ask the model to greet someone using `hello`.

Outside this checkout, replace the relative `velox-sdk` dependency with a matching published version (for example `velox-sdk = "0.2"`), and remove `[lints] workspace = true`. Keep the two files below at their shown relative paths. Prefer `~/.config/velox/plugins/example-tool/` for the source directory. `velox plugin new <name>` is the easier way to create a standalone crate with the SDK version matching the running binary.
