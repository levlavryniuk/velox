//! The `write` tool.

use std::io::ErrorKind;
use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{ExecutionMode, Role, StyledLine, StyledSpan, Tool, ToolCx, ToolError, ToolOutput};

use crate::change;
use crate::io_error;
use crate::ledger::Ledger;
use crate::overwrite::overwrite;

pub(crate) struct Write {
    ledger: Ledger,
}

impl Write {
    pub(crate) fn new(ledger: Ledger) -> Self {
        Self { ledger }
    }

    /// What the existing file at `path` holds, which may only be replaced if it is as the session
    /// last saw it; `None` for a path with no file yet, which is free to create.
    async fn replaceable_content(&self, path: &Path) -> Result<Option<Vec<u8>>, ToolError> {
        match tokio::fs::read(path).await {
            Ok(current) => {
                self.ledger.ensure_current(path, &current).await?;
                Ok(Some(current))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error("read", path, &error)),
        }
    }
}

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
        directories, or replacing it completely if it exists, which requires that you have `read` it and \
        that it has not changed since. To change part of a file use `edit`.";
    // Two writes to one path in a group would race, and the order they land in would be left to
    // the scheduler.
    const MODE: ExecutionMode = ExecutionMode::Sequential;
    type Args = WriteArgs;

    async fn call(&self, args: WriteArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let path = Path::new(&args.path);
        let before = self.replaceable_content(path).await?;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| io_error("create the directory for", path, &error))?;
        }
        overwrite(path, before.as_deref(), args.content.as_bytes())
            .await
            .map_err(|error| io_error("write", path, &error))?;
        let seen = self.ledger.record(path, args.content.as_bytes()).await;
        change::record(cx.core(), before.as_deref(), &seen).await;
        let bytes = args.content.len();
        Ok(
            ToolOutput::text(format!("Wrote {bytes} bytes to {}", args.path))
                .with_details(seen.details([("bytes", bytes.into())])),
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
