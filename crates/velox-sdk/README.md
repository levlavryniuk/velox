# velox-sdk

The Rust SDK for writing [velox](https://github.com/levlavryniuk/velox) plugins. velox is a
terminal coding agent, inspired by [pi](https://pi.dev), with a small headless core where
everything else, from the model providers to the `bash` tool, is a plugin.

A plugin implements `Tool`, `Command`, `Provider` or one of the hooks, registers it on a
`PluginBuilder`, and ends its `main` with `velox_sdk::run`, which serves it to velox over stdio.

```toml
[dependencies]
schemars = "1"
serde = { version = "1", features = ["derive"] }
velox-sdk = "0.4"
```

```rust
use std::process::ExitCode;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{PluginBuilder, Tool, ToolCx, ToolError, ToolOutput};

struct Hello;

#[derive(Deserialize, JsonSchema)]
struct HelloArgs {
    /// Who to greet.
    name: String,
}

impl Tool for Hello {
    const NAME: &'static str = "hello";
    const DESCRIPTION: &'static str = "Greet someone by name.";
    type Args = HelloArgs;

    async fn call(&self, args: HelloArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(format!("Hello, {}!", args.name)))
    }
}

fn main() -> ExitCode {
    velox_sdk::run(PluginBuilder::new("hello").tool(Hello))
}
```

`vx plugin new <name>` writes this crate for you and links it, so editing it and running
`/reload` in velox is the whole loop.

The SDK is the authoring layer over [`velox-plugin`](https://crates.io/crates/velox-plugin), the
wire `Plugin` trait, and [`velox-protocol`](https://crates.io/crates/velox-protocol), the
serializable types that cross the seam. Plugins in other languages speak the protocol directly.

Licensed under the MIT license.
