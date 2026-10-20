//! The `write` tool.

use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use velox_sdk::{ExecutionMode, Role, StyledLine, StyledSpan, Tool, ToolCx, ToolError, ToolOutput};

use crate::io_error;

pub(crate) struct Write;

#[derive(Deserialize, JsonSchema)]
pub(crate) struct WriteArgs {
    /// Path of the file to write, absolute or relative to the working directory.
    path: String,
    /// The complete new content of the file.
    content: String,
}

impl Tool for Write {
    const NAME: &'static str = "write";
    const DESCRIPTION: &'static str = "Write a file, creating it and any missing parent \
        directories, or replacing it completely if it exists. To change part of a file use `edit`.";
    // Two writes to one path in a group would race, and the order they land in would be left to
    // the scheduler.
    const MODE: ExecutionMode = ExecutionMode::Sequential;
    type Args = WriteArgs;

    async fn call(&self, args: WriteArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let path = Path::new(&args.path);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| io_error("create the directory for", path, &error))?;
        }
        tokio::fs::write(path, &args.content)
            .await
            .map_err(|error| io_error("write", path, &error))?;
        let bytes = args.content.len();
        Ok(
            ToolOutput::text(format!("Wrote {bytes} bytes to {}", args.path))
                .with_details(json!({ "path": args.path, "bytes": bytes })),
        )
    }

    fn display_call(&self, args: &WriteArgs) -> Option<Vec<StyledLine>> {
        let lines = args.content.lines().count();
        let size = format!(" ({lines} line{})", if lines == 1 { "" } else { "s" });
        Some(vec![StyledLine::from(vec![
            StyledSpan::new("write").role(Role::Accent).bold(),
            StyledSpan::new(format!(" {}", args.path)),
            StyledSpan::new(size).role(Role::Muted),
        ])])
    }
}
