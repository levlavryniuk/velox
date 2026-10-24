use std::future::{Future, ready};
use std::process::ExitCode;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{PluginBuilder, Tool, ToolCx, ToolError, ToolOutput};

struct Hello;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct HelloArgs {
    /// Who to greet.
    name: String,
}

impl Tool for Hello {
    const NAME: &'static str = "hello";
    const DESCRIPTION: &'static str = "Greet someone by name.";
    type Args = HelloArgs;

    fn call(
        &self,
        args: HelloArgs,
        _cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        ready(Ok(ToolOutput::text(format!("Hello, {}!", args.name))))
    }
}

fn main() -> ExitCode {
    velox_sdk::run(PluginBuilder::new("example-tool").tool(Hello))
}
