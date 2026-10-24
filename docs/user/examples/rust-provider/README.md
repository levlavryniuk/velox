# Rust provider plugin

An offline provider that always streams a greeting. It needs no service, API key or network, and demonstrates model declarations and the required final `done` event, not a real LLM service integration.

```sh
cargo build -p velox-example-provider
velox plugin add --path "$(pwd)/docs/user/examples/rust-provider"
velox -p --model greeting/hello "hi"
```

The plugin id is `example-provider`; the provider id is `greeting` and its model id is `hello`. In an existing interactive session, ask the user to `/reload` and pick `greeting/hello` with `/model`.

For a standalone copy, replace the relative SDK dependency with the matching published `velox-sdk` version and remove `[lints] workspace = true`. Keep these files at their shown paths, preferably under `~/.config/velox/plugins/example-provider/`. A real provider must also handle request replay, credentials, long-lived cancellation, usage and structured failures; see `velox docs sdk` and `velox docs protocol`.
