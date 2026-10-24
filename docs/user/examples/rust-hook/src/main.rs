use std::future::{Future, ready};
use std::process::ExitCode;

use velox_sdk::{HookCx, PluginBuilder, PluginError, ToolCall, ToolCallAction, ToolCallHook};

struct NoShell;

impl ToolCallHook for NoShell {
    fn tool_call(
        &self,
        call: ToolCall,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<ToolCallAction, PluginError>> + Send {
        ready(Ok(if call.name == "bash" {
            ToolCallAction::Block {
                reason: "The example hook blocks bash calls. Use file tools instead.".to_owned(),
            }
        } else {
            ToolCallAction::Continue { args: call.args }
        }))
    }
}

fn main() -> ExitCode {
    velox_sdk::run(PluginBuilder::new("example-hook").tool_call(NoShell))
}
